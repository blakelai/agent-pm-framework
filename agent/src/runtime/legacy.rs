//! Recovery for saved pre-contract sessions, explicit Goals and legacy evaluation.
use super::*;
impl Runtime {
    pub(super) async fn legacy_turn(
        &self,
        s: &mut Session,
        mut approved: Option<String>,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
        steering: &CancellationToken,
    ) -> Result<()> {
        if steering.is_cancelled() {
            return Ok(());
        }
        if self.pause_for_limit(s, events)? {
            return Ok(());
        }
        let record_tool = |history: &mut Vec<Value>, call: &Call, result: &str| {
            self.provider.append_tool(history, call, result);
            let _ = events.send(Event::Tool {
                call: call.clone(),
                state: ToolState::ResultRecorded,
                result: Some(result.into()),
            });
        };
        let reject_question_round =
            |s: &mut Session, call: &Call, error: &anyhow::Error| -> Result<()> {
                let message = format!("{error:#}");
                let _ = events.send(Event::Notice(message.clone()));
                let receipt = json!({"status":"invalid_question_scope","error":message});
                record_tool(&mut s.history, call, &receipt.to_string());
                s.pending.remove(0);
                for later in s.pending.drain(..) {
                    record_tool(
                        &mut s.history,
                        &later,
                        r#"{"status":"blocked_by_clarification"}"#,
                    );
                }
                self.save(s)
            };
        let _ = events.send(Event::Progress {
            phase: Phase::PreparingConversation,
            message: msg!(progress.preparing).into(),
        });
        if let Some(selection) = s.selection()
            && s.exhausted()
            && s.pending.is_empty()
        {
            selection.verify(&self.workspace, s)?;
            s.status = Status::Completed;
            return Ok(());
        }
        let mut context = step_context::AuthorContext::default();
        let mut discovery = std::collections::BTreeSet::new();
        let mut plan_attempts = std::collections::BTreeSet::new();
        'author: loop {
            if cancel.is_cancelled() {
                bail!("Cancelled");
            }
            if steering.is_cancelled() {
                return Ok(());
            }
            if self.pause_for_limit(s, events)? {
                return Ok(());
            }
            let pending = if s.pending.is_empty() {
                None
            } else {
                Some(context.guidance(self, s, events)?)
            };
            // Only an existing delegation enters this guard. A duplicate
            // create is rejected by task_control and supplies no new evidence.
            let plan_batch = s.delegation.as_ref().is_some_and(|p| !p.aside)
                && s.selection().is_none()
                && !s.pending.is_empty()
                && s.pending.iter().all(|c| {
                    matches!(c.name.as_str(), "create_task" | "update_task")
                        || Session::task_read(&c.name)
                });
            let mut plan_reads = vec![];
            let batch_start = s.history.len();
            let mut reads = Vec::new();
            let mut attempted_decision_write = false;
            let mut phase_changed = false;
            while !s.pending.is_empty() {
                ensure!(!cancel.is_cancelled(), "Cancelled before the next tool");
                if steering.is_cancelled() {
                    return Ok(());
                }
                if let Some(selection) = s.selection() {
                    selection.verify(&self.workspace, s)?;
                    attempted_decision_write = s.pending[0].name == "write_draft";
                    ensure!(
                        !attempted_decision_write || s.pending.len() == 1,
                        "Submit a single draft write as the final call"
                    );
                }
                let mut call = s.pending[0].clone();
                let _ = events.send(Event::Tool {
                    call: call.clone(),
                    state: ToolState::Requested,
                    result: None,
                });
                ensure!(
                    call.arguments.len() <= 64 * 1024,
                    "Tool arguments exceed 64 KiB; split the operation into reviewable documents"
                );
                let mut args: Value = serde_json::from_str(&call.arguments)
                    .context("Tool arguments are invalid JSON")?;
                if plan_batch && Session::task_read(&call.name) {
                    plan_reads.push((s.history.len(), call.name.clone(), args.clone()));
                }
                let guidance = pending.as_ref().context("Missing pending author context")?;
                if s.scheduled_revision()
                    && call.name == "ask_clarification"
                    && s.pending.iter().any(|c| c.name == "write_draft")
                {
                    let blocker = self.parallel_questions(s, &guidance.tools)?;
                    s.pending.retain(|c| {
                        if c.name != "ask_clarification" {
                            return true;
                        }
                        record_tool(
                            &mut s.history,
                            c,
                            r#"{"status":"outside_selected_operation","question_created":false}"#,
                        );
                        false
                    });
                    if let Some(stop) = blocker {
                        for skipped in s.pending.drain(..) {
                            record_tool(
                                &mut s.history,
                                &skipped,
                                r#"{"status":"blocked_by_clarification"}"#,
                            );
                        }
                        s.pause_for_readiness(stop, events);
                        return Ok(());
                    }
                    self.save(s)?;
                    continue;
                }
                if s.selection().is_some() && !attempted_decision_write {
                    reads.push((call.name.clone(), args.clone()));
                }
                let system = &guidance.review_basis();
                let spec = guidance
                    .tools
                    .iter()
                    .find(|t| t.name == call.name)
                    .with_context(|| format!("Unknown tool requested: {}", call.name))?;
                if let Err(e) = tools::validate_arguments(&spec.parameters, &args) {
                    record_tool(
                        &mut s.history,
                        &call,
                        &json!({"error":e.to_string()}).to_string(),
                    );
                    s.pending.remove(0);
                    self.save(s)?;
                    continue;
                }
                // A crash after dispatch never silently repeats a potentially completed operation.
                if let Some((status, result)) = s.pending_receipt(&self.store, &call)? {
                    if matches!(status.as_str(), "completed" | "reconciled") {
                        record_tool(&mut s.history, &call, &result.unwrap_or_default());
                        s.pending.remove(0);
                        s.draft_preview = None;
                        self.save(s)?;
                        continue;
                    }
                    if let Some(plan) =
                        QuestionIntent::from_receipt(&call, &status, result.as_deref())?
                    {
                        self.finish_questions(s, plan, events)?;
                        if s.status == Status::Running {
                            continue;
                        }
                        return Ok(());
                    }
                    s.status = Status::NeedsReconciliation;
                    self.save(s)?;
                    let _ = events.send(Event::Notice(format!(
                        msg!(fmt progress.reconcile),
                        call.name
                    )));
                    return Ok(());
                }
                // Check the execution ledger first. An aside may read context,
                // but a provider cannot use it to advance or replace the task.
                if !s.available_during_task(&call.name) {
                    record_tool(&mut s.history, &call, r#"{"status":"task_suspended"}"#);
                    s.pending.remove(0);
                    self.save(s)?;
                    continue;
                }
                if call.name == "write_draft"
                    && s.draft_preview.is_none()
                    && let Some(prior) = s
                        .draft_reviews
                        .iter()
                        .rev()
                        .find(|r| r.local_id() == call.local_id())
                {
                    for (path, pin) in prior.packet.pins() {
                        ensure!(
                            crate::sources::citation_digest(&self.workspace, path)? == *pin,
                            "Review source changed. Restore it or discard pending and re-plan."
                        );
                    }
                }
                let mut gate = None;
                let mut revision_feedback = None;
                let mut provisional_identity = None;
                ensure!(
                    !attempted_decision_write || !estimate_command(&args),
                    "A decision draft cannot execute an estimate command"
                );
                if call.name == "write_draft" && estimate_command(&args) {
                    if self.interactive_chat {
                        match s.estimate_packet(&self.workspace, &args) {
                            Ok(packet) => {
                                provisional_identity = Some((packet.path, "delivery_plan".into()))
                            }
                            Err(e) => gate = Some(json!({"error":e.to_string()})),
                        }
                    } else {
                        gate = Some(json!({"error":"Interactive draft review required"}));
                    }
                } else if call.name == "write_draft" {
                    // Freeze the exact expansion before gates, preview or dispatch. Preserve the original wire history.
                    let has_refs = args["citations"]
                        .as_array()
                        .is_some_and(|c| c.iter().any(|pin| pin.get("source_ref").is_some()));
                    if let Err(error) = s.resolve_pins(&self.workspace, &mut args).and_then(|()| {
                        ensure!(
                            !has_refs || serde_json::to_vec(&args)?.len() <= 64 * 1024,
                            "Expanded draft exceeds 64 KiB"
                        );
                        Ok(())
                    }) {
                        record_tool(
                            &mut s.history,
                            &call,
                            &json!({"error":error.to_string()}).to_string(),
                        );
                        s.pending.remove(0);
                        s.draft_preview = None;
                        self.save(s)?;
                        continue;
                    }
                    if has_refs {
                        call.arguments = serde_json::to_string(&args)?;
                        s.pending[0] = call.clone();
                        self.save(s)?;
                    }
                    let path = tools::string(&args, "path")?;
                    if let Some(selection) = s.selection() {
                        selection.check_write(&self.workspace, s, &args)?;
                        let assessment = selection.assess(&self.workspace, &args);
                        if !matches!(assessment, Readiness::DraftDependenciesChecked) {
                            ensure!(
                                s.draft_preview.is_none(),
                                "Draft dependencies changed. Discard this preview."
                            );
                            s.pause_decision(&call, record_tool, assessment, events);
                            return Ok(());
                        }
                    }
                    if s.goal.as_ref().is_some_and(|goal| !goal.allows_draft(path)) {
                        record_tool(&mut s.history, &call, &json!({"status":"blocked_by_goal_scope","error":"Draft path is outside the active task goal","path":path}).to_string());
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    let content = tools::string(&args, "content")?;
                    if !self.interactive_chat
                        && parse_note(content)
                            .is_ok_and(|(m, _)| m.get("capacity_source").is_some())
                    {
                        record_tool(&mut s.history,&call,&json!({"error":"Interactive draft review required for conditional capacity"}).to_string());
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    let citations = args["citations"].as_array().context("Missing citations")?;
                    // Scope and source_ref expansion precede repair hints. Reopening an
                    // existing preview only revalidates its original packet below.
                    let parsed = parse_note(content);
                    if let Ok((meta, _)) = &parsed
                        && s.protects_pbi(path, meta)
                    {
                        record_tool(
                            &mut s.history,
                            &call,
                            r#"{"error":"Coverage inputs are read-only. Keep the task scope."}"#,
                        );
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    if s.selection().is_none()
                        && s.draft_preview.is_none()
                        && let Ok((meta, _)) = &parsed
                        && let Some(feedback) =
                            source_refs::evidence_feedback(&self.workspace, &args, meta, None)
                                .unwrap_or_else(|error| Some(json!({"error":error.to_string()})))
                    {
                        record_tool(&mut s.history, &call, &feedback.to_string());
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    // Test the same persisted provenance as prepare_draft. Leave malformed
                    // input on the original diagnostic path; it cannot pass the writer.
                    let rendered = parsed
                        .and_then(|(m, body)| crate::workspace::sourced_note(m, &body, citations));
                    let blocked = clarification::blockers(
                        &self.workspace,
                        path,
                        Some(rendered.as_deref().unwrap_or(content)),
                        citations,
                    )?;
                    for b in &blocked {
                        if s.later_gate_questions.remove(&b.path).is_some()
                            && !s.clarification_round.contains(&b.path)
                        {
                            s.clarification_round.push(b.path.clone());
                        }
                        if !s.blocked_questions.contains(&b.path) {
                            s.blocked_questions.push(b.path.clone());
                        }
                    }
                    // A foreign hold belongs to its original session and takes
                    // precedence over this candidate's repair suggestions.
                    let local_scope = blocked.iter().all(|b| {
                        s.questions
                            .iter()
                            .any(|q| q.is_pending() && q.path == b.path)
                    });
                    if local_scope
                        && s.selection().is_none()
                        && s.draft_preview.is_none()
                        && let Ok(text) = &rendered
                        && let Some(feedback) =
                            source_refs::metadata_feedback(&self.workspace, &args, text)
                                .unwrap_or_else(|error| Some(json!({"error":error.to_string()})))
                    {
                        // Existing candidates must first pass the normal predecessor,
                        // effective-byte and review receipt checks below.
                        if args["expected_hash"].is_string() {
                            revision_feedback = Some(feedback);
                        } else {
                            record_tool(&mut s.history, &call, &feedback.to_string());
                            s.pending.remove(0);
                            self.save(s)?;
                            continue;
                        }
                    }
                    if !blocked.is_empty() {
                        let first_discussion = self.interactive_chat
                            && !self.workspace.path(path)?.exists()
                            && self
                                .first_discussions(s)?
                                .iter()
                                .any(|pair| pair.target == path);
                        // Re-entry is confined to a previously reviewed draft identity in
                        // this session, and to its own still-open questions.
                        if local_scope
                            && let Some(observation) = s.draft_reviews.iter().rev().find(|r| {
                                r.packet.path == path
                                    && r.outcome == Some(grounding::ReviewOutcome::HumanDecision)
                            })
                            && let Ok((meta, _)) = parse_note(&observation.packet.candidate)
                            && let (Some(id), Some(kind @ ("brd" | "plan"))) =
                                (meta["id"].as_str(), meta["type"].as_str())
                        {
                            provisional_identity = Some((id.to_owned(), kind.to_owned()));
                        }
                        // Review a new design only along a pinned lineage carrying these exact
                        // open decisions.
                        if provisional_identity.is_none()
                            && self.interactive_chat
                            && let Ok((m, _)) = parse_note(tools::string(&args, "content")?)
                            && let Some(kind) = m["type"].as_str()
                            && (first_discussion
                                || grounding::design_parent(kind).is_some()
                                || kind == "plan" && m.get("forecast_version").is_some()
                                || kind == "plan"
                                    && m["advisory_only"] == true
                                    && blocked.len() == 1
                                    && s.questions
                                        .iter()
                                        .any(|q| q.is_pending() && q.path == blocked[0].path)
                                || (grounding::standalone_discussion(&m, path)
                                    || grounding::discussion_pair(&m, path)
                                    || kind == "brd"
                                        && blocked.iter().all(|b| {
                                            crate::records::read(&self.workspace, &b.path)
                                                .is_ok_and(|q| {
                                                    s.pinned_sibling(&self.workspace, &q, citations)
                                                })
                                        })
                                    || (kind == "brd"
                                        && self.workspace.path(path)?.exists()
                                        && blocked.iter().all(|b| {
                                            crate::records::read(&self.workspace, &b.path)
                                                .is_ok_and(|q| {
                                                    q.metadata["affected_ids"]
                                                        .as_array()
                                                        .is_some_and(|ids| {
                                                            ids.len() == 2 && ids.contains(&m["id"])
                                                        })
                                                })
                                        })))
                                    && blocked.iter().all(|b| {
                                        s.questions
                                            .iter()
                                            .any(|q| q.is_pending() && q.path == b.path)
                                            && crate::records::read(&self.workspace, &b.path)
                                                .is_ok_and(|q| match s.held_reply(&q) {
                                                    Some(grilling::Hold::Deferred) => true,
                                                    Some(grilling::Hold::Ambiguous) => {
                                                        !grounding::standalone_discussion(&m, path)
                                                            || s.pinned_sibling(
                                                                &self.workspace,
                                                                &q,
                                                                citations,
                                                            )
                                                    }
                                                    None => {
                                                        grounding::standalone_discussion(&m, path)
                                                            && s.unanswered(&q)
                                                    }
                                                })
                                    }))
                            && let Some(id) = m["id"].as_str()
                        {
                            let identity = (id.to_owned(), kind.to_owned());
                            match self.scoped_packet(s, &args, &identity) {
                                Ok(_) => provisional_identity = Some(identity),
                                Err(error) if error.is::<grounding::MissingScopes>() => {
                                    gate = error
                                        .downcast_ref::<grounding::MissingScopes>()
                                        .map(|e| e.feedback(path));
                                }
                                Err(error) => {
                                    gate = Some(
                                        json!({"status":"blocked_by_clarification","questions":blocked,"reason":error.to_string()}),
                                    )
                                }
                            }
                        }
                        if provisional_identity.is_none() && gate.is_none() {
                            gate = Some(
                                json!({"status":"blocked_by_clarification","questions":blocked}),
                            );
                        }
                    }
                    for q in s.questions.iter().filter(|q| q.is_pending()) {
                        let (meta, _) = parse_note(&self.workspace.read(&q.path)?)?;
                        if meta.get("clarification_schema").is_none() {
                            gate = Some(
                                json!({"error":"Resolve the legacy session question before writing drafts; no explicit independence scope was recorded","path":q.path}),
                            );
                        }
                    }
                }
                if call.name.starts_with("mcp_")
                    && (s.has_pending_decision(&self.workspace)?
                        || clarification::has_open(&self.workspace)?)
                {
                    for entry in clarification::Snapshot::load(&self.workspace).entries {
                        if (!entry.blocked.is_empty() || entry.problem.is_some())
                            && !s.blocked_questions.contains(&entry.document.path)
                        {
                            s.blocked_questions.push(entry.document.path);
                        }
                    }
                    gate = Some(
                        json!({"error":"MCP scope cannot be established while clarification questions remain open. Use local source analysis or answer the questions first."}),
                    );
                }
                if let Some(gate) = gate {
                    ensure!(
                        s.selection().is_none() || s.draft_preview.is_none(),
                        "Selected preview blocked by changed prerequisites: {gate}"
                    );
                    record_tool(&mut s.history, &call, &gate.to_string());
                    s.pending.remove(0);
                    s.draft_preview = None;
                    self.save(s)?;
                    continue;
                }
                let mut grounding_receipt = None;
                let mut reviewed_write = None;
                let mut baseline = None;
                if let Some(preview) = &s.draft_preview {
                    let current = match preview.ensure_current(self, &call, &args, s) {
                        Ok(packet) => packet,
                        Err(error) if s.selection().is_some() => {
                            return Err(error.context("Selected preview inputs changed"));
                        }
                        Err(error) => {
                            let message = format!(
                                "Draft preview is stale. Reread the current inputs and generate a new preview. {}",
                                crate::diagnostics::format_error(&error)
                            );
                            record_tool(
                                &mut s.history,
                                &call,
                                &json!({"status":"draft_preview_stale","error":message})
                                    .to_string(),
                            );
                            s.pending.remove(0);
                            for later in s.pending.drain(..) {
                                record_tool(
                                    &mut s.history,
                                    &later,
                                    "{\"status\":\"blocked_by_stale_draft_preview\"}",
                                );
                            }
                            s.draft_preview = None;
                            s.status = Status::Failed;
                            s.error = Some(message.clone());
                            let _ = events.send(Event::Notice(message));
                            return Ok(());
                        }
                    };
                    reviewed_write = Some(current);
                    if preview.confirmed_at.is_none() {
                        s.status = Status::WaitingDraftReview;
                        return Ok(());
                    }
                    ensure!(!cancel.is_cancelled(), "Cancelled before draft write");
                    grounding_receipt = Some(preview.packet_sha256.clone());
                } else if call.name == "write_draft" {
                    let _ = events.send(Event::Progress {
                        phase: Phase::CheckingDraftEvidence,
                        message: format!(
                            msg!(fmt progress.checking),
                            tools::string(&args, "path")?
                        ),
                    });
                    let prepare = |s: &Session| match &provisional_identity {
                        Some(identity) => self.scoped_packet(s, &args, identity),
                        None => grounding::Packet::prepare(&self.workspace, &args),
                    };
                    let packet = match prepare(s) {
                        Ok(packet) => packet,
                        Err(error)
                            if s.draft_reviews
                                .iter()
                                .any(|r| r.local_id() == call.local_id()) =>
                        {
                            return Err(error.context("Review inputs changed. Restore them or discard pending and re-plan."));
                        }
                        Err(error) => {
                            let feedback = error
                                .downcast_ref::<grounding::MissingScopes>()
                                .map(|e| e.feedback(args["path"].as_str().unwrap_or_default()))
                                .unwrap_or_else(|| json!({"error":error.to_string()}));
                            record_tool(&mut s.history, &call, &feedback.to_string());
                            s.pending.remove(0);
                            self.save(s)?;
                            continue;
                        }
                    };
                    if args["expected_hash"] == packet.candidate_sha256
                        && parse_note(&packet.candidate)?.0["type"]
                            .as_str()
                            .is_some_and(crate::draft_lifecycle::versioned)
                    {
                        let verified =
                            s.reviewed_save(&self.workspace, &packet.path)
                                .is_some_and(|r| {
                                    r.candidate_sha256 == packet.candidate_sha256
                                        && grilling::adoption::current_pins(&self.workspace, r)
                                });
                        let status = if verified {
                            "draft_unchanged"
                        } else {
                            "draft_revalidation_required"
                        };
                        let mut result = json!({"status":status,"path":packet.path,"sha256":packet.candidate_sha256,"instruction":include_str!("../../resources/prompts/task/unchanged.md")});
                        source_refs::report_readiness(
                            &self.workspace,
                            &packet,
                            &mut result,
                            revision_feedback,
                        )?;
                        record_tool(&mut s.history, &call, &result.to_string());
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    if let Some(feedback) = revision_feedback {
                        record_tool(&mut s.history, &call, &feedback.to_string());
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    // A repeated rejected packet is no progress. Keep the original
                    // review and question; do not ask another reviewer to approve
                    // exactly the bytes it already rejected.
                    let fingerprint = packet.fingerprint()?;
                    if let Some(prior) =
                        s.draft_reviews.iter().rev().find(|r| {
                            r.packet_sha256 == fingerprint && r.execution_revision.is_some()
                        })
                        && let Some(scope) = &prior.execution_revision
                        && self.design_bindings(s, &packet, &args)?.contains(scope)
                        && let Some(review) = &prior.review
                    {
                        let plan = QuestionIntent {
                            later_gate: false,
                            already_open: vec![tools::string(scope, "question")?.to_owned()],
                            questions: Vec::new(),
                            grounding: Some(QuestionGrounding {
                                packet_sha256: fingerprint,
                                findings: review.findings.clone(),
                            }),
                        };
                        self.start_questions(s, &call, plan, events)?;
                        return Ok(());
                    }
                    if s.selection().is_some() {
                        let scopes = self.design_bindings(s, &packet, &args)?;
                        if let Some(outcome) =
                            s.unchanged_pause(system, &packet, &fingerprint, &scopes)?
                        {
                            s.pause_decision(&call, record_tool, outcome, events);
                            return Ok(());
                        }
                    } else if let Some(prior) = s.draft_reviews.iter().rev().find(|r| {
                        r.state == "completed"
                            && r.local_id() != call.local_id()
                            && r.packet_sha256 == fingerprint
                            && r.review.as_ref().is_some_and(|review| {
                                matches!(review.decision, grounding::Decision::ReviseDraft)
                            })
                    }) {
                        let instruction =
                            include_str!("../../resources/prompts/task/repeat-revision.md");
                        let result = json!({"status":"revision_required","instruction":instruction,"findings":prior.review.as_ref().map(|r| &r.findings)});
                        record_tool(&mut s.history, &call, &result.to_string());
                        s.pending.remove(0);
                        for later in s.pending.drain(..) {
                            record_tool(
                                &mut s.history,
                                &later,
                                r#"{"status":"deferred_until_revision"}"#,
                            );
                        }
                        s.last_output = instruction.into();
                        s.status = if s.has_pending_decision(&self.workspace)?
                            || !s.blocked_questions.is_empty()
                        {
                            Status::WaitingClarification
                        } else {
                            Status::Ready
                        };
                        let _ = events.send(Event::Notice(instruction.into()));
                        self.save(s)?;
                        return Ok(());
                    }
                    baseline = Some(draft_write::baseline(&self.workspace, &packet)?);
                    let first = self
                        .review_draft(s, &call, &packet, events, cancel, steering)
                        .await;
                    let Some(review) = (match first {
                        Err(error) if error.is::<grounding::RejectedWording>() => {
                            ensure!(
                                !cancel.is_cancelled(),
                                "Cancelled before returning revision"
                            );
                            if steering.is_cancelled() {
                                return Ok(());
                            }
                            ensure!(
                                prepare(s)?.fingerprint()? == packet.fingerprint()?,
                                "Changed draft or evidence before returning revision"
                            );
                            let rejected =
                                error.downcast_ref::<grounding::RejectedWording>().unwrap();
                            if s.selection().is_some() {
                                match s.reject_candidate(
                                    system,
                                    &call,
                                    Readiness::revision(&rejected.0),
                                    record_tool,
                                    events,
                                )? {
                                    Flow::Pause => return Ok(()),
                                    Flow::Resample => {
                                        attempted_decision_write = false;
                                        reads.clear();
                                        self.save(s)?;
                                        continue;
                                    }
                                }
                            }
                            record_tool(&mut s.history,&call,&json!({"status":"revision_required","findings":rejected.0,"instruction":include_str!("../../resources/prompts/task/blank-rows.md")}).to_string());
                            s.pending.remove(0);
                            for later in s.pending.drain(..) {
                                record_tool(
                                    &mut s.history,
                                    &later,
                                    r#"{"status":"deferred_until_revision"}"#,
                                );
                            }
                            self.save(s)?;
                            continue;
                        }
                        Err(error) if grounding::repairable(&error) => {
                            ensure!(!cancel.is_cancelled(), "Cancelled before review repair");
                            if steering.is_cancelled() {
                                return Ok(());
                            }
                            ensure!(
                                prepare(s)?.fingerprint()? == packet.fingerprint()?,
                                "Draft or evidence changed before review repair"
                            );
                            self.review_draft(s, &call, &packet, events, cancel, steering)
                                .await?
                        }
                        other => other?,
                    }) else {
                        return Ok(());
                    };
                    ensure!(!cancel.is_cancelled(), "Cancelled before draft write");
                    if steering.is_cancelled() {
                        return Ok(());
                    }
                    if self.pause_for_limit(s, events)? {
                        return Ok(());
                    }
                    if let Err(error) = prepare(s).and_then(|current| {
                        ensure!(current.fingerprint()? == packet.fingerprint()?, "Draft, source or language changed during grounding review; reread before writing");
                        Ok(())
                    }) {
                        if s.selection().is_some() {
                            s.pause_decision(&call,record_tool,Readiness::Stale {
                                next: format!("Recheck evidence before selecting again. {error}"),
                            },events);
                            return Ok(());
                        }
                        record_tool(
                            &mut s.history,
                            &call,
                            &json!({"error":error.to_string()}).to_string(),
                        );
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    let observation_index = s
                        .draft_reviews
                        .iter()
                        .rposition(|r| {
                            r.local_id() == call.local_id()
                                && r.packet_sha256 == fingerprint
                                && r.state == "completed"
                        })
                        .context("Missing completed draft review")?;
                    let scopes = self.design_bindings(s, &packet, &args)?;
                    ensure!(
                        s.draft_reviews[observation_index].execution_scopes == scopes,
                        "Execution scope changed during review; discard pending draft and re-plan"
                    );
                    if s.selection().is_some()
                        && !matches!(review.decision, grounding::Decision::Supported)
                    {
                        match s.reject_candidate(
                            system,
                            &call,
                            Readiness::from_review(&review),
                            record_tool,
                            events,
                        )? {
                            Flow::Pause => return Ok(()),
                            Flow::Resample => {
                                attempted_decision_write = false;
                                reads.clear();
                                self.save(s)?;
                                continue;
                            }
                        }
                    }
                    let repair = design_revision::repair_scope(s, &packet, &review, &scopes)
                        .filter(|scope| {
                            !s.draft_reviews
                                .iter()
                                .any(|r| r.execution_revision.as_ref() == Some(scope))
                        });
                    if repair.is_some()
                        || matches!(review.decision, grounding::Decision::ReviseDraft)
                    {
                        let mut output = json!({"status":"revision_required","findings":review.findings,"instruction":include_str!("../../resources/prompts/task/revise.md")});
                        output["evidence_diff"] = s.evidence_diff(observation_index);
                        if let Some(scope) = repair {
                            output["instruction"] = json!(include_str!(
                                "../../resources/prompts/task/execution-revision.md"
                            ));
                            output["existing_execution_scope"] = scope.clone();
                            s.draft_reviews[observation_index].execution_revision =
                                Some(scope.clone());
                        }
                        record_tool(&mut s.history, &call, &output.to_string());
                        s.pending.remove(0);
                        for later in s.pending.drain(..) {
                            record_tool(
                                &mut s.history,
                                &later,
                                r#"{"status":"deferred_until_revision"}"#,
                            );
                        }
                        self.save(s)?;
                        continue;
                    }
                    if matches!(review.decision, grounding::Decision::NeedsClarification) {
                        if provisional_identity.is_some() {
                            record_tool(&mut s.history,&call,&json!({"status":"revision_required","findings":review.findings,"instruction":include_str!("../../resources/prompts/task/provisional-revision.md")}).to_string());
                            s.pending.remove(0);
                            self.save(s)?;
                            continue;
                        }
                        let mut plan =
                            match self.plan_questions(s, &review.question_round(&packet.path)) {
                                Ok(plan) => plan,
                                Err(error) if error.is::<clarification::InvalidQuestionScope>() => {
                                    reject_question_round(s, &call, &error)?;
                                    continue;
                                }
                                Err(error) => return Err(error),
                            };
                        grilling::ReviewedSources::bind(&packet, &mut plan.questions)?;
                        // Reuse verified existing decisions individually. Unmatched
                        // siblings retain normal publication and blocking semantics.
                        plan.questions.retain(|question| {
                            if let Some(path) =
                                design_revision::bound_decision(s, &question.question, &scopes)
                                    .and_then(|scope| scope["question"].as_str())
                            {
                                if !plan.already_open.iter().any(|p| p == path) {
                                    plan.already_open.push(path.to_owned());
                                }
                                false
                            } else {
                                true
                            }
                        });
                        if plan.questions.is_empty() && plan.already_open.is_empty() {
                            record_tool(&mut s.history,&call,&json!({"status":"revision_required","instruction":include_str!("../../resources/prompts/task/open-decision.md")}).to_string());
                            s.pending.remove(0);
                            self.save(s)?;
                            continue;
                        }
                        plan.grounding = Some(QuestionGrounding {
                            packet_sha256: packet.fingerprint()?,
                            findings: review.findings,
                        });
                        self.start_questions(s, &call, plan, events)?;
                        return Ok(());
                    }
                    if let Some(selection) = s.selection() {
                        selection.check_write(&self.workspace, s, &args)?;
                    }
                    if let Err(error) =
                        grounding::check_plan_holds(&self.workspace, &packet, &review, |path| {
                            s.held_remainder(path)
                        })
                    {
                        record_tool(
                            &mut s.history,
                            &call,
                            &json!({"status":"revision_required","instruction":error.to_string()})
                                .to_string(),
                        );
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    if s.requires_draft_preview(&self.workspace, &args, &packet)? {
                        match DraftPreview::new(
                            &self.workspace,
                            &call,
                            &args,
                            &packet,
                            provisional_identity.is_some(),
                        ) {
                            Ok(preview) => {
                                self.check_review_guidance(s, &call)?;
                                self.verify_reviewed_draft(s, &call, &packet)?;
                                s.await_confirmation(preview);
                                return Ok(());
                            }
                            Err(error) => {
                                record_tool(
                                    &mut s.history,
                                    &call,
                                    &json!({"error":crate::diagnostics::format_error(&error)})
                                        .to_string(),
                                );
                                s.pending.remove(0);
                                self.save(s)?;
                                continue;
                            }
                        }
                    }
                    grounding_receipt = Some(packet.fingerprint()?);
                    reviewed_write = Some(packet);
                }
                let needs_approval = if tools::requires_approval(&call.name, &args)
                    && approved.as_deref() != Some(call.local_id())
                {
                    let grant = self.approval_grant(&call)?;
                    if !s.tool_approvals.contains(&grant)
                        && !self.global_approvals.allows(&grant)?
                    {
                        Some(grant)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if steering.is_cancelled() {
                    return Ok(());
                }
                ensure!(!cancel.is_cancelled(), "Cancelled before tool dispatch");
                if let Some(grant) = needs_approval {
                    s.pending_approval = Some(grant);
                    s.status = Status::WaitingApproval;
                    let _ = events.send(Event::Tool {
                        call: call.clone(),
                        state: ToolState::ApprovalRequired,
                        result: None,
                    });
                    self.save(s)?;
                    let _ = events.send(Event::Notice(format!(
                        "Approval required: {}\n{}",
                        call.name,
                        serde_json::to_string_pretty(&args)?
                    )));
                    return Ok(());
                }
                approved = None;
                if call.name == "ask_clarification" {
                    match self.plan_questions(s, &args) {
                        Ok(plan) if plan.questions.is_empty() && plan.already_open.is_empty() => {
                            let receipt = json!({"status":"no_material_question","instruction":include_str!("../../resources/prompts/task/no-material-question.md")});
                            record_tool(&mut s.history, &call, &receipt.to_string());
                            s.pending.remove(0);
                            self.save(s)?;
                            continue;
                        }
                        Ok(mut plan) => {
                            plan.later_gate =
                                self.later_gate_round(s, &args, &plan).unwrap_or(false);
                            self.start_questions(s, &call, plan, events)?;
                            if s.status == Status::Running {
                                continue;
                            }
                            return Ok(());
                        }
                        Err(error) if error.is::<clarification::InvalidQuestionScope>() => {
                            reject_question_round(s, &call, &error)?;
                        }
                        Err(error) => return Err(error),
                    }
                    continue;
                }
                if call.name == "delegate_research" {
                    if self.pause_for_limit(s, events)? {
                        return Ok(());
                    }
                    self.store
                        .begin_call(&s.id, call.local_id(), &call.name, &call.arguments)?;
                    let _ = events.send(Event::Tool {
                        call: call.clone(),
                        state: ToolState::Running,
                        result: None,
                    });
                    let value = match self.research(s, &args, events, cancel, steering).await {
                        Ok(value) => value,
                        Err(error) => json!({"error":crate::diagnostics::format_error(&error)}),
                    };
                    let output = serde_json::to_string(&value)?;
                    self.store
                        .finish_call(&s.id, call.local_id(), "completed", &output)?;
                    record_tool(&mut s.history, &call, &output);
                    s.pending.remove(0);
                    self.save(s)?;
                    ensure!(!cancel.is_cancelled(), "Cancelled during research");
                    if steering.is_cancelled() || self.pause_for_limit(s, events)? {
                        return Ok(());
                    }
                    continue;
                }
                let validation_inputs = s
                    .goal
                    .as_ref()
                    .and_then(|goal| goal.validation_inputs(&self.workspace, &call, &args));
                let mut dispatched = false;
                let operation = async {
                    let mut begin = || -> Result<()> {
                        self.store.begin_call(
                            &s.id,
                            call.local_id(),
                            &call.name,
                            &call.arguments,
                        )?;
                        dispatched = true;
                        let _ = events.send(Event::Tool {
                            call: call.clone(),
                            state: ToolState::Running,
                            result: None,
                        });
                        Ok(())
                    };
                    if call.name == "write_draft"
                        && let Some(selection) = s.selection()
                    {
                        let result = selection.apply(self, s, &call, &args, &mut begin);
                        return match result {
                            Err(error) if !dispatched => {
                                Err(error.context("Selected draft stopped before publication"))
                            }
                            outcome => Ok(outcome),
                        };
                    }
                    begin()?;
                    let result = if matches!(call.name.as_str(), "create_task" | "update_task") {
                        s.task_control(&self.workspace, &call.name, &args)
                    } else if let Some(packet) = &reviewed_write {
                        draft_write::Reviewed {
                            packet,
                            identity: provisional_identity.as_ref(),
                            baseline: baseline.as_deref(),
                        }
                        .commit(self, s, &call, &args)
                    } else if call.name == "read_document"
                        && args.get("section").is_some()
                        && args["path"]
                            .as_str()
                            .is_some_and(|p| p.starts_with("01_Sources/Assets/CLARIFICATION-"))
                    {
                        s.read_decision(&self.workspace, &args)
                    } else if call.name == "resolve_clarification" {
                        self.resolve(s, &args)
                    } else if call.name.starts_with("mcp_") {
                        self.mcp.call(&call.name, args.clone()).await
                    } else {
                        tools::execute(&self.workspace, &call.name, &args).await
                    };
                    Ok::<_, anyhow::Error>(result)
                };
                let result = tokio::select! {
                    biased;
                    _=cancel.cancelled()=>{
                        if dispatched {
                            s.status=Status::NeedsReconciliation;
                            bail!("Cancelled during a tool call. Inspect its outcome before continuing");
                        }
                        bail!("Cancelled before tool dispatch");
                    },
                    _=steering.cancelled()=>{
                        if !dispatched { return Ok(()); }
                        s.status=Status::NeedsReconciliation;
                        bail!("Correction arrived after tool dispatch. Reconcile its outcome before continuing");
                    },
                    r=operation=>r?,
                };
                // External/PM errors can occur after side effects. Do not automatically replay.
                if let Err(error) = &result
                    && (call.name.starts_with("mcp_") || call.name == "pm")
                {
                    s.status = Status::NeedsReconciliation;
                    self.save(s)?;
                    bail!("Tool {} has an uncertain outcome: {}", call.name, error);
                }
                let mut value = match result {
                    Ok(v) => v,
                    Err(e) => json!({"error":crate::diagnostics::format_error(&e)}),
                };
                if call.name == "read_document" && value["trust"] == "source_data" {
                    s.offer_pin(&self.workspace, &mut value);
                    if let Some(hint) = s.draft_evidence(&self.workspace, &value) {
                        value["draft_evidence"] = hint;
                    }
                } else if call.name == "pm"
                    && args["command"] == "evidence"
                    && value["successful"] == true
                    && let Some([report]) = value["reports"].as_array().map(Vec::as_slice)
                    && let Some(hint) = s.draft_evidence(&self.workspace, report)
                {
                    value["draft_evidence"] = hint;
                }
                if value["status"] == "draft_saved" {
                    if let Some(check) = s
                        .draft_reviews
                        .iter()
                        .rev()
                        .find(|r| {
                            Some(&r.packet_sha256) == grounding_receipt.as_ref()
                                && value["sha256"] == r.candidate_sha256
                        })
                        .and_then(|r| sizing_check(&r.packet))
                    {
                        value["sizing_check"] = check;
                    }
                    if let Some(packet) = &reviewed_write {
                        source_refs::report_readiness(&self.workspace, packet, &mut value, None)?;
                    }
                    value["native_revision"] = json!(true);
                    value["arguments_sha256"] = json!(hash(&serde_json::to_vec(&args)?));
                    value["grounding_review"] = json!({"decision":"supported","packet_sha256":grounding_receipt,"kind":"automated_model_review","human_semantic_review":"not_run"});
                    if let Some(preview) = &s.draft_preview {
                        value["applied_preview"] = json!({"id":preview.id,"path":preview.path,"confirmed_at":preview.confirmed_at});
                    }
                }
                let output = serde_json::to_string(&value)?;
                ensure!(
                    output.len() < 4 * 1024 * 1024,
                    "Tool result is too large; inspect the completed action before retrying"
                );
                self.commit_task_result(s, &call, &args, &value, validation_inputs, &output)?;
                record_tool(&mut s.history, &call, &output);
                s.pending.remove(0);
                s.draft_preview = None;
                self.save(s)?;
                phase_changed |= call.name == "resolve_clarification"
                    && matches!(
                        value["status"].as_str(),
                        Some("staged_for_phase_review" | "still_open")
                    );
                if call.name == "write_draft" && s.selection().is_some() {
                    ensure!(
                        value["status"] == "draft_saved",
                        "Decision draft could not be saved: {value}"
                    );
                    self.refresh_questions(s)?;
                    s.status = if s.has_pending_decision(&self.workspace)?
                        || !s.blocked_questions.is_empty()
                    {
                        Status::WaitingClarification
                    } else {
                        Status::Completed
                    };
                    s.last_output.clear();
                    if self.interactive_chat
                        && !steering.is_cancelled()
                        && !cancel.is_cancelled()
                        && s.continue_idle(&self.workspace, events)?
                    {
                        self.save(s)?;
                        continue 'author;
                    }
                    return Ok(());
                }
            }
            if steering.is_cancelled() {
                return Ok(());
            }
            if phase_changed && s.offer_phase(&self.workspace, &self.store)? {
                s.status = Status::WaitingClarification;
                s.last_output = if s.clarification_zh(&self.workspace) {
                    format!(
                        "答覆已暫存，尚未發布。請用 /finish-grilling 或 chat --session {} --finish-grilling 預覽並核對摘要，或用 /continue-independent（CLI --independent）繼續獨立工作。",
                        s.id
                    )
                } else {
                    format!(
                        "Answers staged, unpublished. Preview with /finish-grilling or chat --session {} --finish-grilling and confirm the exact digest, or use /continue-independent (CLI --independent).",
                        s.id
                    )
                };
                let _ = events.send(Event::Text(s.last_output.clone()));
                return Ok(());
            }
            if plan_batch
                && s.repeated_plan(&self.workspace, &mut plan_attempts, &plan_reads, events)?
            {
                return Ok(());
            }
            if attempted_decision_write {
                s.advance(Step::InvalidCandidate, events);
                return Ok(());
            }
            // A selected operation only has reads before its terminal write.
            // Compare completed reads, including errors, independently of wire IDs.
            if !reads.is_empty() {
                let mut progress = false;
                for (request, result) in reads.into_iter().zip(&s.history[batch_start..]) {
                    let output = result.get("output").unwrap_or(&result["content"]);
                    let key = hash(&serde_json::to_vec(&(request, output))?);
                    progress |= discovery.insert(key);
                }
                if !progress {
                    s.advance(Step::RepeatedDiscovery, events);
                    return Ok(());
                }
            }
            let snapshot = context.snapshot(self, s, events)?;
            if steering.is_cancelled() {
                return Ok(());
            }
            let Some(completion) = self
                .send_author(s, snapshot, events, cancel, steering)
                .await?
            else {
                return Ok(());
            };
            match self.accept_author(s, completion, events)? {
                execution::AuthorStep::Tools | execution::AuthorStep::RetryRevision => {
                    self.save(s)?
                }
                execution::AuthorStep::EndTurn => {
                    if !self.interactive_chat
                        || steering.is_cancelled()
                        || cancel.is_cancelled()
                        || !s.continue_idle(&self.workspace, events)?
                    {
                        return Ok(());
                    }
                    self.save(s)?;
                }
            }
        }
    }
}
