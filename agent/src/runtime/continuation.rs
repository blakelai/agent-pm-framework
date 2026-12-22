//! The execution status controls resumption. This read-only projection describes
//! the response and independently verified writes, never goal or approval state.
use super::*;

/// A history boundary, not a second journal. Manual continuation can start
/// without a new user message. Pending tools retain their original execution IDs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Operation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) selection: Option<decision_draft::Selection>,
    start: usize,
    stop: Option<Stop>,
    // A legacy pause can resume calls issued before the first known boundary.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    resumed_drafts: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum Stop {
    Empty,
    Refused,
}

#[derive(Serialize)]
pub struct Continuation {
    #[serde(skip_serializing_if = "Option::is_none")]
    decision_draft: Option<DecisionProgress>,
    outcome: Outcome,
    saved_drafts: Vec<SavedDraft>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    review_published_targets: Vec<PendingTarget>,
}

#[derive(Serialize)]
struct DecisionProgress {
    selection: decision_draft::Selection,
    state: &'static str,
}

#[derive(Serialize)]
struct PendingTarget {
    question_id: String,
    path: String,
}

#[derive(Serialize)]
struct SavedDraft {
    execution_id: String,
    path: String,
    kind: String,
    sha256: String,
}

// Keep the original operation boundary when another turn starts. Historical
// selections without an execution range remain readable but cannot prove a save.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ArchivedSelection {
    #[serde(flatten)]
    selection: decision_draft::Selection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    history_range: Option<std::ops::Range<usize>>,
}

impl Session {
    pub(super) fn archive_selection(&mut self) {
        if let Some(op) = &mut self.operation
            && let Some(selection) = op.selection.take()
        {
            self.past_decision_drafts.push(ArchivedSelection {
                selection,
                history_range: Some(op.start..self.history.len()),
            });
        }
    }

    pub(super) fn selection_for_execution(&self, id: &str) -> Option<&decision_draft::Selection> {
        let (&item, _) = self
            .tool_executions
            .iter()
            .rev()
            .find(|(_, calls)| calls.values().any(|v| v == id))?;
        if let Some(op) = &self.operation
            && item >= op.start
        {
            return op.selection.as_ref();
        }
        self.past_decision_drafts
            .iter()
            .rev()
            .find(|old| {
                old.history_range
                    .as_ref()
                    .is_some_and(|range| range.contains(&item))
            })
            .map(|old| &old.selection)
    }

    pub(super) fn begin_operation(&mut self) {
        let resuming = !self.pending.is_empty() || self.status == Status::Running;
        if resuming && self.operation.is_some() {
            return;
        }
        // Never widen the boundary to an entire historical response. A sibling
        // call may already have completed. Wire IDs alone can also be reused.
        let mut resumed_drafts = Vec::new();
        for call in self
            .pending
            .iter()
            .filter(|call| call.name == "write_draft")
        {
            let Some(id) = &call.execution_id else { return };
            if self.tool_execution_at(self.history.len(), &call.id) != Some(id.as_str()) {
                return;
            }
            resumed_drafts.push(id.clone());
        }
        if resuming && resumed_drafts.is_empty() {
            return;
        }
        self.archive_selection();
        self.operation = Some(Operation {
            selection: None,
            start: self.history.len(),
            stop: None,
            resumed_drafts,
        });
    }

    pub(super) fn provider_stop(&mut self, stop: Stop) {
        if let Some(op) = &mut self.operation {
            op.stop = Some(stop);
        }
    }

    pub fn continuation(&self, w: &Workspace) -> Result<Option<Continuation>> {
        Ok(self.continuation_and_receipts(w)?.0)
    }

    pub fn continuation_and_receipts(
        &self,
        w: &Workspace,
    ) -> Result<(Option<Continuation>, Vec<ClarificationReceipt>)> {
        let receipts = self.clarification_receipts(w)?;
        Ok((self.continuation_with_receipts(w, &receipts)?, receipts))
    }

    fn continuation_with_receipts(
        &self,
        w: &Workspace,
        receipts: &[ClarificationReceipt],
    ) -> Result<Option<Continuation>> {
        let Some(op) = &self.operation else {
            return Ok(None);
        };
        let saved_drafts = self.current_saves(w, op)?;
        let outcome = match self.status {
            Status::Completed if op.selection.is_some() && !saved_drafts.is_empty() => {
                Outcome::DraftSaved
            }
            Status::WaitingClarification if self.awaiting_answer(w) => Outcome::WaitingForUser,
            Status::WaitingClarification => Outcome::ClarificationPending,
            Status::Failed => match op.stop {
                Some(Stop::Empty) => Outcome::NoOutput,
                Some(Stop::Refused) => Outcome::Refused,
                None => Outcome::Failed,
            },
            Status::Completed if self.last_output.trim().is_empty() => Outcome::NoOutput,
            Status::Completed => Outcome::Reply,
            _ => Outcome::Paused,
        };
        let mut review_published_targets = Vec::new();
        if matches!(outcome, Outcome::Reply) && saved_drafts.is_empty() {
            for receipt in receipts {
                if let ClarificationReceipt::Published {
                    question_id,
                    question,
                    answer_path,
                    answer_sha256,
                    adoption,
                    ..
                } = receipt
                    && self.continues_publication(op.start, question, answer_path, answer_sha256)
                {
                    for target in adoption {
                        if target["state"] == "pending"
                            && let Some(path) = target["path"].as_str()
                        {
                            review_published_targets.push(PendingTarget {
                                question_id: question_id.clone(),
                                path: path.into(),
                            });
                        }
                    }
                }
            }
        }
        let decision_draft = op.selection.as_ref().map(|selection| {
            let adopted = saved_drafts.iter().any(|d| {
                d.path == selection.target
                    && d.kind == "brd"
                    && self.reviewed_save(w, &d.path).is_some_and(|r| {
                        r.execution_id.as_ref() == Some(&d.execution_id)
                            && r.candidate_sha256 == d.sha256
                            && selection.reflected(receipts, &d.sha256, &r.packet_sha256)
                    })
            });
            DecisionProgress {
                selection: selection.clone(),
                state: if adopted { "adopted" } else { "pending" },
            }
        });
        Ok(Some(Continuation {
            decision_draft,
            review_published_targets,
            outcome,
            saved_drafts,
        }))
    }

    fn awaiting_answer(&self, w: &Workspace) -> bool {
        let Ok(records) = crate::records::Records::load(w) else {
            return false;
        };
        self.round_questions().any(|q| {
            records
                .active
                .iter()
                .find(|d| d.path == q.path)
                .is_some_and(|d| {
                    self.answer_option(&records, d).is_some()
                        && self.held_reply(d).is_none()
                        && self.later_gate_questions.get(&q.path) != Some(&d.hash)
                })
        })
    }

    fn current_saves(&self, w: &Workspace, op: &Operation) -> Result<Vec<SavedDraft>> {
        let ids = self
            .tool_executions
            .range(op.start..)
            .flat_map(|(_, calls)| calls.values())
            .chain(&op.resumed_drafts)
            .map(String::as_str)
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        let mut latest = std::collections::BTreeMap::new();
        for call in store.draft_calls(&self.id, &ids)? {
            let Some(result) = call.result else { continue };
            let result: Value = serde_json::from_str(&result)?;
            if result["status"] != "draft_saved" {
                continue;
            }
            let args: Value = serde_json::from_str(&call.arguments)?;
            let path = tools::string(&args, "path")?.to_owned();
            latest.insert(
                path,
                (call.call_id, tools::string(&result, "sha256")?.to_owned()),
            );
        }
        Ok(latest
            .into_iter()
            .filter_map(|(path, (execution_id, sha256))| {
                let d = crate::records::read(w, &path).ok()?;
                (d.hash == sha256).then_some(SavedDraft {
                    execution_id,
                    path,
                    kind: d.kind,
                    sha256,
                })
            })
            .collect())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    DraftSaved,
    WaitingForUser,
    ClarificationPending,
    NoOutput,
    Refused,
    Failed,
    Reply,
    Paused,
}

impl Continuation {
    pub fn summary(&self) -> Option<String> {
        if let Some(d) = &self.decision_draft {
            let saved = self
                .saved_drafts
                .iter()
                .find(|s| s.path == d.selection.target)
                .map(|s| format!("Draft saved · SHA256 {}", s.sha256))
                .unwrap_or_else(|| "No current save verified".into());
            return Some(format!(
                "{} · {saved} · decision adoption {}",
                d.selection.target, d.state
            ));
        }
        let label = match self.outcome {
            Outcome::WaitingForUser => "Waiting for an answer",
            Outcome::ClarificationPending => "Clarification still open",
            Outcome::Reply => "Reply received",
            Outcome::DraftSaved => "Draft saved",
            Outcome::NoOutput => "No output from the provider",
            Outcome::Refused => "Provider refused",
            Outcome::Failed => "Failed",
            Outcome::Paused => "",
        };
        if self.saved_drafts.is_empty() {
            return match self.outcome {
                Outcome::Reply => {
                    let mut lines =
                        vec!["Reply received · no draft save verified this turn".to_owned()];
                    for target in &self.review_published_targets {
                        lines.push(format!("{} already published · adoption pending in {} · review the target against the published decision before continuing. No repeat publication needed.", target.question_id, target.path));
                    }
                    Some(lines.join("\n"))
                }
                Outcome::Paused | Outcome::Failed => None,
                _ => Some(label.into()),
            };
        }
        let mut lines = vec![];
        if !label.is_empty() {
            lines.push(label.to_owned());
        }
        for draft in &self.saved_drafts {
            lines.push(format!(
                "Draft saved · {} · {} · SHA256 {}",
                draft.kind, draft.path, draft.sha256
            ));
        }
        Some(lines.join("\n"))
    }
}
