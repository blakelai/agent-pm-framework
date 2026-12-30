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
    proposal: Option<delegation::Proposal>,
    requested: Vec<&'static str>,
    verified: Vec<String>,
    uncovered: Vec<String>,
    next: Option<&'static str>,
    // Ephemeral proof for this projection, never persisted or accepted as input.
    #[serde(skip)]
    handoff: window::Handoff,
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
        let Some(start) = self.chat_objective else {
            return Ok(());
        };
        if self.questions.is_empty()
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
        let end = progress
            .next
            .and_then(|next| progress.requested.iter().position(|k| *k == next))
            .map_or(progress.requested.len(), |index| index + 1);
        if matches!(state, State::Blocked) {
            return Ok(());
        }
        if let Some(selection) = self.next_revision(w, start, &progress.requested[..end])? {
            let op = self
                .operation
                .as_mut()
                .context("Missing workflow operation")?;
            op.pause = Some(selection.discovery(w));
            op.selection = Some(selection);
            op.scheduled = true;
            self.last_output.clear();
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
        let order = requested(&task.objective).or_else(|| plan.map(delegation::Delegation::order));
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
        let uncovered = if requested.contains(&"pbi") && requested.contains(&"testcase") {
            crate::traceability::uncovered_design(&records, &scope)
        } else {
            vec![]
        };
        if !uncovered.is_empty() {
            verified.retain(|kind| kind != "testcase");
        }
        let next = requested
            .iter()
            .copied()
            .find(|kind| !verified.iter().any(|k| k == kind));
        use delegation::Proposal;
        let proposed = plan.map_or_else(
            || {
                !requested.is_empty()
                    && task
                        .objective
                        .lines()
                        .last()
                        .is_some_and(|line| line.trim().starts_with("Deliverables:"))
            },
            |p| p.proposal == Proposal::Done,
        );
        // saved_design_clear checked each draft against its exact scoped
        // dependencies. A Question about a different record may stay open.
        let idle = self.status == Status::Completed
            || (self.status == Status::WaitingClarification
                && !scope.is_empty()
                && self.blocked_questions.is_empty()
                && self.pending_round_answer.is_none()
                && !self.phase.publishing());
        if plan.is_some_and(|p| p.aside) {
            task.state = State::Suspended;
        } else if proposed
            && current
            && next.is_none()
            && idle
            && self.pending.is_empty()
            && self.draft_preview.is_none()
        {
            task.state = State::Done;
        } else if plan.is_some_and(|p| p.proposal == Proposal::Blocked)
            && matches!(task.state, State::Active)
        {
            task.state = State::Blocked;
        }
        task.workflow = Some(Progress {
            steps: plan.map(|p| p.steps.clone()).unwrap_or_default(),
            proposal: plan.map(|p| p.proposal),
            skills: self.task_skills()?,
            requested,
            verified,
            uncovered,
            next,
            handoff,
        });
        Ok(())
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
