//! Project ordered deliverables from the accepted input and current local saves.
//! The input index and the existing operation archive survive history compaction.
use super::*;
use continuation::{ArchivedSelection, DraftSave};
use std::collections::BTreeMap;
mod window;

#[derive(Serialize)]
pub struct Progress {
    skills: Vec<String>,
    requested: Vec<&'static str>,
    verified: Vec<String>,
    next: Option<&'static str>,
    // Ephemeral proof for this projection, never persisted or accepted as input.
    #[serde(skip)]
    handoff: window::Handoff,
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
    // Replay the workflow's completed ledger writes in order. History can
    // disprove a missing or reordered write, never authorize one by itself.
    fn reviewed_lineage(
        &self,
        w: &Workspace,
        saves: &[DraftSave],
        operations: &[&ArchivedSelection],
    ) -> bool {
        let target = &operations[0].selection;
        let Some(start) = self.chat_objective else {
            return false;
        };
        let Ok(outputs) = target.saved_outputs(self, start) else {
            return false;
        };
        if saves.len() != outputs.len()
            || saves.iter().zip(outputs).any(|(save, (id, output))| {
                id != save.execution_id
                    || serde_json::from_str::<Value>(output).ok().as_ref() != Some(&save.result)
            })
        {
            return false;
        }

        let mut adopted = 0;
        let mut end = start;
        for (i, save) in saves.iter().enumerate() {
            let mut locations = self
                .tool_executions
                .iter()
                .filter(|(_, calls)| calls.values().any(|id| id == &save.execution_id));
            let Some((&index, _)) = locations.next() else {
                return false;
            };
            if locations.next().is_some() || index < end || index >= self.history.len() {
                return false;
            }
            let selected = self.selection_at(index);
            if let Some((at, selection)) = selected {
                let Some(child) = operations.get(adopted) else {
                    return false;
                };
                let Some(range) = &child.history_range else {
                    return false;
                };
                if at < end || range.end > self.history.len() {
                    return false;
                }
                if range.start == at && range.contains(&index) && &child.selection == selection {
                    end = range.end;
                    adopted += 1;
                } else if index >= range.start || !child.selection.same_decision(selection) {
                    // A confirmed but unapplied attempt can precede a retry
                    // of this exact decision. It cannot satisfy the child.
                    return false;
                }
            }
            if adopted == 0 && selected.is_none() {
                continue;
            }
            let identity = selected.map_or(target, |(_, selection)| selection);
            let review = if i == 0 {
                identity.confirmed_create(w, self, start, save)
            } else {
                identity.archived_revision(w, self, save, &saves[i - 1], selected.is_some())
            };
            let Ok(review) = review else {
                return false;
            };
            // A confirmed predecessor may predate adoption. Require each applied
            // unit from its own adoption save through every subsequent revision.
            if !operations[..adopted]
                .iter()
                .all(|child| child.selection.applied_in(w, review))
            {
                return false;
            }
        }
        adopted == operations.len()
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
        let mut handoff = window::Handoff::default();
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
                if let Some(operations) = children.get(path.as_str())
                    && let Some(version) = d.metadata["version"].as_i64()
                {
                    handoff.record(self, operations, &history[path], review, version);
                }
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
