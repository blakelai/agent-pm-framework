//! Ordinary conversation. Only a pending interaction or an interrupted dispatch
//! can suspend a tool. Neither model prose nor plan state schedules a turn.
use super::*;
mod authoring;
mod citations;
pub(super) mod contract;
mod decisions;
mod discovery;
mod draft;
mod handoff;
mod interaction;
mod links;
mod methods;
mod operands;
pub(super) use methods::Selection;
pub(super) mod requests;
use std::collections::BTreeMap;
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct State {
    native: bool,
    recheck: bool,
    submission: Option<Value>,
    pub(super) selection: Selection,
    request_selection: Selection,
    request_standard: String,
    pub(super) instructions: Vec<String>,
    pub(super) plan: Vec<Value>,
    window: handoff::Window,
    pins: BTreeMap<String, discovery::Pin>,
    references: crate::claims::Handles,
    answers: BTreeMap<String, Value>,
    // Acknowledging an open issue grants no authority to settle it.
    open_captures: BTreeMap<String, String>,
    declined: BTreeMap<String, String>,
    waiting: Option<Value>,
    #[serde(skip)]
    pub(super) apply_preview: bool,
    confirmation: Option<String>,
    display: Option<String>,
    proposed: Option<grilling::Phase>,
    pub(super) denied: Vec<String>,
}
impl State {
    fn render(&self, steps: &[Value]) -> Result<String> {
        ensure!(
            serde_json::to_vec(steps)?.len() <= 65536,
            "Shorten the advisory plan to 64 KiB"
        );
        let text = format!(
            "\nUser instructions in order (later steering takes precedence) and advisory checklist\n{}\n",
            json!({"instructions":self.instructions,"steps":steps,"plan_updated_this_turn":self.window.planned})
        );
        ensure!(text.len() < 180000, "Instruction snapshot too large");
        Ok(text)
    }
    pub(super) fn snapshot(&self) -> Result<String> {
        // Preserve oversized legacy data for inspection. Always retain the instructions.
        self.render(&self.plan).or_else(|_| {
            Ok(format!(
                "{}\nOversized advisory plan omitted. Replace it with a shorter update_plan.",
                self.render(&[])?
            ))
        })
    }
}
impl Session {
    pub fn submission(&self) -> Option<&Value> {
        self.chat.as_ref()?.submission.as_ref()
    }
    pub fn chat(config: &Config) -> Result<Self> {
        let mut s = Self::new(config, "workflow")?;
        s.stage.clear();
        s.chat = Some(State::default());
        Ok(s)
    }
    pub fn is_chat(&self) -> bool {
        self.chat.is_some()
    }
    pub(crate) fn clear_interaction(&mut self, denied: bool) {
        if let Some(chat) = &mut self.chat {
            if denied && let Some(call) = self.pending.first() {
                chat.denied.push(hash(call.arguments.as_bytes()));
            }
            chat.apply_preview = false;
            chat.waiting = None;
            chat.confirmation = None;
            chat.proposed = None;
            chat.display = None;
        }
    }
    pub(super) fn verify_chat_confirmation(&self, call: &Call) -> Result<()> {
        ensure!(
            self.chat.as_ref().and_then(|c| c.confirmation.as_ref())
                == Some(&hash(&serde_json::to_vec(call)?)),
            "Confirmation arguments changed"
        );
        Ok(())
    }
    fn state(&mut self) -> &mut State {
        self.chat.as_mut().expect("ordinary Chat")
    }
}
impl Runtime {
    /// Queue one local request in a ready session. The same dispatch,
    /// approval, recovery and execution ledger serve both author adapters.
    pub fn submit_document(&self, s: &mut Session, request: Value) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            name: String,
            arguments: Value,
            #[serde(default)]
            recheck: bool,
        }
        let Request {
            name,
            arguments,
            recheck,
        } = serde_json::from_value(request)?;
        ensure!(
            matches!(name.as_str(), "read" | "write_draft"),
            "Submit read or write_draft"
        );
        ensure!(
            s.is_chat()
                && s.pending.is_empty()
                && s.interaction().is_none()
                && matches!(s.status, Status::Ready | Status::Completed),
            "Use a ready session with no pending interaction"
        );
        let call = Call {
            id: format!("native-{}", uuid::Uuid::new_v4()),
            execution_id: None,
            name,
            arguments: arguments.to_string(),
        };
        let item = json!({"type":"function_call","name":call.name,"arguments":call.arguments,"call_id":call.id});
        let mut calls = vec![call];
        s.record_tool_executions(&mut calls)?;
        let guidance = s.method_context(&self.workspace)?;
        s.skill_history.push(Activation {
            at: chrono::Utc::now().to_rfc3339(),
            skills: guidance.stamps,
        });
        let completion = crate::provider::Completion {
            calls,
            items: vec![item],
            text: String::new(),
            reasoning: String::new(),
            usage: None,
        };
        s.preview_drafts = true;
        s.state().native = true;
        s.state().recheck = recheck;
        s.state().submission = None;
        s.status = Status::Ready;
        self.enqueue(s, completion);
        self.save(s)
    }
    fn enqueue(&self, s: &mut Session, completion: crate::provider::Completion) {
        self.provider.append_completion(&mut s.history, &completion);
        let chat = s.state();
        chat.request_selection.clone_from(&chat.selection);
        chat.request_standard = hash(grounding::STANDARD.as_bytes());
        s.pending = completion.calls;
    }
    pub(super) async fn chat_turn(
        &self,
        s: &mut Session,
        mut approved: Option<String>,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
        steering: &CancellationToken,
    ) -> Result<()> {
        let mut context = step_context::AuthorContext::default();
        let mut rejected = std::collections::HashMap::new();
        while s.status == Status::Running && !steering.is_cancelled() {
            ensure!(!cancel.is_cancelled(), "Cancelled");
            if self.pause_for_limit(s, events)? {
                break;
            }
            if let Some(call) = s.pending.first().cloned() {
                let receipt = s.pending_receipt(&self.store, &call)?;
                let value = if let Some((state, result)) = receipt {
                    if !matches!(state.as_str(), "completed" | "reconciled") {
                        s.status = Status::NeedsReconciliation;
                        bail!("Inspect operation {} before continuing", call.local_id())
                    }
                    let raw = result.context("Missing saved receipt")?;
                    serde_json::from_str(&raw)
                        .unwrap_or(json!({"status":"reconciled","observation":raw}))
                } else {
                    let _ = events.send(Event::Tool {
                        call: call.clone(),
                        state: ToolState::Requested,
                        result: None,
                    });
                    s.verify_pending_methods(&self.workspace)?;
                    let authorized = approved.take().as_deref() == Some(call.local_id())
                        && s.approval_decisions.last().is_some_and(|record| {
                            record.decision == Decision::Once
                                && record.call_id == call.id
                                && record.execution_id == call.execution_id
                        });
                    let attempted_path = s.state().attempted_path(&call);
                    let mut execution = Execution {
                        rt: self,
                        s,
                        call: &call,
                        events,
                        cancel,
                        steering,
                        authorized,
                        started: false,
                    };
                    let request = hash(&serde_json::to_vec(&(
                        &call.name,
                        serde_json::from_str::<Value>(&call.arguments).ok(),
                    ))?);
                    let duplicate = rejected.get(&request).cloned();
                    let result = if let Some(receipt) = duplicate {
                        Ok(Some(receipt))
                    } else {
                        execution.invoke().await
                    };
                    let started = execution.started;
                    let mut value = match result {
                        Ok(Some(value)) => value,
                        Ok(None) => {
                            self.save(s)?;
                            break;
                        }
                        Err(e) if started => {
                            s.status = Status::NeedsReconciliation;
                            return Err(
                                e.context(format!("Unknown outcome for {}", call.local_id()))
                            );
                        }
                        Err(e)
                            if cancel.is_cancelled()
                                || steering.is_cancelled()
                                || s.state().waiting.is_some()
                                || s.status != Status::Running =>
                        {
                            return Err(e);
                        }
                        Err(e) => {
                            json!({"status":"rejected","findings":[{"code":"invalid_request","field":call.name,"reason":format!("{e:#}")}]})
                        }
                    };
                    if !matches!(value["status"].as_str(), Some("saved" | "unchanged"))
                        && let Some(path) = attempted_path
                    {
                        value["attempted_path"] = json!(path);
                    }
                    if started {
                        if let Err(error) = self.store.finish_call_with_session(
                            &s.id,
                            call.local_id(),
                            "completed",
                            &value.to_string(),
                            s,
                        ) {
                            s.status = Status::NeedsReconciliation;
                            return Err(error.context(format!(
                                "Unconfirmed receipt for operation {}",
                                call.local_id()
                            )));
                        }
                    } else {
                        self.store.record_local(s, &call, &value.to_string())?;
                    }
                    value
                };
                let output = value.to_string();
                self.provider.append_tool(&mut s.history, &call, &output);
                s.pending.remove(0);
                s.pending_approval = None;
                s.state().apply_preview = false;
                s.draft_preview = None;
                s.state().confirmation = None;
                s.state().display = None;
                s.state().proposed = None;
                let _ = events.send(Event::Tool {
                    call: call.clone(),
                    state: ToolState::ResultRecorded,
                    result: Some(output),
                });
                if s.state().native {
                    s.state().submission = Some(value.clone());
                }
                let repeated = if value["status"] == "rejected" {
                    let request = hash(&serde_json::to_vec(&(
                        &call.name,
                        serde_json::from_str::<Value>(&call.arguments).ok(),
                    ))?);
                    rejected.insert(request, value.clone()).is_some()
                } else {
                    if matches!(value["status"].as_str(), Some("saved" | "published")) {
                        rejected.clear();
                    }
                    false
                };
                if value["status"] == "failed" || repeated {
                    s.status = Status::Failed;
                    s.error = Some(value.to_string());
                }
                self.save(s)?;
                continue;
            }
            if s.state().native {
                s.status = Status::Completed;
                break;
            }
            let snapshot = context.snapshot(self, s, events)?;
            let Some(mut completion) = self
                .send_author(s, snapshot, events, cancel, steering)
                .await?
            else {
                break;
            };
            ensure!(!completion.refused(), "Provider refused this request");
            ensure!(
                !completion.calls.is_empty() || !completion.text.trim().is_empty(),
                "Empty response"
            );
            s.record_tool_executions(&mut completion.calls)?;
            s.usage = completion.usage.clone();
            s.last_output = completion.text.clone();
            if self.config.active()?.protocol == crate::config::Protocol::ChatCompletions
                && !completion.reasoning.is_empty()
            {
                s.reasoning_summaries
                    .insert(s.history.len(), completion.reasoning.clone());
            }
            self.enqueue(s, completion);
            if s.pending.is_empty() {
                s.status = Status::Completed;
            }
            self.save(s)?;
        }
        Ok(())
    }
}
struct Execution<'a> {
    rt: &'a Runtime,
    s: &'a mut Session,
    call: &'a Call,
    events: &'a UnboundedSender<Event>,
    cancel: &'a CancellationToken,
    steering: &'a CancellationToken,
    authorized: bool,
    started: bool,
}
impl Execution<'_> {
    fn begin(&mut self) -> Result<()> {
        ensure!(
            !self.cancel.is_cancelled() && !self.steering.is_cancelled(),
            "Cancelled before dispatch"
        );
        self.s.verify_pending_methods(&self.rt.workspace)?;
        self.rt.store.begin_call(
            &self.s.id,
            self.call.local_id(),
            &self.call.name,
            &self.call.arguments,
        )?;
        self.started = true;
        let _ = self.events.send(Event::Tool {
            call: self.call.clone(),
            state: ToolState::Running,
            result: None,
        });
        Ok(())
    }
    async fn invoke(&mut self) -> Result<Option<Value>> {
        let a: Value = serde_json::from_str(&self.call.arguments)?;
        let specs = if self.s.state().native
            && a.get("metadata").is_some()
            && self.call.name == "write_draft"
        {
            State::default().specs()
        } else {
            self.s.state().specs()
        };
        let name = self.call.name.as_str();
        if self
            .s
            .state()
            .denied
            .contains(&hash(self.call.arguments.as_bytes()))
        {
            return Ok(Some(json!({"status":"denied"})));
        }

        let spec = specs
            .iter()
            .chain(self.rt.mcp.specs())
            .find(|v| v.name == name)
            .with_context(|| {
                format!(
                    "Unavailable tool. Choose an advertised tool: {}. Follow its argument schema.",
                    specs
                        .iter()
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })?;
        if name == "write_draft" && (!self.s.state().native || a.get("metadata").is_some()) {
            authoring::check_form(&a)?;
        }
        tools::validate_arguments(&spec.parameters, &a)?;
        let w = &self.rt.workspace;
        Ok(Some(match name {
            "update_plan" => {
                let steps = a["steps"].as_array().unwrap();
                let mut ids = std::collections::HashSet::new();
                ensure!(
                    steps.iter().all(|v| ids.insert(&v["id"])),
                    "Duplicate step id"
                );
                self.s.state().replace_plan(steps)?;
                json!({"status":"updated","steps":steps})
            }
            "search" => discovery::search(w, &a).await?,
            contract::READ if a["target"]["kind"] == "skill" => self
                .s
                .activate_method(w, tools::string(&a["target"], "name")?)?,
            contract::READ => discovery::read(w, self.s, &a).await?,
            "ask_clarification" => return self.ask(&a),
            "propose_decision" => return self.publish(&a),
            "write_draft" => return self.write(&a).await,
            _ => {
                let args = if name == "pm" {
                    contract::native_args(&a)?
                } else {
                    a
                };
                if tools::requires_approval(name, &args) && !self.authorized {
                    self.s.pending_approval = Some(self.rt.approval_grant(self.call)?);
                    let display = format!("{}\n{}", name, serde_json::to_string_pretty(&args)?);
                    self.s.state().confirmation =
                        Some(hash(serde_json::to_vec(self.call)?.as_slice()));
                    self.s.state().display = Some(display.clone());
                    let _ = self.events.send(Event::Notice(display));
                    self.s.status = Status::WaitingApproval;
                    let _ = self.events.send(Event::Tool {
                        call: self.call.clone(),
                        state: ToolState::ApprovalRequired,
                        result: None,
                    });
                    return Ok(None);
                }
                self.begin()?;
                let mut result = if name == "pm" {
                    tools::execute(w, name, &args).await?
                } else {
                    self.rt.mcp.call(name, args.clone()).await?
                };
                if name == "pm"
                    && args["command"] == "plan"
                    && let Ok(data) =
                        discovery::read(w, self.s, &json!({"target":crate::schedule::PEOPLE})).await
                {
                    for field in ["operands", "comparison_templates", "comparison_guidance"] {
                        if let Some(v) = data.get(field) {
                            result[field] = v.clone();
                        }
                    }
                    if let Some(issue) = data.get("operand_issue") {
                        result["operand_issue"] = issue.clone()
                    }
                }
                if args["command"] == "validate" {
                    result["valid"] = json!(result["exit_code"] == 0);
                }
                json!({"status":"completed","result":result})
            }
        }))
    }
}
