//! Project ordered deliverables from the accepted input and current local saves.
//! The input index and the existing operation archive survive history compaction.
use super::*;
use continuation::ArchivedSelection;
use draft_history::DraftSave;
use std::collections::BTreeMap;
mod window;

#[derive(Serialize)]
pub struct Progress {
    skills: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    steps: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) proposal: Option<delegation::Proposal>,
    requested: Vec<&'static str>,
    verified: Vec<String>,
    #[serde(flatten)]
    coverage: crate::traceability::CaseCoverage,
    next: Option<&'static str>,
    // Ephemeral proof for this projection, never persisted or accepted as input.
    #[serde(skip)]
    handoff: window::Handoff,
    #[serde(skip)]
    targets: Vec<decision_draft::Selection>,
}

// Only an explicit list gives machine-checkable draft criteria. Never infer
// authorization from a mention, a negated request or provider-generated text.
pub(super) fn requested(objective: &str) -> Option<Vec<&'static str>> {
    let last = objective.lines().last()?.trim();
    let line = last
        .strip_prefix("Deliverables:")
        .or_else(|| last.contains("->").then_some(last))?;
    let mut kinds = vec![];
    for item in line.split("->").flat_map(|step| step.split(['/', ','])) {
        let kind = match item.trim().to_ascii_lowercase().as_str() {
            "brd" => "brd",
            "prd" => "prd",
            "req" => "requirement",
            "pbi" => "pbi",
            "tc" => "testcase",
            "plan" => "delivery_plan",
            _ => return None,
        };
        if kinds.contains(&kind) {
            return None;
        }
        kinds.push(kind);
    }
    Some(kinds)
}

impl Session {
    pub(in crate::runtime) fn scheduled_revision(&self) -> bool {
        self.operation
            .as_ref()
            .is_some_and(|op| op.scheduled && op.selection.is_some())
    }

    // A continuation can narrow the next requested deliverable to a reviewed
    // predecessor. Never select a new file or reorder the remaining workflow.
    pub(super) fn schedule_workflow_revision(&mut self, w: &Workspace) -> Result<()> {
        if self.chat_objective.is_none()
            || self.questions.is_empty()
            || self.pending_round_answer.is_some()
            || self.pending_withdrawal.is_some()
        {
            return Ok(());
        }
        let Some(Task {
            kind: Kind::Chat,
            workflow: Some(progress),
            state,
            ..
        }) = self.task_status(w)?
        else {
            return Ok(());
        };
        // A verified sibling of the same kind does not settle another
        // target. Search in requested order only through the first gap.
        if !matches!(state, State::Blocked)
            && let Some(selection) = progress.adoption(false)
        {
            self.select_workflow(w, selection)?;
        }
        Ok(())
    }

    pub(super) fn project_workflow(
        &self,
        w: &Workspace,
        task: &mut Task,
        history: &BTreeMap<String, Vec<DraftSave>>,
    ) -> Result<()> {
        let Some(start) = self.chat_objective else {
            return Ok(());
        };
        let mut children = BTreeMap::<&str, Vec<&ArchivedSelection>>::new();
        for child in self
            .past_decision_drafts
            .iter()
            .filter(|c| c.workflow == Some(start))
        {
            children
                .entry(&child.selection.target)
                .or_default()
                .push(child);
        }
        let plan = self.delegation.as_ref();
        let legacy = requested(&task.objective);
        let checklist = legacy.is_some()
            && task
                .objective
                .lines()
                .last()
                .is_some_and(|line| line.trim().starts_with("Deliverables:"));
        let order = legacy.or_else(|| plan.map(delegation::Delegation::order));
        if order.is_none() && children.is_empty() {
            return Ok(());
        }
        let requested = order.unwrap_or_default();
        let mut verified = vec![];
        let mut handoff = window::Handoff::default();
        let mut current = true;
        // Use one ledger and one domain inventory for the entire projection.
        let receipts = self.clarification_receipts(w)?;
        let reviews = self.reviewed_saves(w)?;
        let (findings, records, freshness) = crate::validation::inspect_inventory(w)?;
        for (&path, operations) in &children {
            if let Some(a) = task.artifacts.iter_mut().find(|a| a.path == path)
                && matches!(a.state, ArtifactState::Saved)
                && let Some(review) = reviews.get(path)
                && review.execution_id == a.execution_id
                && a.sha256.as_ref() == Some(&review.candidate_sha256)
                && operations.iter().all(|child| {
                    child.selection.reflected(
                        &receipts,
                        &review.candidate_sha256,
                        &review.packet_sha256,
                    )
                })
                && self.reviewed_lineage(w, start, &history[path], operations)
            {
                a.state = ArtifactState::Reflected;
            } else {
                task.state = State::Blocked;
                current = false;
            }
        }
        let mut scope = vec![];
        for artifact in &task.artifacts {
            let path = &artifact.path;
            let pending = receipts.iter().any(|r| r.pending_for(path));
            if let Some(d) = records.active.iter().find(|d| &d.path == path)
                && matches!(
                    artifact.state,
                    ArtifactState::Saved | ArtifactState::Reflected
                )
                && (!children.contains_key(path.as_str())
                    || matches!(artifact.state, ArtifactState::Reflected))
                && d.metadata["doc_status"] == "draft"
                && let Some(review) = reviews.get(path)
                && review.execution_id == artifact.execution_id
                && d.hash == review.candidate_sha256
                && grilling::adoption::current_pins(w, review)
                && let Some(save) = history[path].last()
                && !pending
                && freshness.upstream(d).is_empty()
                && !findings
                    .iter()
                    .any(|f| f.file == *path && f.level == "ERROR")
                && clarification::saved_design_clear(
                    &records,
                    &review.packet,
                    save.args["expected_hash"].as_str(),
                )?
            {
                if let Some(operations) = children.get(path.as_str())
                    && let Some(version) = d.metadata["version"].as_i64()
                {
                    handoff.record(self, operations, &history[path], review, version);
                }
                scope.push(d);
                if !verified.contains(&d.kind) {
                    verified.push(d.kind.clone());
                }
            } else {
                current = false;
            }
        }
        // A saved sibling cannot settle an absent task-owned target. Use
        // the same verified selections for completion and idle dispatch.
        let targets = self.workflow_targets(w, start, &requested, &records, &receipts)?;
        verified.retain(|kind| !targets.iter().any(|t| &t.kind == kind));
        let coverage = if requested.contains(&"testcase") {
            crate::traceability::case_coverage(
                &records,
                &scope,
                plan.map_or(&[], |p| &p.coverage_pbis),
            )
        } else {
            Default::default()
        };
        if coverage.incomplete() {
            verified.retain(|kind| kind != "testcase");
        }
        let next = requested
            .iter()
            .copied()
            .find(|kind| !verified.iter().any(|k| k == kind));
        use delegation::Proposal;
        let proposed = match plan.map(|p| p.proposal) {
            Some(Proposal::Done) => true,
            Some(Proposal::Blocked) => false,
            _ => checklist,
        };
        // saved_design_clear checked each draft against its exact scoped
        // dependencies. A Question about a different record may stay open.
        let idle = self.status == Status::Completed
            || (self.status == Status::WaitingClarification
                && !scope.is_empty()
                && self.blocked_questions.is_empty()
                && self.pending_round_answer.is_none()
                && !self.phase.publishing());
        if plan.is_some_and(|p| p.aside || p.stalled) {
            task.state = State::Suspended;
        } else if proposed
            && current
            && next.is_none()
            && idle
            && self.pending.is_empty()
            && self.draft_preview.is_none()
        {
            // We can verify a declared set, but cannot prove a model's
            // selection exhausted the natural-language assignment.
            let external_cases = requested.contains(&"testcase")
                && (!requested.contains(&"pbi") || !coverage.coverage_pbis.is_empty());
            task.state = if requested.is_empty() || external_cases {
                State::ModelAssessed
            } else {
                State::Done
            };
        } else if plan.is_some_and(|p| p.proposal == Proposal::Blocked)
            && matches!(task.state, State::Active)
            && !targets.iter().any(|t| Some(t.kind.as_str()) == next)
        {
            task.state = State::Blocked;
        }
        task.workflow = Some(Progress {
            steps: plan.map(|p| p.steps.clone()).unwrap_or_default(),
            proposal: plan.map(|p| p.proposal),
            skills: self.task_skills()?,
            requested,
            verified,
            coverage,
            next,
            handoff,
            targets,
        });
        Ok(())
    }
}

impl Session {
    // Called only at an idle point in the live, budgeted execution loop.
    // Never re-enter a pending tool, a selected pause or a confirmation.
    pub(in crate::runtime) fn continue_idle(
        &mut self,
        w: &Workspace,
        events: &UnboundedSender<Event>,
    ) -> Result<bool> {
        if self.status != Status::Completed
            || !self.pending.is_empty()
            || self.draft_preview.is_some()
            || self.pending_approval.is_some()
            || self.pending_round_answer.is_some()
            || self.pending_withdrawal.is_some()
            || self.deferred_steering.is_some()
            || self.phase.publishing()
            || self.phase.applying_source()
            || self.delegation.as_ref().is_some_and(|p| p.aside)
            || self.chat_objective.is_none()
        {
            return Ok(false);
        }
        if self.selection().is_some() {
            if self.delegation.is_none()
                || !self.scheduled_revision()
                || !matches!(
                    self.task_status(w)?,
                    Some(Task {
                        state: State::Done,
                        ..
                    })
                )
            {
                return Ok(false);
            }
            self.begin_operation();
        }
        if self.delegation.is_none() && self.questions.is_empty() {
            return Ok(false);
        }
        let Some(Task {
            id,
            state: State::Active,
            workflow: Some(flow),
            artifacts,
            ..
        }) = self.task_status(w)?
        else {
            return Ok(false);
        };
        // Legacy Chat without any saved draft has no durable execution plan.
        if self.delegation.is_none() && artifacts.is_empty() {
            return Ok(false);
        }
        let selection = flow.adoption(true);
        if self.delegation.is_none() && selection.is_none() {
            return Ok(false);
        }
        if artifacts
            .iter()
            .any(|a| matches!(a.state, ArtifactState::Stale))
        {
            return Ok(false);
        }
        let key = flow.proof_key(&id, &artifacts, selection.as_ref())?;
        if self.idle_attempt.as_ref() == Some(&key) {
            self.pause_unchanged(&flow, events);
            return Ok(false);
        }
        self.idle_attempt = Some(key);
        let previous_bytes = self.last_output.len();
        self.last_output.clear();
        let _ = events.send(Event::ReplaceText {
            previous_bytes,
            text: String::new(),
        });
        self.begin_operation();
        if let Some(selection) = selection {
            self.select_workflow(w, selection)?;
        } else {
            self.history.push(json!({"role":"user","content":include_str!("../../../resources/prompts/task/idle.md")}));
        }
        self.status = Status::Running;
        Ok(true)
    }

    pub(super) fn pause_unchanged(&mut self, flow: &Progress, events: &UnboundedSender<Event>) {
        self.status = Status::Completed;
        if let Some(plan) = &mut self.delegation {
            plan.stalled = true;
        }
        let previous_bytes = self.last_output.len();
        self.last_output = format!(
            "Task paused with unchanged proof. Next: {}. Review the current evidence before continuing.",
            flow.next.unwrap_or("verify outstanding outcomes")
        );
        let _ = events.send(Event::ReplaceText {
            previous_bytes,
            text: self.last_output.clone(),
        });
    }

    fn select_workflow(
        &mut self,
        w: &Workspace,
        selection: decision_draft::Selection,
    ) -> Result<()> {
        let op = self
            .operation
            .as_mut()
            .context("Missing workflow operation")?;
        op.pause = Some(selection.discovery(w));
        op.selection = Some(selection);
        op.scheduled = true;
        // A proposal made before adoption cannot settle the resumed parent.
        if let Some(plan) = &mut self.delegation {
            plan.proposal = delegation::Proposal::Active;
        }
        self.last_output.clear();
        Ok(())
    }
}

impl Progress {
    pub(super) fn proof_key(
        &self,
        id: &str,
        artifacts: &[Artifact],
        selection: Option<&decision_draft::Selection>,
    ) -> Result<String> {
        let pins = artifacts
            .iter()
            .map(|a| (&a.path, &a.sha256, &a.state))
            .collect::<Vec<_>>();
        Ok(hash(&serde_json::to_vec(&(
            id,
            &selection,
            self.next,
            &self.verified,
            &self.coverage,
            pins,
        ))?))
    }
    fn adoption(&self, allow_create: bool) -> Option<decision_draft::Selection> {
        self.targets
            .iter()
            .find(|t| Some(t.kind.as_str()) == self.next && (allow_create || t.is_revision()))
            .cloned()
    }
}

#[test]
fn only_explicit_order_defines_draft_criteria() {
    assert_eq!(
        requested("No PRD.\nDeliverables: BRD -> plan").unwrap(),
        ["brd", "delivery_plan"]
    );
    assert_eq!(requested("Discuss PRD and BRD only"), None);
    assert_eq!(requested("Deliverables: BRD -> skip PRD"), None);
}
