//! Project ordered deliverables from the accepted input and current local saves.
//! The input index and the existing operation archive survive history compaction.
use super::*;
use continuation::{ArchivedSelection, DraftSave};
use std::collections::BTreeMap;

#[derive(Serialize)]
pub struct Progress {
    skills: Vec<String>,
    requested: Vec<&'static str>,
    verified: Vec<String>,
    next: Option<&'static str>,
}

// Only an explicit list gives machine-checkable draft criteria. Never infer
// authorization from a mention, a negated request or provider-generated text.
fn requested(objective: &str) -> Option<Vec<&'static str>> {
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
    // Follow ledger order from the first linked revision. Each subsequent
    // save must be a confirmed selection against the preceding exact bytes.
    // Unadopted retries can be intermediate saves, never the final tip.
    fn reviewed_lineage(
        &self,
        w: &Workspace,
        saves: &[DraftSave],
        operations: &[&ArchivedSelection],
    ) -> bool {
        let mut required = operations.iter().copied().peekable();
        let mut started = false;
        let mut adopted = false;
        for pair in saves.windows(2) {
            let save = &pair[1];
            let mut locations = self
                .tool_executions
                .iter()
                .filter(|(_, calls)| calls.values().any(|id| id == &save.execution_id));
            let Some((&index, _)) = locations.next() else {
                return false;
            };
            if locations.next().is_some() {
                return false;
            }
            let child = required.next_if(|child| {
                child
                    .history_range
                    .as_ref()
                    .is_some_and(|r| r.contains(&index) && r.end <= self.history.len())
            });
            started |= child.is_some();
            if !started {
                continue;
            }
            let Some((start, selection)) = self.selection_at(index) else {
                return false;
            };
            if let Some(child) = child
                && (&child.selection != selection
                    || child.history_range.as_ref().map(|r| r.start) != Some(start))
            {
                return false;
            }
            adopted = child.is_some();
            if selection
                .archived_revision(w, self, save, &pair[0], adopted)
                .is_err()
            {
                return false;
            }
        }
        adopted && required.next().is_none()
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
        let order = requested(&task.objective);
        if order.is_none() && children.is_empty() {
            return Ok(());
        }
        let requested = order.unwrap_or_default();
        let mut verified = vec![];
        let mut current = true;
        // Use one ledger and one domain inventory for the entire projection.
        let receipts = self.clarification_receipts(w)?;
        let reviews = grilling::adoption::saves(w, self)?;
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
                && self.reviewed_lineage(w, &history[path], operations)
            {
                a.state = ArtifactState::Reflected;
            } else {
                task.state = State::Blocked;
                current = false;
            }
        }
        for artifact in &task.artifacts {
            let path = &artifact.path;
            let pending = receipts.iter().any(|receipt| matches!(receipt,
                ClarificationReceipt::Published { adoption, .. }
                    if adoption.iter().any(|row| row["path"] == *path && row["state"] != "reflected")));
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
                if !verified.contains(&d.kind) {
                    verified.push(d.kind.clone());
                }
            } else {
                current = false;
            }
        }
        let next = requested
            .iter()
            .copied()
            .find(|kind| !verified.iter().any(|k| k == kind));
        if task
            .objective
            .lines()
            .last()
            .is_some_and(|line| line.trim().starts_with("Deliverables:"))
            && !requested.is_empty()
            && next.is_none()
            && current
            && self.status == Status::Completed
            && self.pending.is_empty()
            && !self.questions.iter().any(Question::is_pending)
        {
            task.state = State::Done;
        }
        task.workflow = Some(Progress {
            skills: self.task_skills()?,
            requested,
            verified,
            next,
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
