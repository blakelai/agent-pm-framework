//! The execution status controls resumption. This read-only projection describes
//! the response and independently verified writes, never goal or approval state.
use super::*;

/// A history boundary, not a second journal. Manual continuation can start
/// without a new user message. Pending tools retain their original execution IDs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Operation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) selection: Option<decision_draft::Selection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) guidance_sha256: Option<String>,
    // A clean stop before consuming a selected review, never a write grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) guidance_pause: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pause: Option<Readiness>,
    // Old selections retained only the last negative review context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) paused_review: Option<String>,
    #[serde(default, alias = "revisions", skip_serializing_if = "Vec::is_empty")]
    pub(super) negative_reviews: Vec<execution::NegativeReview>,
    pub(super) start: usize,
    pub(super) stop: Option<Stop>,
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

#[derive(Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Adoption {
    Adopted,
    Pending,
}

impl Adoption {
    fn label(&self) -> &'static str {
        match self {
            Self::Adopted => "adopted",
            Self::Pending => "pending",
        }
    }
}

#[derive(Serialize)]
struct DecisionProgress {
    selection: decision_draft::Selection,
    state: Adoption,
    #[serde(skip)]
    stale_save: bool,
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
    pub(super) selection: decision_draft::Selection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) workflow: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) history_range: Option<std::ops::Range<usize>>,
}

pub(super) struct DraftSave {
    pub(super) execution_id: String,
    pub(super) args: Value,
    pub(super) result: Value,
}

impl Session {
    pub(super) fn archive_selection(&mut self) {
        if let Some(op) = &mut self.operation
            && let Some(selection) = op.selection.take()
        {
            op.pause = None;
            op.paused_review = None;
            op.negative_reviews.clear();
            self.past_decision_drafts.push(ArchivedSelection {
                selection,
                workflow: self.chat_objective,
                history_range: Some(op.start..self.history.len()),
            });
        }
    }

    pub(super) fn selection_at(&self, item: usize) -> Option<(usize, &decision_draft::Selection)> {
        if let Some(op) = &self.operation
            && item >= op.start
        {
            return Some((op.start, op.selection.as_ref()?));
        }
        self.past_decision_drafts.iter().rev().find_map(|old| {
            let range = old.history_range.as_ref()?;
            range
                .contains(&item)
                .then_some((range.start, &old.selection))
        })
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
            pause: None,
            paused_review: None,
            negative_reviews: vec![],
            guidance_sha256: None,
            guidance_pause: None,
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

    pub(super) fn continuation_with_receipts(
        &self,
        w: &Workspace,
        receipts: &[ClarificationReceipt],
    ) -> Result<Option<Continuation>> {
        let Some(op) = &self.operation else {
            return Ok(None);
        };
        let (saved_drafts, stale_save) = self.current_saves(w, op)?;
        let outcome = match self.turn_result() {
            _ if self.status == Status::Completed
                && op.selection.is_some()
                && !saved_drafts.is_empty() =>
            {
                Outcome::DraftSaved
            }
            Some(TurnResult::Empty | TurnResult::ToolCompleted) => Outcome::NoOutput,
            Some(TurnResult::Refused) => Outcome::Refused,
            Some(TurnResult::Error) => Outcome::Failed,
            Some(TurnResult::Reply) => Outcome::Reply,
            _ if self.status == Status::WaitingClarification && self.awaiting_answer(w) => {
                Outcome::WaitingForUser
            }
            _ if self.status == Status::WaitingClarification => Outcome::ClarificationPending,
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
                state: if adopted {
                    Adoption::Adopted
                } else {
                    Adoption::Pending
                },
                stale_save,
            }
        });
        Ok(Some(Continuation {
            decision_draft,
            review_published_targets,
            outcome,
            saved_drafts,
        }))
    }

    pub(super) fn awaiting_answer(&self, w: &Workspace) -> bool {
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

    // Only local executions in the requested range count. Operations use their
    // dispatch boundary. An unscoped Chat task can span several such ranges.
    pub(super) fn draft_saves(
        &self,
        w: &Workspace,
        start: usize,
        resumed: &[String],
    ) -> Result<std::collections::BTreeMap<String, (String, String)>> {
        let mut latest = std::collections::BTreeMap::new();
        for (path, saves) in self.draft_history(w, start, resumed)? {
            if let Some(save) = saves.into_iter().next_back() {
                latest.insert(
                    path,
                    (
                        save.execution_id,
                        tools::string(&save.result, "sha256")?.to_owned(),
                    ),
                );
            }
        }
        Ok(latest)
    }

    pub(super) fn draft_history(
        &self,
        w: &Workspace,
        start: usize,
        resumed: &[String],
    ) -> Result<std::collections::BTreeMap<String, Vec<DraftSave>>> {
        let ids = self
            .tool_executions
            .range(start..)
            .flat_map(|(_, calls)| calls.values())
            .chain(resumed)
            .map(String::as_str)
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(Default::default());
        }
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        let mut history = std::collections::BTreeMap::<String, Vec<DraftSave>>::new();
        for call in store.draft_calls(&self.id, &ids)? {
            let Some(result) = call.result else { continue };
            let result: Value = serde_json::from_str(&result)?;
            if result["status"] != "draft_saved" {
                continue;
            }
            let args: Value = serde_json::from_str(&call.arguments)?;
            let path = tools::string(&args, "path")?.to_owned();
            history.entry(path).or_default().push(DraftSave {
                execution_id: call.call_id,
                args,
                result,
            });
        }
        Ok(history)
    }

    fn current_saves(&self, w: &Workspace, op: &Operation) -> Result<(Vec<SavedDraft>, bool)> {
        let latest = self.draft_saves(w, op.start, &op.resumed_drafts)?;
        let selected_save = op
            .selection
            .as_ref()
            .is_some_and(|d| latest.contains_key(&d.target));
        let current: Vec<_> = latest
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
            .collect();
        let stale = selected_save
            && !current
                .iter()
                .any(|save| op.selection.as_ref().is_some_and(|d| d.target == save.path));
        Ok((current, stale))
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
    pub(super) fn decision_evidence(&self) -> Option<task::Artifact> {
        let decision = self.decision_draft.as_ref()?;
        let path = &decision.selection.target;
        let save = self.saved_drafts.iter().find(|d| d.path == *path);
        Some(task::Artifact {
            path: path.clone(),
            state: if decision.state == Adoption::Adopted {
                task::ArtifactState::Reflected
            } else if decision.stale_save {
                task::ArtifactState::Stale
            } else if save.is_some() {
                task::ArtifactState::Saved
            } else {
                task::ArtifactState::Pending
            },
            sha256: save.map(|r| r.sha256.clone()),
            execution_id: save.map(|r| r.execution_id.clone()),
        })
    }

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
                d.selection.target,
                d.state.label()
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
