//! Project ordered deliverables from the accepted input and current local saves.
//! The input index and the existing operation archive survive history compaction.
use super::*;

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
    pub(super) fn project_workflow(&self, w: &Workspace, task: &mut Task) -> Result<()> {
        let Some(start) = self.chat_objective else {
            return Ok(());
        };
        let mut children = self
            .past_decision_drafts
            .iter()
            .filter(|child| child.workflow == Some(start))
            .peekable();
        let order = requested(&task.objective);
        if order.is_none() && children.peek().is_none() {
            return Ok(());
        }
        let requested = order.unwrap_or_default();
        let mut verified = vec![];
        let mut current = true;
        // Use one ledger and one domain inventory for the entire projection.
        let receipts = self.clarification_receipts(w)?;
        let reviews = grilling::adoption::saves(w, self)?;
        let (findings, records, freshness) = crate::validation::inspect_inventory(w)?;
        for child in children {
            let selection = &child.selection;
            let reflected = task
                .artifacts
                .iter_mut()
                .find(|a| a.path == selection.target)
                .filter(|a| matches!(a.state, ArtifactState::Saved))
                .filter(|a| {
                    let Some(review) = reviews.get(&a.path) else {
                        return false;
                    };
                    let Some(range) = &child.history_range else {
                        return false;
                    };
                    range.start < range.end
                        && range.end <= self.history.len()
                        && review.execution_id == a.execution_id
                        && a.sha256.as_ref() == Some(&review.candidate_sha256)
                        && self.tool_executions.range(range.clone()).any(|(_, calls)| {
                            calls.values().any(|id| Some(id) == a.execution_id.as_ref())
                        })
                        && selection.reflected(
                            &receipts,
                            &review.candidate_sha256,
                            &review.packet_sha256,
                        )
                });
            if let Some(a) = reflected {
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
                && d.metadata["doc_status"] == "draft"
                && reviews.get(path).is_some_and(|r| {
                    r.execution_id == artifact.execution_id
                        && d.hash == r.candidate_sha256
                        && grilling::adoption::current_pins(w, r)
                })
                && !pending
                && freshness.upstream(d).is_empty()
                && !findings
                    .iter()
                    .any(|f| f.file == *path && f.level == "ERROR")
                && clarification::blockers_in(&records, path, None, &[])?.is_empty()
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
