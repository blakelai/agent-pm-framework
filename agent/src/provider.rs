mod terminal;
pub use terminal::Terminal;
pub(crate) mod replay;

use crate::{
    config::{Protocol, ProviderConfig, validate_endpoint},
    execution::{Phase, Status, ToolState},
};
use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt, time::Duration};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub enum Event {
    /// Public runtime phase, never private model reasoning or an inferred intent.
    Progress {
        phase: Phase,
        message: String,
    },
    Execution(Status),
    ContextCompacted(crate::compaction::Report),
    Steering(crate::steering::Feedback),
    InputAccepted {
        /// A fork's accepted message is already present in its saved history.
        text: Option<String>,
        /// Submitted image IDs and their display labels, captured before the composer changes.
        images: Vec<(String, String)>,
    },
    SessionForked(Box<crate::runtime::Session>),
    Text(String),
    ReplaceText {
        previous_bytes: usize,
        text: String,
    },
    Reasoning(String),
    Tool {
        call: Call,
        state: ToolState,
        result: Option<String>,
    },
    Notice(String),
    Usage(Option<Usage>),
}
/// Values reported by the service for one request. Missing never means zero.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}
impl Usage {
    fn reported(v: &Value) -> Option<Self> {
        if !v.is_object() {
            return None;
        }
        let usage = Self {
            input_tokens: v["input_tokens"].as_u64().or(v["prompt_tokens"].as_u64()),
            output_tokens: v["output_tokens"]
                .as_u64()
                .or(v["completion_tokens"].as_u64()),
            total_tokens: v["total_tokens"].as_u64(),
        };
        (usage.input_tokens.is_some()
            || usage.output_tokens.is_some()
            || usage.total_tokens.is_some())
        .then_some(usage)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    pub name: String,
    pub arguments: String,
}

impl Call {
    pub fn local_id(&self) -> &str {
        self.execution_id.as_deref().unwrap_or(&self.id)
    }
}
#[derive(Debug)]
pub struct Completion {
    pub text: String,
    pub reasoning: String,
    pub calls: Vec<Call>,
    pub items: Vec<Value>,
    pub usage: Option<Usage>,
}

fn assistant_parts(items: &[Value]) -> impl Iterator<Item = &Value> {
    items
        .iter()
        .filter(|item| item["type"] == "message" && item["role"] == "assistant")
        .filter_map(|item| item["content"].as_array())
        .flatten()
}

impl Completion {
    pub(crate) fn refused(&self) -> bool {
        assistant_parts(&self.items).any(|part| part["type"] == "refusal")
    }
}

// Only bounded, local labels cross the provider boundary. Never persist
// gateway text (which can include credentials, prompts and earlier errors).
#[derive(Debug, Clone, Copy)]
enum HttpFailure {
    Authentication,
    GatewayProtocol,
    Other,
}

impl HttpFailure {
    fn finish(self) -> &'static str {
        match self {
            Self::Authentication => "auth_unavailable",
            Self::GatewayProtocol => "gateway_protocol",
            Self::Other => "http_error",
        }
    }

    fn classify(status: StatusCode, body: &[u8]) -> Self {
        let Ok(value) = serde_json::from_slice::<Value>(body) else {
            return Self::Other;
        };
        let error = &value["error"];
        let message = error["message"].as_str().unwrap_or_default();
        // A gateway can quote its last upstream error inside an auth failure.
        if error["code"] == "auth_unavailable" || message.starts_with("auth_unavailable:") {
            Self::Authentication
        } else if status == StatusCode::INTERNAL_SERVER_ERROR
            && message.contains("stream error: stream ID ")
            && message.ends_with("PROTOCOL_ERROR; received from peer")
        {
            Self::GatewayProtocol
        } else {
            Self::Other
        }
    }

    async fn from_response(mut response: reqwest::Response) -> Self {
        const LIMIT: usize = 8192;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            return Self::Authentication;
        }
        if !matches!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR | StatusCode::SERVICE_UNAVAILABLE
        ) || response.content_length().is_some_and(|n| n > LIMIT as u64)
        {
            return Self::Other;
        }
        let mut body = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) if body.len() + chunk.len() <= LIMIT => {
                    body.extend_from_slice(&chunk)
                }
                Ok(None) => return Self::classify(status, &body),
                _ => return Self::Other,
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct HttpRejection {
    failure: HttpFailure,
    status: StatusCode,
    reasoning_effort_configured: bool,
}
impl HttpRejection {
    pub(crate) fn invalid_request(&self) -> bool {
        matches!(
            self.status,
            StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
        )
    }
}
impl fmt::Display for HttpRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Provider HTTP {}. ", self.status)?;
        match self.failure {
            HttpFailure::Authentication => f.write_str(
                "Authentication unavailable. Restore provider access before continuing.",
            )?,
            HttpFailure::GatewayProtocol => {
                f.write_str("Upstream stream protocol error. Check the gateway before continuing.")?
            }
            HttpFailure::Other => {
                f.write_str("Check the endpoint, model, API key and provider logs.")?
            }
        }
        if self.reasoning_effort_configured && self.invalid_request() {
            f.write_str(
                " Check whether the model and endpoint support the profile's reasoning_effort.",
            )?;
        }
        f.write_str(" Request was not retried.")
    }
}
impl std::error::Error for HttpRejection {}

pub struct Provider {
    config: ProviderConfig,
    client: reqwest::Client,
}
impl Provider {
    pub fn new(config: ProviderConfig) -> Result<Self> {
        validate_endpoint(&config.base_url)?;
        config.validate_reasoning_effort()?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(config.timeout_seconds))
            .build()?;
        Ok(Self { config, client })
    }
    pub(crate) fn require_review_tool(&self) -> bool {
        self.config.requires_review_tool()
    }
    pub fn request_body(&self, system: &str, history: &[Value], tools: &[ToolSpec]) -> Value {
        let mut body = match self.config.protocol {
            Protocol::Responses => {
                json!({"model":self.config.model,"instructions":system,"input":history,"store":false,"stream":true,"include":["reasoning.encrypted_content"]})
            }
            Protocol::ChatCompletions => {
                let mut messages = vec![json!({"role":"system","content":system})];
                messages.extend_from_slice(history);
                let mut request =
                    json!({"model":self.config.model,"messages":messages,"stream":true});
                if self.config.request_usage {
                    request["stream_options"] = json!({"include_usage":true});
                }
                request
            }
        };
        if let Some(effort) = &self.config.reasoning_effort {
            match self.config.protocol {
                Protocol::Responses => body["reasoning"] = json!({"effort": effort}),
                Protocol::ChatCompletions => body["reasoning_effort"] = json!(effort),
            }
        }
        if self.config.tools && !tools.is_empty() {
            body["tools"]=json!(tools.iter().map(|t| match self.config.protocol {
                Protocol::Responses => json!({"type":"function","name":t.name,"description":t.description,"parameters":t.parameters,"strict":false}),
                Protocol::ChatCompletions => json!({"type":"function","function":{"name":t.name,"description":t.description,"parameters":t.parameters}}),
            }).collect::<Vec<_>>());
            body["parallel_tool_calls"] = json!(false);
        }
        body
    }
    pub fn append_completion(&self, history: &mut Vec<Value>, c: &Completion) {
        match self.config.protocol {
            Protocol::Responses => history.extend(c.items.clone()),
            Protocol::ChatCompletions => {
                let mut message = json!({"role":"assistant","content":c.text});
                if !c.calls.is_empty() {
                    message["tool_calls"]=json!(c.calls.iter().map(|c|json!({"id":c.id,"type":"function","function":{"name":c.name,"arguments":c.arguments}})).collect::<Vec<_>>());
                }
                history.push(message);
            }
        }
    }
    pub fn append_tool(&self, history: &mut Vec<Value>, call: &Call, result: &str) {
        history.push(replay::tool_result(
            history,
            &self.config.protocol,
            &call.id,
            result,
        ));
    }
    pub async fn complete(
        &self,
        system: &str,
        history: &[Value],
        tools: &[ToolSpec],
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
    ) -> Result<Completion> {
        self.send(self.request_body(system, history, tools), events, cancel)
            .await
    }

    pub(crate) async fn send(
        &self,
        body: Value,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
    ) -> Result<Completion> {
        self.send_observed(body, events, cancel, &mut Terminal::default())
            .await
    }
    pub(crate) async fn send_observed(
        &self,
        body: Value,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
        t: &mut Terminal,
    ) -> Result<Completion> {
        t.finish = "connection".into();
        t.protocol = self.config.protocol.name().into();
        let _ = events.send(Event::Usage(None));
        let endpoint = match self.config.protocol {
            Protocol::Responses => "responses",
            Protocol::ChatCompletions => "chat/completions",
        };
        let mut req = self
            .client
            .post(format!(
                "{}/{endpoint}",
                self.config.base_url.trim_end_matches('/')
            ))
            .json(&body);
        if let Some(name) = &self.config.api_key_env {
            let key = std::env::var(name).with_context(|| {
                format!("Set {name} in the process environment; do not paste keys into chat")
            })?;
            ensure!(!key.trim().is_empty(), "Configured API key is empty");
            req = req.bearer_auth(key);
        }
        let response = tokio::select! { _=cancel.cancelled()=>bail!("Cancelled"), r=req.send()=>r.context("Provider connection failed")? };
        // Do not persist server error bodies: a gateway may echo credentials or prompts.
        if !response.status().is_success() {
            let status = response.status();
            let failure = tokio::select! {
                _=cancel.cancelled()=>bail!("Cancelled"),
                value=tokio::time::timeout(Duration::from_secs(1),HttpFailure::from_response(response))=>value.unwrap_or(HttpFailure::Other),
            };
            t.finish = failure.finish().into();
            return Err(HttpRejection {
                status,
                failure,
                reasoning_effort_configured: self.config.reasoning_effort.is_some(),
            }
            .into());
        }
        t.finish = "invalid_event".into();
        ensure!(
            response
                .headers()
                .get("content-type")
                .is_some_and(|v| v.to_str().unwrap_or("").contains("text/event-stream")),
            "Provider did not return an SSE stream; verify protocol support"
        );
        t.finish = "interrupted".into();
        let mut bytes = response.bytes_stream();
        let mut sse = Sse::default();
        let mut decoded = Decoder::new(self.config.protocol.clone());
        let mut size = 0;
        loop {
            let part = tokio::select! { _=cancel.cancelled()=>bail!("Cancelled"), item=bytes.next()=>item };
            let Some(part) = part else {
                break;
            };
            let part =
                part.context("Provider stream interrupted; partial output is not completed")?;
            size += part.len();
            ensure!(size <= 16 * 1024 * 1024, "Provider output exceeded 16 MiB");
            for data in sse.feed(&part)? {
                let step = decoded.accept(&data);
                t.observe(&decoded);
                if step.is_err() && t.finish == "interrupted" {
                    t.finish = "invalid_event".into();
                }
                let text = step?;
                let reasoning = std::mem::take(&mut decoded.reasoning_delta);
                if !reasoning.is_empty() {
                    let _ = events.send(Event::Reasoning(reasoning));
                }
                if let Some(previous_bytes) = decoded.replace_bytes.take() {
                    let _ = events.send(Event::ReplaceText {
                        previous_bytes,
                        text,
                    });
                } else if !text.is_empty() {
                    let _ = events.send(Event::Text(text));
                }
            }
            if decoded.finished {
                break;
            }
        }
        let completion = decoded.finish()?;
        ensure!(
            self.config.tools || completion.calls.is_empty(),
            "Provider emitted tool calls while tools are disabled"
        );
        let _ = events.send(Event::Usage(completion.usage.clone()));
        t.completed = true;
        Ok(completion)
    }
}

#[derive(Default)]
pub struct Sse {
    buffer: Vec<u8>,
}
impl Sse {
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<String>> {
        self.buffer.extend_from_slice(bytes);
        ensure!(self.buffer.len() < 8 * 1024 * 1024, "SSE event too large");
        let mut output = vec![];
        loop {
            let lf = self
                .buffer
                .windows(2)
                .position(|s| s == b"\n\n")
                .map(|p| (p, 2));
            let crlf = self
                .buffer
                .windows(4)
                .position(|s| s == b"\r\n\r\n")
                .map(|p| (p, 4));
            let Some((pos, n)) = lf.into_iter().chain(crlf).min_by_key(|(p, _)| *p) else {
                break;
            };
            let raw = self.buffer.drain(..pos + n).collect::<Vec<_>>();
            let text = std::str::from_utf8(&raw).context("Invalid UTF-8 SSE event")?;
            let data = text
                .lines()
                .filter_map(|line| {
                    line.strip_prefix("data:")
                        .map(|s| s.strip_prefix(' ').unwrap_or(s))
                })
                .collect::<Vec<_>>()
                .join("\n");
            if !data.is_empty() {
                output.push(data);
            }
        }
        Ok(output)
    }
}
// Contiguous streamed bytes with the same Responses address. End offsets
// let us validate ordering without retaining a second copy of each delta.
#[derive(PartialEq)]
struct TextAddress {
    item: Option<String>,
    output: Option<u64>,
    content: Option<u64>,
}

pub struct Decoder {
    delta_bytes: usize,
    spans: Vec<(TextAddress, usize)>,
    replace_bytes: Option<usize>,
    protocol: Protocol,
    text: String,
    reasoning: String,
    reasoning_delta: String,
    summary_part: Option<(u64, u64)>,
    calls: BTreeMap<usize, Call>,
    items: Vec<Value>,
    refusal_seen: bool,
    finished: bool,
    finish_reason: Option<String>,
    usage: Option<Usage>,
}
impl Decoder {
    pub fn new(protocol: Protocol) -> Self {
        Self {
            delta_bytes: 0,
            protocol,
            spans: vec![],
            replace_bytes: None,
            text: String::new(),
            reasoning: String::new(),
            reasoning_delta: String::new(),
            summary_part: None,
            calls: BTreeMap::new(),
            items: vec![],
            refusal_seen: false,
            finished: false,
            finish_reason: None,
            usage: None,
        }
    }
    // Terminal messages are authoritative. Commentary is displayed and
    // replayed, but cannot satisfy the final-answer gate on its own.
    fn reconcile_text(&mut self) -> String {
        let mut visible = String::new();
        let mut answer = String::new();
        let mut spans = self.spans.iter().peekable();
        let mut ordered = true;
        let mut has_text = false;
        let explicit_final = self.items.iter().any(|item| {
            item["type"] == "message"
                && item["role"] == "assistant"
                && item["phase"] == "final_answer"
        });
        for (i, item) in self.items.iter().enumerate() {
            if item["type"] != "message" || item["role"] != "assistant" {
                continue;
            }
            for (j, part) in item["content"].as_array().into_iter().flatten().enumerate() {
                if part["type"] != "output_text" {
                    continue;
                }
                has_text = true;
                let text = part["text"].as_str().unwrap_or_default();
                visible.push_str(text);
                if item["phase"] == "final_answer"
                    || (!explicit_final && item["phase"] != "commentary")
                {
                    answer.push_str(text);
                }
                // Missing coordinates constrain only the supplied fields.
                // A span without any metadata may cross part boundaries.
                if text.is_empty() {
                    continue;
                }
                while let Some((addr, end)) = spans.peek() {
                    ordered &= addr.output.is_none_or(|o| o == i as u64)
                        && addr.content.is_none_or(|c| c == j as u64)
                        && addr
                            .item
                            .as_deref()
                            .zip(item["id"].as_str())
                            .is_none_or(|(a, b)| a == b);
                    if *end > visible.len() {
                        break;
                    }
                    spans.next();
                }
            }
        }
        // Some compatible endpoints omit the entire terminal text array.
        if !has_text {
            return String::new();
        }
        let streamed = std::mem::replace(&mut self.text, answer);
        if visible == streamed {
            return String::new();
        }
        if ordered && let Some(suffix) = visible.strip_prefix(&streamed) {
            return suffix.to_owned();
        }
        // Append-only deltas cannot correct a contradiction or insert a
        // missing earlier part. Replace this request's provisional text.
        self.replace_bytes = Some(streamed.len());
        visible
    }

    pub fn accept(&mut self, data: &str) -> Result<String> {
        if data == "[DONE]" {
            ensure!(
                self.protocol == Protocol::ChatCompletions,
                "Unexpected stream terminator"
            );
            self.finished = true;
            return Ok(String::new());
        }
        let event: Value = serde_json::from_str(data).context("Malformed provider SSE JSON")?;
        ensure!(
            event.get("error").is_none(),
            "Provider stream returned an error; inspect provider logs"
        );
        if self.protocol == Protocol::Responses && self.finished {
            ensure!(
                event["type"] == "response.completed"
                    && event["response"]["status"] == "completed"
                    && event["response"]["output"].as_array() == Some(&self.items),
                "Unexpected event after completed response"
            );
            return Ok(String::new());
        }
        self.reasoning_delta.clear();
        let mut delta = String::new();
        match self.protocol {
            Protocol::Responses => match event["type"].as_str().unwrap_or("") {
                "response.reasoning_summary_text.delta" => {
                    let part = (
                        event["output_index"].as_u64().unwrap_or(0),
                        event["summary_index"].as_u64().unwrap_or(0),
                    );
                    if self.summary_part.is_some_and(|old| old != part) {
                        self.reasoning_delta.push_str("\n\n");
                    }
                    self.summary_part = Some(part);
                    self.reasoning_delta
                        .push_str(event["delta"].as_str().unwrap_or(""));
                }
                "response.output_text.delta" => {
                    delta = event["delta"].as_str().unwrap_or("").into();
                    if !delta.is_empty() {
                        let addr = TextAddress {
                            item: event["item_id"].as_str().map(str::to_owned),
                            output: event["output_index"].as_u64(),
                            content: event["content_index"].as_u64(),
                        };
                        let end = self.text.len() + delta.len();
                        if let Some((prev, offset)) = self.spans.last_mut()
                            && *prev == addr
                        {
                            *offset = end;
                        } else {
                            self.spans.push((addr, end));
                        }
                    }
                }
                "response.refusal.delta" | "response.refusal.done" => self.refusal_seen = true,
                "response.completed" => {
                    self.usage = Usage::reported(&event["response"]["usage"]);
                    ensure!(
                        event["response"]["status"] == "completed",
                        "Response did not complete"
                    );
                    self.items = event["response"]["output"]
                        .as_array()
                        .context("Completed response has no output")?
                        .clone();
                    for (i, item) in self.items.iter().enumerate() {
                        if item["type"] == "function_call" {
                            // Compatible endpoints may omit item status. An explicit
                            // unfinished call never inherits the envelope's success.
                            if item
                                .get("status")
                                .is_some_and(|status| status != "completed")
                            {
                                self.finish_reason = Some("response.incomplete".into());
                                bail!("Unfinished function call in completed response");
                            }
                            self.calls.insert(
                                i,
                                Call {
                                    execution_id: None,
                                    id: item["call_id"].as_str().context("Missing call_id")?.into(),
                                    name: item["name"]
                                        .as_str()
                                        .context("Missing tool name")?
                                        .into(),
                                    arguments: item["arguments"]
                                        .as_str()
                                        .context("Missing tool arguments")?
                                        .into(),
                                },
                            );
                        }
                    }
                    let refused =
                        assistant_parts(&self.items).any(|part| part["type"] == "refusal");
                    ensure!(
                        !self.refusal_seen || refused,
                        "Provider refused the request but omitted the terminal refusal"
                    );
                    ensure!(
                        !refused || self.calls.is_empty(),
                        "Provider refused the request alongside tool calls. No tools were executed."
                    );
                    if !refused {
                        delta = self.reconcile_text();
                    }
                    if self.reasoning.is_empty() {
                        self.reasoning_delta = self
                            .items
                            .iter()
                            .filter(|item| item["type"] == "reasoning")
                            .filter_map(|item| item["summary"].as_array())
                            .flatten()
                            .filter(|part| part["type"] == "summary_text")
                            .filter_map(|part| part["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n\n");
                    }
                    self.finished = true;
                }
                "response.failed" | "response.incomplete" | "error" => {
                    self.usage = Usage::reported(&event["response"]["usage"]);
                    self.items = event["response"]["output"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    self.finish_reason = Some(
                        if event["response"]["incomplete_details"]["reason"] == "max_output_tokens"
                        {
                            "max_output_tokens"
                        } else {
                            event["type"].as_str().unwrap_or("error")
                        }
                        .into(),
                    );
                    bail!("Provider response failed or was incomplete; no tools were executed")
                }
                _ => {}
            },
            Protocol::ChatCompletions => {
                if let Some(usage) = Usage::reported(&event["usage"]) {
                    self.usage = Some(usage);
                }
                if let Some(choice) = event["choices"].as_array().and_then(|a| a.first()) {
                    if !self.refusal_seen
                        && choice["delta"]["refusal"]
                            .as_str()
                            .is_some_and(|v| !v.is_empty())
                    {
                        // Normalize the signal for Completion::refused. Chat replay
                        // uses the assistant text, never these Responses items.
                        self.refusal_seen = true;
                        self.items.push(json!({"type":"message","role":"assistant","content":[{"type":"refusal"}]}));
                    }
                    delta = choice["delta"]["content"].as_str().unwrap_or("").into();
                    self.reasoning_delta = choice["delta"]["reasoning_content"]
                        .as_str()
                        .or_else(|| choice["delta"]["reasoning"].as_str())
                        .unwrap_or("")
                        .into();
                    if let Some(reason) = choice["finish_reason"].as_str() {
                        self.finish_reason = Some(reason.into());
                    }
                    if let Some(calls) = choice["delta"]["tool_calls"].as_array() {
                        for call in calls {
                            let index =
                                call["index"].as_u64().context("Missing tool call index")? as usize;
                            let c = self.calls.entry(index).or_insert_with(|| Call {
                                execution_id: None,
                                id: String::new(),
                                name: String::new(),
                                arguments: String::new(),
                            });
                            if let Some(id) = call["id"].as_str() {
                                c.id.push_str(id);
                            }
                            if let Some(name) = call["function"]["name"].as_str() {
                                c.name.push_str(name);
                            }
                            if let Some(args) = call["function"]["arguments"].as_str() {
                                c.arguments.push_str(args);
                            }
                        }
                    }
                }
            }
        }
        self.reasoning.push_str(&self.reasoning_delta);
        if self.protocol != Protocol::Responses || !self.finished {
            self.delta_bytes += delta.len();
            self.text.push_str(&delta);
        }
        Ok(delta)
    }
    pub fn finish(self) -> Result<Completion> {
        ensure!(
            self.finished,
            "Provider stream ended before completion; partial output is not accepted"
        );
        if self.protocol == Protocol::ChatCompletions {
            ensure!(
                !self.refusal_seen || self.calls.is_empty(),
                "Provider refused the request alongside tool calls. No tools were executed."
            );
            ensure!(
                matches!(self.finish_reason.as_deref(), Some("stop" | "tool_calls")),
                "Provider stopped without a successful finish reason"
            );
        }
        let calls = self.calls.into_values().collect::<Vec<_>>();
        let mut ids = std::collections::HashSet::new();
        for c in &calls {
            ensure!(
                !c.id.is_empty() && !c.name.is_empty() && ids.insert(&c.id),
                "Malformed or duplicate tool call"
            );
        }
        Ok(Completion {
            text: self.text,
            reasoning: self.reasoning,
            calls,
            items: self.items,
            usage: self.usage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_reconcile_respects_part_identity_and_duplicate_completion() {
        let mut decoder = Decoder::new(Protocol::Responses);
        let delta = json!({"type":"response.output_text.delta","item_id":"m","output_index":0,"content_index":1,"delta":"A"});
        let done = json!({"type":"response.completed","response":{"status":"completed","output":[
            {"type":"message","id":"m","role":"assistant","content":[
                {"type":"output_text","text":"AB"},{"type":"output_text","text":"A"}]}
        ]}})
        .to_string();
        assert_eq!(decoder.accept(&delta.to_string()).unwrap(), "A");
        // The matching first byte belongs to a different part.
        assert_eq!(decoder.accept(&done).unwrap(), "ABA");
        assert_eq!(decoder.replace_bytes.take(), Some(1));
        assert_eq!(decoder.accept(&done).unwrap(), "");
        assert_eq!(decoder.finish().unwrap().text, "ABA");
    }

    #[test]
    fn reasoning_streams_are_separate_and_responses_only_display_public_summaries() {
        let mut d = Decoder::new(Protocol::Responses);
        d.accept(
            &json!({"type":"response.reasoning_text.delta","delta":"DO_NOT_DISPLAY_RAW"})
                .to_string(),
        )
        .unwrap();
        assert!(d.reasoning_delta.is_empty());
        d.accept(&json!({"type":"response.reasoning_summary_text.delta","delta":"Summary","output_index":0,"summary_index":0}).to_string()).unwrap();
        assert_eq!(d.reasoning_delta, "Summary");
        d.accept(&json!({"type":"response.reasoning_summary_text.delta","delta":"第二段","output_index":0,"summary_index":1}).to_string()).unwrap();
        assert_eq!(d.reasoning_delta, "\n\n第二段");
        d.accept(&json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"reasoning","encrypted_content":"OPAQUE","summary":[{"type":"summary_text","text":"Summary\n\n第二段"}]}]}}).to_string()).unwrap();
        assert!(d.reasoning_delta.is_empty());
        let c = d.finish().unwrap();
        assert_eq!(c.reasoning, "Summary\n\n第二段");
        assert!(c.text.is_empty());
        assert_eq!(c.items[0]["encrypted_content"], "OPAQUE");
        for field in ["reasoning_content", "reasoning"] {
            let mut d = Decoder::new(Protocol::ChatCompletions);
            d.accept(&json!({"choices":[{"delta":{field:"SERVICE", "content":"Reply"},"finish_reason":"stop"}]}).to_string()).unwrap();
            assert_eq!(d.reasoning_delta, "SERVICE");
            d.accept("[DONE]").unwrap();
            let c = d.finish().unwrap();
            assert_eq!(c.reasoning, "SERVICE");
            assert_eq!(c.text, "Reply");
        }
    }

    #[test]
    fn completed_response_summary_is_a_fallback_without_deltas() {
        let mut d = Decoder::new(Protocol::Responses);
        d.accept(&json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"reasoning","summary":[{"type":"summary_text","text":"Provided summary"}],"encrypted_content":"OPAQUE"}]}}).to_string()).unwrap();
        assert_eq!(d.reasoning_delta, "Provided summary");
        assert_eq!(d.finish().unwrap().reasoning, "Provided summary");
    }

    #[test]
    fn usage_uses_only_reported_fields_for_both_protocols() {
        let mut d = Decoder::new(Protocol::ChatCompletions);
        d.accept(r#"{"choices":[{"delta":{"content":"done"},"finish_reason":"stop"}]}"#)
            .unwrap();
        d.accept(r#"{"choices":[],"usage":{"prompt_tokens":17,"completion_tokens":4}}"#)
            .unwrap();
        d.accept("[DONE]").unwrap();
        assert_eq!(
            d.finish().unwrap().usage,
            Some(Usage {
                input_tokens: Some(17),
                output_tokens: Some(4),
                total_tokens: None
            })
        );
        let mut d = Decoder::new(Protocol::Responses);
        d.accept(r#"{"type":"response.completed","response":{"status":"completed","output":[],"usage":{"input_tokens":0,"output_tokens":2,"total_tokens":2}}}"#).unwrap();
        assert_eq!(d.finish().unwrap().usage.unwrap().input_tokens, Some(0));
        assert_eq!(Usage::reported(&json!({"input_tokens":-1})), None);
        assert_eq!(Usage::reported(&Value::Null), None);
    }

    #[test]
    fn sse_handles_byte_fragmentation_and_crlf() {
        let mut s = Sse::default();
        let mut events = vec![];
        for b in ":heartbeat\r\n\r\ndata: 中文\r\n\r\ndata: x\ndata: y\n\n".as_bytes() {
            events.extend(s.feed(&[*b]).unwrap());
        }
        assert_eq!(events, vec!["中文", "x\ny"]);
    }
    #[test]
    fn fragmented_tool_calls_and_truncation() {
        let mut d = Decoder::new(Protocol::ChatCompletions);
        d.accept(&json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"read","arguments":"{\"path\":"}}]}}]}).to_string()).unwrap();
        d.accept(&json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"x\"}"}}]},"finish_reason":"tool_calls"}]}).to_string()).unwrap();
        d.accept("[DONE]").unwrap();
        assert_eq!(d.finish().unwrap().calls[0].arguments, "{\"path\":\"x\"}");
        let mut d = Decoder::new(Protocol::ChatCompletions);
        d.accept("{\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}")
            .unwrap();
        assert!(d.finish().is_err());
    }
    #[test]
    fn responses_retains_reasoning_for_stateless_followup() {
        let mut d = Decoder::new(Protocol::Responses);
        d.accept(&json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"reasoning","encrypted_content":"opaque"},{"type":"function_call","call_id":"c1","name":"read","arguments":"{}"}]}}).to_string()).unwrap();
        let c = d.finish().unwrap();
        assert_eq!(c.items[0]["encrypted_content"], "opaque");
        assert_eq!(c.calls.len(), 1);
    }
}
