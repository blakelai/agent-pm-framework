//! Current operator work. A projection over native receipts, never a grant or a journal.
use super::*;
use crate::goals;
pub(super) mod delegation;
mod workflow;

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Active,
    WaitingForAnswer,
    WaitingForConfirmation,
    Blocked,
    Suspended,
    Recoverable,
    ModelAssessed,
    Done,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactState {
    Pending,
    Saved,
    Stale,
    Reflected,
}

#[derive(Serialize)]
pub struct Artifact {
    pub path: String,
    pub state: ArtifactState,
    pub sha256: Option<String>,
    pub execution_id: Option<String>,
}

#[derive(Serialize)]
pub struct Task {
    pub kind: Kind,
    pub id: String,
    pub objective: String,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readiness: Option<Readiness>,
    pub artifacts: Vec<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow: Option<workflow::Progress>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Goal,
    DecisionDraft,
    Chat,
}

impl Task {
    pub fn summary(&self) -> String {
        format!("Task {} · {:?}", self.id, self.state)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnResult {
    Reply,
    Empty,
    Refused,
    Error,
    Interrupted,
    Paused,
    ToolCompleted,
}

impl Session {
    pub(super) fn task_skills(&self) -> Result<Vec<String>> {
        if let Some(selection) = self.selection() {
            let method = match selection.kind.as_str() {
                "brd" => "pm-brd",
                "prd" | "requirement" => "pm-prd",
                "pbi" | "testcase" => "pm-backlog",
                "delivery_plan" | "plan" => "pm-estimate",
                _ => bail!("Unsupported selected draft"),
            };
            let mut active = if self.chat_objective.is_some() {
                self.selected_skills.clone()
            } else {
                vec![]
            };
            if !active.iter().any(|s| s == method) {
                active.push(method.into());
            }
            return Ok(active);
        }
        if !self.selected_skills.is_empty() {
            return Ok(self.selected_skills.clone());
        }
        let (_, skill, _) = STAGES
            .iter()
            .find(|(stage, _, _)| *stage == self.stage)
            .context("Unknown stage")?;
        Ok(vec![skill.to_string()])
    }

    pub fn turn_result(&self) -> Option<TurnResult> {
        use TurnResult::*;
        let op = self.operation.as_ref()?;
        if self.status == Status::Completed && op.pause.is_some() {
            return Some(Paused);
        }
        Some(match self.status {
            Status::Failed => match op.stop {
                Some(continuation::Stop::Empty) => Empty,
                Some(continuation::Stop::Refused) => Refused,
                None => Error,
            },
            Status::Completed
                if self.selection().is_some() && self.last_output.trim().is_empty() =>
            {
                ToolCompleted
            }
            Status::Completed if self.last_output.trim().is_empty() => Empty,
            Status::Completed => Reply,
            Status::Cancelled | Status::Running | Status::NeedsReconciliation => Interrupted,
            Status::Ready => return None,
            _ => Paused,
        })
    }

    fn pending_state(&self, w: &Workspace) -> State {
        match self.status {
            Status::WaitingClarification if self.awaiting_answer(w) => State::WaitingForAnswer,
            Status::WaitingClarification => State::Blocked,
            Status::WaitingDraftReview | Status::WaitingApproval => State::WaitingForConfirmation,
            Status::Cancelled | Status::LimitReached => State::Suspended,
            Status::Failed | Status::NeedsReconciliation | Status::Running => State::Recoverable,
            Status::Ready | Status::Completed => State::Active,
        }
    }

    pub fn task_status(&self, w: &Workspace) -> Result<Option<Task>> {
        if self.is_chat() {
            return Ok(None);
        }
        let continuation = if self.selection().is_some() {
            self.continuation(w)?
        } else {
            None
        };
        self.project_task(w, continuation.as_ref())
    }

    fn project_task(
        &self,
        w: &Workspace,
        continuation: Option<&Continuation>,
    ) -> Result<Option<Task>> {
        let mut task = self.current_task(w, continuation);
        if let Some(chat) = &mut task
            && matches!(chat.kind, Kind::Chat)
            && let Some(start) = self.chat_objective
        {
            let history = self.draft_history(w, start, &[])?;
            for (path, saves) in &history {
                let save = saves.last().context("Missing draft history")?;
                let sha256 = tools::string(&save.result, "sha256")?;
                let current = crate::records::read(w, path).is_ok_and(|d| d.hash == sha256);
                chat.artifacts.push(Artifact {
                    path: path.clone(),
                    execution_id: Some(save.execution_id.clone()),
                    sha256: Some(sha256.to_owned()),
                    state: if current {
                        ArtifactState::Saved
                    } else {
                        ArtifactState::Stale
                    },
                });
            }
            self.project_workflow(w, chat, &history)?;
        }
        Ok(task)
    }

    fn current_task(&self, w: &Workspace, continuation: Option<&Continuation>) -> Option<Task> {
        if let Some(selection) = self.selection() {
            let artifact = continuation?.decision_evidence()?;
            let state = match artifact.state {
                ArtifactState::Reflected => State::Done,
                ArtifactState::Stale => State::Blocked,
                ArtifactState::Saved => State::Suspended,
                ArtifactState::Pending if selection.verify(w, self).is_err() => State::Blocked,
                ArtifactState::Pending
                    if matches!(
                        self.status,
                        Status::Completed | Status::WaitingClarification
                    ) && self.operation.as_ref()?.pause.is_some() =>
                {
                    State::Blocked
                }
                ArtifactState::Pending if self.status == Status::Completed => State::Suspended,
                ArtifactState::Pending => self.pending_state(w),
            };
            return Some(Task {
                readiness: matches!(artifact.state, ArtifactState::Pending)
                    .then(|| selection.readiness(w, self)),
                parent_id: self.chat_objective.map(|i| format!("{}:chat:{i}", self.id)),
                workflow: None,
                kind: Kind::DecisionDraft,
                id: format!("{}:decision:{}", self.id, self.operation.as_ref()?.start),
                objective: format!("Apply {} to {}", selection.question_id, selection.target),
                state,
                artifacts: vec![artifact],
            });
        }
        if let Some(index) = self.chat_objective
            && !self.goal.as_ref().is_some_and(Goal::is_active)
            && self.rewind_contexts.get(&index)?.clarification_answer == Some(false)
        {
            return Some(Task {
                readiness: None,
                parent_id: None,
                workflow: None,
                kind: Kind::Chat,
                id: format!("{}:chat:{index}", self.id),
                objective: user_text(self.history.get(index)?)?.into(),
                state: self.pending_state(w),
                artifacts: vec![],
            });
        }
        let goal = self.goal.as_ref()?;
        let report = goal.report(w);
        let state = match report.status {
            goals::State::Completed => State::Done,
            goals::State::Stale => State::Blocked,
            goals::State::Active => self.pending_state(w),
        };
        Some(Task {
            readiness: None,
            parent_id: None,
            workflow: None,
            kind: Kind::Goal,
            id: report.id.into(),
            objective: report.criteria.objective.clone(),
            state,
            artifacts: report
                .drafts
                .into_iter()
                .map(|draft| Artifact {
                    path: draft.path.into(),
                    state: match (draft.receipt, draft.current) {
                        (None, _) => ArtifactState::Pending,
                        (_, true) => ArtifactState::Saved,
                        (_, false) => ArtifactState::Stale,
                    },
                    sha256: draft.receipt.map(|r| r.sha256.clone()),
                    execution_id: draft.receipt.and_then(|r| r.execution_id.clone()),
                })
                .collect(),
        })
    }
}

pub struct Progress {
    pub task: Option<Task>,
    pub continuation: Option<Continuation>,
    pub receipts: Vec<ClarificationReceipt>,
}

impl Session {
    pub fn progress(&self, w: &Workspace) -> Result<Progress> {
        let receipts = if self.is_chat() {
            self.chat_display_receipts(w)
        } else {
            self.clarification_receipts(w)?
        };
        let continuation = self.continuation_with_receipts(w, &receipts)?;
        let task = if self.is_chat() {
            None
        } else {
            self.project_task(w, continuation.as_ref())?
        };
        Ok(Progress {
            task,
            continuation,
            receipts,
        })
    }

    /// Prepare an explicit continuation of the current conversation. Pending
    /// decisions and uncertain tool outcomes require their own runtime actions.
    pub fn request_continue(&mut self) {
        if self.is_chat() {
            if matches!(
                self.status,
                Status::Completed | Status::Cancelled | Status::Failed | Status::LimitReached
            ) {
                self.status = Status::Ready;
            }
            return;
        }
        self.workflow_continue = self.pending.is_empty()
            && self.draft_preview.is_none()
            && self.status != Status::Running;
        // During a limit pause the queue is intact and may contain an
        // unreviewed proposal, repair or saved review. A crash with pending
        // tools still requires recovery before any selected operation.
        let guidance_pause = self.status == Status::Failed
            && self.draft_preview.is_none()
            && matches!(self.pending.as_slice(), [call]
                if call.name == "write_draft"
                    && self.operation.as_ref().and_then(|op| op.guidance_pause.as_deref())
                        == Some(call.local_id()));
        // Continue may re-enter the selected operation for a
        // read-only review pause. The tool ledger still takes precedence over
        // review recovery, including any uncertain write.
        let review_pause = self.status == Status::Failed
            && self.selection().is_some()
            && self.draft_preview.is_none()
            && matches!(self.pending.as_slice(), [call] if call.name=="write_draft"
                && self.resumable_selected_review(call));
        let budget_pause = self.status == Status::LimitReached && self.draft_preview.is_none();
        if matches!(
            self.status,
            Status::Completed
                | Status::Failed
                | Status::LimitReached
                | Status::Running
                | Status::Ready
        ) && self.selection().is_some()
            && (self.pending.is_empty() || budget_pause || guidance_pause || review_pause)
            && self.operation.as_ref().is_some_and(|op| op.pause.is_some())
        {
            self.decision_dispatch = true;
        }
        match self.status {
            Status::Completed | Status::Failed | Status::Cancelled | Status::LimitReached => {
                self.status = Status::Ready;
            }
            Status::Ready
            | Status::Running
            | Status::WaitingClarification
            | Status::WaitingApproval
            | Status::WaitingDraftReview
            | Status::NeedsReconciliation => {}
        }
    }

    pub(crate) fn install_goal(&mut self, goal: Goal) {
        self.delegation = None;
        self.detach_task();
        self.selected_skills.clear();
        let id = goal.id();
        self.history.push(json!({"role":"user","content":format!(include_str!("../../resources/prompts/task/set-goal.md"), id = id )}));
        self.goal = Some(goal);
    }

    pub(crate) fn clear_goal(&mut self) -> Result<()> {
        ensure!(self.goal.take().is_some(), "This session has no goal");
        self.preview_drafts = false;
        self.selected_skills.clear();
        self.history.push(json!({"role":"user","content":include_str!("../../resources/prompts/task/clear-goal.md")}));
        Ok(())
    }

    fn detach_task(&mut self) {
        self.preview_drafts = false;
        self.chat_objective = None;
        if self.selection().is_some() {
            self.archive_selection();
            // End this range so selection_at can find it in the archive even
            // before a new operation starts (e.g. Goal set followed by clear).
            self.decision_dispatch = false;
            self.operation = None;
        }
    }

    pub(super) fn begin_chat_task(&mut self, input: &str, w: &Workspace) -> Result<()> {
        if self.delegation.is_some() {
            if self.selection().is_none()
                && matches!(
                    self.task_status(w)?,
                    Some(Task {
                        state: State::Done,
                        ..
                    })
                )
            {
                self.delegation = None;
            } else {
                // Preserve the parent, but an unsaved selected proposal
                // cannot authorize a later write or become a failed child.
                if self.selection().is_some()
                    && self.pending.is_empty()
                    && self.draft_preview.is_none()
                    && let Some(op) = &self.operation
                    && self.draft_saves(w, op.start, &[])?.is_empty()
                {
                    self.operation = None;
                    self.decision_dispatch = false;
                }
                self.delegation.as_mut().unwrap().aside = true;
                self.preview_drafts |= crate::draft_lifecycle::preview_requested(input);
                return Ok(());
            }
        }
        // A follow-up cannot replace an active Goal. Only clearing it or
        // starting an independent task ends its operator preview policy.
        if !self.goal.as_ref().is_some_and(Goal::is_active) {
            self.detach_task();
            self.chat_objective = Some(self.history.len());
        }
        self.preview_drafts |= crate::draft_lifecycle::preview_requested(input);
        Ok(())
    }

    pub(super) fn start_task_turn(&mut self, w: &Workspace) -> Result<()> {
        let continuing = std::mem::take(&mut self.workflow_continue);
        if continuing {
            self.resume_delegation();
        }
        if std::mem::take(&mut self.decision_dispatch) {
            if let Some(op) = &mut self.operation {
                op.stop = None;
            }
        } else {
            ensure!(
                self.selection().is_none() || self.pending.is_empty(),
                "Interrupted decision draft. Discard pending work with /discard-pending (CLI --discard-pending) before selecting again"
            );
            if self.selection().is_some() && self.chat_objective.is_some() {
                ensure!(
                    matches!(
                        self.task_status(w)?,
                        Some(Task {
                            state: State::Done,
                            ..
                        })
                    ),
                    "Workflow paused. Review the current Question and draft and select a draft again. Only a current reflected decision can resume this workflow."
                );
            }
            if self.selection().is_some() && self.status == Status::Running {
                self.status = Status::Ready;
            }
            self.begin_operation();
            if continuing && self.pending.is_empty() && self.draft_preview.is_none() {
                self.schedule_workflow_revision(w)?;
            }
        }

        Ok(())
    }

    // Portable replay may regroup tools and drop reasoning. It preserves
    // user order. A checkpoint contributes one synthetic user message and
    // cannot substitute for an archived input, even if it quotes part of it.
    fn outbound_objective(
        &self,
        objective: &str,
        wire: &[Value],
        archived: usize,
    ) -> Option<usize> {
        let index = self.chat_objective?;
        let preceding = self.history.get(archived..index)?;
        let ordinal =
            usize::from(archived > 0) + preceding.iter().filter(|m| m["role"] == "user").count();
        let input = wire.iter().filter(|m| m["role"] == "user").nth(ordinal)?;
        let content = &input["content"];
        let exact = match content.as_str() {
            Some(text) => text == objective,
            None => {
                // Hydration can append image source descriptors to the text.
                let part = content.as_array()?.first()?;
                matches!(part["type"].as_str(), Some("text" | "input_text"))
                    && part["text"].as_str()?.starts_with(objective)
            }
        };
        exact.then_some(ordinal + 1)
    }

    pub(super) fn task_instructions(
        &self,
        w: &Workspace,
        receipts: &[ClarificationReceipt],
        available: usize,
        wire_history: &mut Vec<Value>,
        archived_items: usize,
    ) -> Result<String> {
        let mut prompt = String::new();
        let mut task = if let Some(selection) = self.selection() {
            prompt.push_str(&selection.instructions(w, self)?);
            let continuation = self.continuation_with_receipts(w, receipts)?;
            self.project_task(w, continuation.as_ref())?
        } else if self.chat_objective.is_some() || self.goal.as_ref().is_some_and(Goal::is_active) {
            self.project_task(w, None)?
        } else {
            None
        };
        if let Some(task) = &mut task {
            if self.delegation.as_ref().is_some_and(|d| d.aside) {
                prompt.push_str(include_str!("../../resources/prompts/task/aside.md"));
            } else if task.workflow.is_some() {
                ensure!(
                    !matches!(task.state, State::Blocked),
                    "The workflow decision is no longer current. Review the Question and draft before continuing."
                );
                prompt.push_str(include_str!(
                    "../../resources/prompts/task/resume-workflow.md"
                ));
            }
            // This is a live request, unlike inspection of a persisted Running session.
            if !matches!(task.state, State::Suspended) {
                task.state = State::Active;
            }
            if let Some(readiness) = &task.readiness {
                match readiness {
                    Readiness::NeedsPreparation { .. } => prompt.push_str(include_str!(
                        "../../resources/prompts/task/needs-preparation.md"
                    )),
                    Readiness::Unknown { .. } => prompt
                        .push_str(include_str!("../../resources/prompts/task/dependencies.md")),
                    other => bail!("Cannot dispatch the draft author: {}", other.next()),
                }
            }
            prompt.push_str(include_str!("../../resources/prompts/task/current.md"));
            let mut data = serde_json::to_string(task)?;
            if matches!(task.kind, Kind::Chat) && prompt.len() + data.len() + 1 >= available {
                let ordinal=self.outbound_objective(&task.objective,wire_history,archived_items)
                    .context("Cannot send the full task objective after context compaction. Start a new session with a shorter objective. The original input remains saved.")?;
                prompt.push_str(&format!(
                    include_str!("../../resources/prompts/task/objective.md"),
                    ordinal = ordinal
                ));
                task.objective.clear();
                data = serde_json::to_string(task)?;
            }
            prompt.push_str(&data);
            if let Some(progress) = &task.workflow {
                progress.project_history(
                    self,
                    w,
                    wire_history,
                    archived_items,
                    &mut prompt,
                    available,
                )?;
            }
            prompt.push('\n');
        }
        if self.selection().is_none()
            && let Some(goal) = self.goal.as_ref().filter(|goal| goal.is_active())
        {
            prompt.push_str(include_str!("../../resources/prompts/task/goal.md"));
            prompt.push_str(&serde_json::to_string(&goal.report(w))?);
            prompt.push('\n');
        }

        Ok(prompt)
    }
}

impl Runtime {
    pub(super) fn begin_decision(
        &self,
        s: &mut Session,
        selection: decision_draft::Selection,
        standalone: bool,
    ) -> Result<()> {
        let parent = match s.chat_objective {
            Some(start) if !standalone && selection.belongs_to(s, &self.workspace, start)? => {
                Some(start)
            }
            _ => None,
        };
        // Retain only a linked parent's preview requirement. The selected
        // draft still requires its own confirmation, independent of this flag.
        let parent_preview = parent.is_some() && s.preview_drafts;
        ensure!(
            s.delegation.is_none() || parent.is_some(),
            "Use a separate session for an unrelated draft while a task is active"
        );
        s.detach_task();
        s.chat_objective = parent;
        s.preview_drafts = parent_preview;
        // Audit the choice without replaying a command as ordinary conversational intent.
        s.history.push(json!({"role":"user","content":include_str!("../../resources/prompts/task/selected.md")}));
        s.status = Status::Ready;
        s.last_output.clear();
        s.begin_operation();
        let op = s.operation.as_mut().unwrap();
        // Even the first attempt can fail while assembling its instructions.
        op.pause = Some(selection.discovery(&self.workspace));
        op.selection = Some(selection);

        s.decision_dispatch = true;
        self.save(s)
    }

    pub(super) fn finish_task_turn(
        &self,
        s: &mut Session,
        events: &UnboundedSender<Event>,
    ) -> bool {
        let mut goal_completed = false;
        if s.status == Status::Completed
            && let Some(goal) = &s.goal
            && goal.evidence_complete(&self.workspace)
        {
            let checks = goal
                .blocked_questions(&self.workspace)
                .and_then(|questions| Ok((questions, s.clarification_receipts(&self.workspace)?)));
            match checks {
                Ok((questions, _)) if !questions.is_empty() => {
                    s.blocked_questions = questions.into_iter().collect();
                    s.status = Status::WaitingClarification;
                    let _ = events.send(Event::Notice("Open questions still affect this task goal. Review Questions before continuing.".into()));
                }
                Ok((_, receipts)) => {
                    // A later save can drop the applied unit without reopening
                    // the Question. Keep the Goal active for ordinary Continue.
                    if let Some(path) = goal.active_criteria().and_then(|c| {
                        c.drafts
                            .iter()
                            .find(|path| receipts.iter().any(|r| r.pending_for(path)))
                    }) {
                        let _=events.send(Event::Notice(format!("Decision adoption pending for {path}. Check the published answer and its sources before continuing the affected draft.")));
                    } else if let Some(goal) = &mut s.goal {
                        goal.record_completion();
                        goal_completed = true;
                    }
                }
                Err(error) => {
                    s.status = Status::Failed;
                    let message = crate::diagnostics::format_error(
                        &error.context("Could not check clarification for the task goal"),
                    );
                    s.error = Some(message.clone());
                    let _ = events.send(Event::Notice(message));
                }
            }
        }

        goal_completed
    }

    // Goal observations and their execution receipt commit atomically. Recovery
    // consumes that receipt without replaying the tool or crediting a later task.
    pub(super) fn commit_task_result(
        &self,
        s: &mut Session,
        call: &Call,
        args: &Value,
        value: &Value,
        validation_inputs: Option<Vec<goals::Receipt>>,
        output: &str,
    ) -> Result<()> {
        if matches!(call.name.as_str(), "create_task" | "update_task") {
            if let Err(error) =
                self.store
                    .finish_call_with_session(&s.id, call.local_id(), "completed", output, s)
            {
                s.status = Status::NeedsReconciliation;
                return Err(error).context("Could not persist task progress with its receipt");
            }
        } else if let Some(mut goal) = s.goal.clone()
            && goal.observe(&self.workspace, call, args, value, validation_inputs)
        {
            let prior = s.goal.replace(goal);
            if let Err(error) =
                self.store
                    .finish_call_with_session(&s.id, call.local_id(), "completed", output, s)
            {
                s.goal = prior;
                s.status = Status::NeedsReconciliation;
                return Err(error)
                    .context("Could not save the tool and task goal evidence together");
            }
        } else {
            self.store
                .finish_call(&s.id, call.local_id(), "completed", output)?;
        }

        Ok(())
    }
}
