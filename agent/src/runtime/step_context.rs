//! Request-local projection. No provider state, cached authority or saved wire deltas.
use super::*;

#[derive(Default)]
pub(super) struct AuthorContext {
    announced: bool,
}

pub(super) struct Guidance {
    // Preserve the existing review identity (core + effective methods, no catalog).
    stable: StableContext,
    methods: String,
    stamps: Vec<skills::SkillStamp>,
    pub(super) tools: Vec<ToolSpec>,
}

struct StableContext {
    core: String,
    catalog: String,
}

struct StepContext {
    methods: String,
    evidence: String,
    tools: Vec<ToolSpec>,
}

pub(super) struct ContextSnapshot {
    pub(super) terminal: crate::provider::Terminal,
    stable: StableContext,
    task: String,
    step: StepContext,
    history: Vec<Value>,
}

impl Guidance {
    pub(super) fn review_basis(&self) -> String {
        [&*self.stable.core, &self.methods].concat()
    }
    fn len(&self) -> usize {
        self.stable.core.len() + self.stable.catalog.len() + self.methods.len()
    }
}

impl ContextSnapshot {
    pub(super) async fn complete(
        &self,
        runtime: &Runtime,
        terminal: &mut crate::provider::Terminal,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
    ) -> Result<crate::provider::Completion> {
        let g = &self.stable;
        let instructions = [
            &*g.core,
            &self.step.methods,
            &g.catalog,
            &self.task,
            &self.step.evidence,
        ]
        .concat();
        runtime
            .provider
            .send_observed(
                runtime
                    .provider
                    .request_body(&instructions, &self.history, &self.step.tools),
                events,
                cancel,
                terminal,
            )
            .await
    }
}

impl Runtime {
    fn core_instructions(&self, s: &Session) -> Result<String> {
        let mut prompt = format!(
            include_str!("../../resources/prompts/author/core.md"),
            document_language = self.workspace.language()?
        );
        if self.workspace.delivery_focused()? {
            prompt.push_str(clarification::DELIVERY_POLICY);
            prompt.push_str(include_str!(
                "../../resources/prompts/author/delivery-focused.md"
            ));
        }
        if self.interactive_chat {
            prompt.push_str(include_str!(
                "../../resources/prompts/author/interactive.md"
            ));
        }
        if let Some(language) = &s.response_language {
            crate::config::validate_response_language(language)?;
            prompt.push_str(&format!(
                include_str!("../../resources/prompts/author/response-language.md"),
                language = language
            ));
        }
        prompt.push_str(include_str!("../../resources/prompts/author/skills.md"));
        // Keep governance ahead of task methods and untrusted project data.
        for path in REQUIRED_GOVERNANCE {
            prompt.push_str(&format!(
                "\n--- Governance: {path} ---\n{}",
                self.workspace.read(path)?
            ));
        }
        prompt.push_str(include_str!("../../resources/prompts/author/operations.md"));
        Ok(prompt)
    }

    fn guidance(&self, s: &Session) -> Result<Guidance> {
        if let Some(chat) = &s.chat {
            let skills::Guidance {
                catalog,
                methods,
                stamps,
            } = s.method_context(&self.workspace)?;
            let mut core = format!(
                include_str!("../../resources/prompts/author/chat.md"),
                language = self.workspace.language()?,
                response = s.response_language.as_deref().unwrap_or("user language")
            );
            for path in REQUIRED_GOVERNANCE {
                core.push_str(&format!(
                    "\n--- Governance: {path} ---\n{}",
                    self.workspace.read(path)?
                ));
            }
            core.push('\n');
            core.push_str(grounding::STANDARD);
            let mut tools = chat.specs();
            tools.extend_from_slice(self.mcp.specs());
            ensure!(
                core.len() + catalog.len() + methods.len() < 180000,
                "Context too large"
            );
            return Ok(Guidance {
                stable: StableContext { core, catalog },
                methods,
                stamps,
                tools,
            });
        }
        let stable = self.core_instructions(s)?;
        let mut prompt = String::new();
        let skills::Guidance {
            catalog,
            methods,
            stamps,
        } = Catalog::activate(&self.workspace, &s.task_skills()?)?;
        let delivery = stamps.iter().any(|stamp| {
            matches!(
                stamp.name.as_str(),
                "pm-workflow" | "pm-estimate" | "pm-backlog" | "pm-prd"
            )
        });
        if s.selection().is_none() && delivery {
            prompt.push_str(include_str!("../../resources/prompts/author/delivery.md"));
            if self.workspace.delivery_focused()? {
                prompt.push_str(ESTIMATE_SCOPE);
                if self.workspace.language()? == "zh-TW" {
                    prompt.push_str(include_str!(
                        "../../resources/prompts/author/estimate-zh-TW.md"
                    ));
                }
            }
            if self.interactive_chat {
                prompt.push_str(include_str!("../../resources/prompts/author/capacity.md"));
                if s.questions.iter().any(|q| q.is_pending()) {
                    prompt.push_str(include_str!("../../resources/prompts/author/deferred.md"));
                }
            }
        }
        prompt.push_str(&methods);
        ensure!(
            stable.len() + prompt.len() + catalog.len() < 180_000,
            "Governance context too large; review selected instructions"
        );
        let mut specs = tools::specs();
        specs.extend_from_slice(self.mcp.specs());
        if self.interactive_chat
            && s.chat_objective.is_some()
            && !s.goal.as_ref().is_some_and(Goal::is_active)
        {
            specs.extend(task::delegation::specs());
        }
        specs.push(ToolSpec {
            name: "resolve_clarification".into(),
            description: tool_text!(clarification.resolve_clarification).into(),
            parameters: json!({
                "type":"object","properties":{
                    "path":{"type":"string","description":tool_text!(clarification.path)},
                    "resolution":{"type":"string","description":tool_text!(clarification.resolution)},
                    "disposition":{"type":"string","description":tool_text!(clarification.disposition),"enum":["decision","partial_decision","deferred","ambiguous","partial_estimate","expected_only","confirm_ranges"]},
                    "pbi_path":{"type":"string","description":tool_text!(clarification.pbi_path)},
                    "expected_days":{"type":"number","description":tool_text!(clarification.expected_days)},
                    "pending_question":{"type":"string","description":tool_text!(clarification.pending_question)},
                    "unresolved":{"type":"string","description":tool_text!(clarification.unresolved)}
                },"required":["path","resolution","disposition"],"additionalProperties":false
            }),
        });
        if s.selection().is_some() {
            if let Some(write) = specs.iter_mut().find(|t| t.name == "write_draft") {
                write.description = tool_text!(write_draft.selected).into();
            }
            specs.retain(|t| {
                matches!(
                    t.name.as_str(),
                    "read_document"
                        | "query_documents_v2"
                        | "query_context"
                        | "system_context"
                        | "list_source_files"
                        | "write_draft"
                )
            });
        }

        Ok(Guidance {
            stable: StableContext {
                core: stable,
                catalog,
            },
            methods: prompt,
            stamps,
            tools: specs,
        })
    }
}

impl Runtime {
    fn checked_guidance(&self, s: &Session) -> Result<(Guidance, bool)> {
        let g=self.guidance(s).with_context(|| format!(
            "Cannot prepare Chat instructions\nStage: {}\nVault: {}\nRequired guidance must be present and readable before contacting the model.",
            s.stage, self.workspace.root.display()
        ))?;
        let changed = s
            .skill_history
            .last()
            .is_some_and(|last| last.skills != g.stamps);
        ensure!(
            s.pending.is_empty() || !changed,
            "Skills changed while a tool is pending; restore the recorded versions or review the queue before continuing"
        );
        if let Some(op) = s.operation.as_ref().filter(|op| op.selection.is_some()) {
            let digest = hash(g.review_basis().as_bytes());
            if let Some(pin) = &op.guidance_sha256 {
                ensure!(
                    pin == &digest && !changed,
                    "Selected guidance changed. Restore the recorded versions or select again."
                );
            } else {
                // Older sessions have only the activation recorded at dispatch.
                ensure!(
                    op.start >= s.history.len() || !changed,
                    "Selected Skills changed. Restore the recorded versions or select again."
                );
            }
        }

        Ok((g, changed))
    }

    pub(super) fn review_guidance_digest(&self, s: &Session) -> Result<String> {
        Ok(hash(self.checked_guidance(s)?.0.review_basis().as_bytes()))
    }
    pub(super) fn validate_selected_guidance(&self, s: &Session) -> Result<()> {
        self.checked_guidance(s).map(|_| ())
    }

    // No activation, repinning or request reservation at a review checkpoint.
    pub(super) fn check_review_guidance(&self, s: &mut Session, call: &Call) -> Result<()> {
        s.verify_pending_methods(&self.workspace)?;
        if s.selection().is_some() {
            ensure!(
                s.operation
                    .as_ref()
                    .and_then(|op| op.guidance_sha256.as_ref())
                    .is_some(),
                "Missing selected guidance pin"
            );
            if let Err(error) = self.validate_selected_guidance(s) {
                if let Some(op) = s.operation.as_mut() {
                    op.guidance_pause = Some(call.local_id().to_owned());
                }
                return Err(error);
            }
        }
        Ok(())
    }
}

impl AuthorContext {
    pub(super) fn guidance(
        &mut self,
        runtime: &Runtime,
        s: &mut Session,
        events: &UnboundedSender<Event>,
    ) -> Result<Guidance> {
        let (g, changed) = runtime.checked_guidance(s)?;
        if let Some(op) = s.operation.as_mut() {
            if op.selection.is_some() && op.guidance_sha256.is_none() {
                op.guidance_sha256 = Some(hash(g.review_basis().as_bytes()));
            }
            op.guidance_pause = None;
        }
        if !self.announced || changed {
            let active = g
                .stamps
                .iter()
                .map(|skill| skill.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            s.skill_history.push(Activation {
                at: chrono::Utc::now().to_rfc3339(),
                skills: g.stamps.clone(),
            });
            runtime.save(s)?;
            let _ = events.send(Event::Notice(format!("Active Skills: {active}")));
            self.announced = true;
        }
        Ok(g)
    }

    pub(super) fn snapshot(
        &mut self,
        runtime: &Runtime,
        s: &mut Session,
        events: &UnboundedSender<Event>,
    ) -> Result<ContextSnapshot> {
        let mut guidance = self.guidance(runtime, s, events)?;
        if !s.is_chat() {
            guidance.tools.retain(|t| s.available_during_task(&t.name));
        }
        let active = runtime.config.active()?;
        let protocol = &active.protocol;
        let changed = runtime.provider_changed(s)?;
        let portable = if changed {
            s.history.len()
        } else {
            s.portable_history
        };
        let window = crate::compaction::prepare(&runtime.workspace, s)?;
        let archived_items = window.archived_items;
        let prefix = portable.saturating_sub(archived_items);
        let mut wire_history = if prefix > 0 {
            // A compacted window prepends one protocol-neutral digest message.
            let cutoff = prefix + usize::from(archived_items > 0);
            let historical = window
                .history
                .get(..cutoff)
                .context("Provider replay boundary is outside the saved history")?;
            let mut wire = replay::encode_portable(historical, protocol, archived_items)?;
            wire.extend_from_slice(&window.history[cutoff..]);
            crate::chat_images::hydrate(&runtime.workspace, &wire, protocol)?
        } else {
            crate::chat_images::hydrate(&runtime.workspace, &window.history, protocol)?
        };
        if let Some((checkpoint, report)) = window.update {
            s.context_checkpoint = Some(checkpoint);
            runtime.save(s)?;
            let _ = events.send(Event::ContextCompacted(report));
        }
        s.provider_identity = Some(replay::identity(active));
        s.provider_fingerprint = fingerprint(&runtime.config)?;
        s.portable_history = portable;
        if changed {
            let _ = events.send(Event::Notice(format!(
                "Continuing saved conversation with provider {} (model {}).",
                runtime.config.provider, active.model
            )));
        }
        if let Some(chat) = &s.chat {
            let mut task = chat.snapshot()?;
            task.push_str(&chat.decision_context(s, &runtime.workspace, &mut wire_history)?);
            let terminal = crate::provider::Terminal {
                context_sha256: hash(&serde_json::to_vec(&(
                    &guidance.stable.core,
                    &guidance.methods,
                    &task,
                ))?),
                ..Default::default()
            };
            return Ok(ContextSnapshot {
                terminal,
                stable: guidance.stable,
                task,
                step: StepContext {
                    methods: guidance.methods,
                    tools: guidance.tools,
                    evidence: String::new(),
                },
                history: wire_history,
            });
        }
        let receipts = s.clarification_receipts(&runtime.workspace)?;
        // Preserve the previous diagnosis across compaction without treating
        // old gaps as current readiness or including them in review identity.
        let previous = match s
            .operation
            .as_ref()
            .filter(|op| op.selection.is_some() && op.start < s.history.len())
            .and_then(|op| op.pause.as_ref())
        {
            Some(stop) => format!(
                include_str!("../../resources/prompts/task/previous-pause.md"),
                pause = serde_json::to_string(stop)?
            ),
            None => String::new(),
        };

        let pins = if s.selection().is_some()
            && let Some(packet) = s.check_revision_pins(&runtime.workspace)?
        {
            let archive = source_refs::archive_context(&runtime.workspace, packet.pins())?;
            let pins = packet
                .sources
                .iter()
                .map(|s| (&s.path, &s.sha256))
                .collect::<Vec<_>>();
            format!(
                include_str!("../../resources/prompts/task/revision-evidence.md"),
                archive = archive,
                pins = serde_json::to_string(&pins)?
            )
        } else {
            String::new()
        };
        let evidence = format!(
            "{previous}{pins}{}{}",
            if s.selection().is_none() {
                s.estimate_context(&runtime.workspace)
            } else {
                String::new()
            },
            grilling::author_context(&receipts, &mut wire_history)?
        );
        const MAX_INSTRUCTIONS: usize = 180_000;
        let available = MAX_INSTRUCTIONS.saturating_sub(guidance.len() + evidence.len());
        let task = s.task_instructions(
            &runtime.workspace,
            &receipts,
            available,
            &mut wire_history,
            archived_items,
        )?;
        // Ordinals must refer only to reads that survived the task window.
        collapse_reads(&mut wire_history);
        ensure!(
            task.len() < available,
            "Governance context too large with clarification receipts"
        );
        let profile = runtime.config.active()?;
        let terminal = crate::provider::Terminal {
            context_sha256: hash(&serde_json::to_vec(&(
                &profile.model,
                &guidance.stable.core,
                &profile.protocol,
                &s.goal,
                &task,
                &guidance.methods,
                // A prior pause describes the last attempt, not new evidence.
                &evidence[previous.len()..],
                guidance.tools.iter().map(|t| &t.name).collect::<Vec<_>>(),
                &receipts,
            ))?),
            published: receipts
                .iter()
                .filter(|r| matches!(r, grilling::ClarificationReceipt::Published { .. }))
                .count(),
            pending_targets: receipts
                .iter()
                .flat_map(|r| r.draft_targets())
                .filter(|(_, r)| r["state"] == "pending")
                .count(),
            ..Default::default()
        };
        Ok(ContextSnapshot {
            terminal,
            stable: guidance.stable,
            task,
            step: StepContext {
                methods: guidance.methods,
                tools: guidance.tools,
                evidence,
            },
            history: wire_history,
        })
    }
}

// Only point to an earlier, byte-identical read result in this hydrated window.
// IDs can repeat across responses. They pair calls with results, never identify data.
fn collapse_reads(history: &mut [Value]) {
    use std::collections::HashMap;
    let mut pending = HashMap::new();
    let mut first = HashMap::new();
    let mut ordinal = 0;
    for item in history {
        for call in replay::calls(item) {
            if let Ok(id) = replay::call_id(call) {
                let function = call.get("function").unwrap_or(call);
                pending.insert(id.to_owned(), function["name"] == "read_document");
            }
        }
        let Ok(Some(id)) = replay::result_id(item) else {
            continue;
        };
        if pending.remove(id) != Some(true) {
            continue;
        }
        ordinal += 1;
        let key = if item["role"] == "tool" {
            "content"
        } else {
            "output"
        };
        let Some(text) = item[key].as_str().filter(|t| t.len() > 256) else {
            continue;
        };
        let Ok(data) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        if !data["path"].is_string() || !data["sha256"].is_string() || !data["content"].is_string()
        {
            continue;
        }
        let index = *first.entry(text.to_owned()).or_insert(ordinal);
        if index != ordinal {
            let reference=json!({"identical_to_read_document_result_in_this_request_counting_from_one":index,"path":data["path"],"sha256":data["sha256"]}).to_string();
            if reference.len() < text.len() {
                item[key] = json!(reference);
            }
        }
    }
}
