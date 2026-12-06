//! Re-encode recorded conversation for a different endpoint, model, or protocol.
use crate::{config::Protocol, config::ProviderConfig, workspace::hash};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(crate) fn identity(config: &ProviderConfig) -> String {
    hash(
        json!([
            config.protocol,
            config.base_url.trim_end_matches('/'),
            config.model,
            config.api_key_env
        ])
        .to_string()
        .as_bytes(),
    )
}

pub(crate) fn legacy_matches(fingerprint: &str, config: &ProviderConfig) -> Result<bool> {
    let mut candidate = config.clone();
    for seconds in [config.timeout_seconds, 120] {
        candidate.timeout_seconds = seconds;
        for usage in [true, false] {
            candidate.request_usage = usage;
            for tools in [true, false] {
                candidate.tools = tools;
                if hash(&serde_json::to_vec(&candidate)?) == fingerprint {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

pub(crate) fn calls(item: &Value) -> impl Iterator<Item = &Value> {
    item["tool_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .chain((item["type"] == "function_call").then_some(item))
}

pub(crate) fn call_id(call: &Value) -> Result<&str> {
    call["call_id"]
        .as_str()
        .or_else(|| call["id"].as_str())
        .context("Tool call is missing its replay ID")
}

pub(crate) fn result_id(item: &Value) -> Result<Option<&str>> {
    if item["role"] == "tool" || item["type"] == "function_call_output" {
        return item["tool_call_id"]
            .as_str()
            .or_else(|| item["call_id"].as_str())
            .map(Some)
            .context("Tool result is missing its replay ID");
    }
    Ok(None)
}

pub(crate) fn tool_result(history: &[Value], fallback: &Protocol, id: &str, output: &str) -> Value {
    let protocol = history
        .iter()
        .rev()
        .find_map(|item| {
            calls(item)
                .any(|call| call_id(call).is_ok_and(|saved| saved == id))
                .then_some(if item["type"] == "function_call" {
                    Protocol::Responses
                } else {
                    Protocol::ChatCompletions
                })
        })
        .unwrap_or_else(|| fallback.clone());
    match protocol {
        Protocol::Responses => json!({"type":"function_call_output","call_id":id,"output":output}),
        Protocol::ChatCompletions => json!({"role":"tool","tool_call_id":id,"content":output}),
    }
}

fn primitive_message(item: &Value) -> Result<Value> {
    let mut content = item["content"].clone();
    if item["role"] == "assistant"
        && let Some(parts) = content.as_array()
    {
        let parts = parts
            .iter()
            .map(|part| {
                part["text"]
                    .as_str()
                    .or_else(|| part["refusal"].as_str())
                    .context("Saved assistant content cannot be carried to the new provider")
            })
            .collect::<Result<Vec<_>>>()?;
        content = json!(parts.join("\n"));
    }
    Ok(json!({"role":item["role"], "content":content}))
}

fn function(call: &Value) -> Result<(&str, &str)> {
    let field = if call["type"] == "function_call" {
        call
    } else {
        &call["function"]
    };
    Ok((
        field["name"].as_str().context("Missing saved tool name")?,
        field["arguments"]
            .as_str()
            .context("Missing saved tool arguments")?,
    ))
}

/// Unportable provider reasoning and item IDs stay in the original local history.
/// Tool groups are rebuilt from their recorded IDs and outcomes, with no tool execution.
pub(crate) fn encode(
    history: &[Value],
    protocol: &Protocol,
    allow_pending: bool,
) -> Result<Vec<Value>> {
    let mut wire = Vec::new();
    let mut open = BTreeSet::new();
    let mut chat_calls = Vec::new();
    let mut chat_results = Vec::new();
    for item in history {
        let role = item["role"].as_str().unwrap_or_default();
        let kind = item["type"].as_str().unwrap_or_default();
        if kind == "reasoning" {
            continue;
        }
        if matches!(role, "user" | "assistant") {
            ensure!(
                role != "user" || open.is_empty(),
                "A saved user message interrupts an incomplete tool exchange"
            );
            let message = primitive_message(item)?;
            if message["content"].as_str().is_some_and(|s| !s.is_empty())
                || message["content"].is_array()
            {
                wire.push(message);
            }
        } else if !matches!(kind, "function_call" | "function_call_output") && role != "tool" {
            bail!(
                "Saved history contains a provider item that cannot be carried to the new provider"
            );
        }
        for call in calls(item) {
            let id = call_id(call)?;
            let (name, arguments) = function(call)?;
            ensure!(
                open.insert(id),
                "Duplicate tool call in the same replay batch"
            );
            match protocol {
                Protocol::Responses => wire.push(
                    json!({"type":"function_call","call_id":id,"name":name,"arguments":arguments}),
                ),
                Protocol::ChatCompletions => chat_calls.push(
                    json!({"type":"function","id":id,"function":{"name":name,"arguments":arguments}}),
                ),
            }
        }
        if let Some(id) = result_id(item)? {
            ensure!(
                open.remove(id),
                "Tool result has no matching call in local history"
            );
            let output = item["output"]
                .as_str()
                .or_else(|| item["content"].as_str())
                .context("Saved tool output is missing its text")?;
            match protocol {
                Protocol::Responses => {
                    wire.push(json!({"type":"function_call_output","call_id":id,"output":output}))
                }
                Protocol::ChatCompletions => {
                    chat_results.push(json!({"role":"tool","tool_call_id":id,"content":output}));
                    if open.is_empty() {
                        if let Some(assistant) =
                            wire.last_mut().filter(|item| item["role"] == "assistant")
                        {
                            assistant["tool_calls"] = json!(std::mem::take(&mut chat_calls));
                        } else {
                            wire.push(json!({
                                "role":"assistant", "content":null,
                                "tool_calls":std::mem::take(&mut chat_calls)
                            }));
                        }
                        wire.append(&mut chat_results);
                    }
                }
            }
        }
    }
    ensure!(
        allow_pending || open.is_empty(),
        "Saved history has an incomplete tool exchange; handle its pending operation before continuing"
    );
    Ok(wire)
}
