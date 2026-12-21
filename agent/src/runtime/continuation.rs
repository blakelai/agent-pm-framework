//! The execution status controls resumption. This read-only projection describes
//! the response and independently verified writes, never goal or approval state.
use super::*;

/// A history boundary, not a second journal. Manual continuation can start
/// without a new user message. Pending tools retain their original execution IDs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Operation {
    start: usize,
    stop: Option<Stop>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum Stop {
    Empty,
    Refused,
}

#[derive(Serialize)]
pub struct Continuation {
    outcome: Outcome,
    saved_drafts: Vec<SavedDraft>,
}

#[derive(Serialize)]
struct SavedDraft {
    execution_id: String,
    path: String,
    kind: String,
    sha256: String,
}

impl Session {
    pub(super) fn begin_operation(&mut self) {
        if self.operation.is_none() || (self.pending.is_empty() && self.status != Status::Running) {
            self.operation = Some(Operation {
                start: self.history.len(),
                stop: None,
            });
        }
    }

    pub(super) fn provider_stop(&mut self, stop: Stop) {
        if let Some(op) = &mut self.operation {
            op.stop = Some(stop);
        }
    }

    pub fn continuation(&self, w: &Workspace) -> Result<Option<Continuation>> {
        let Some(op) = &self.operation else {
            return Ok(None);
        };
        let outcome = match self.status {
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
        let saved_drafts = self.current_saves(w, op.start)?;
        Ok(Some(Continuation {
            outcome,
            saved_drafts,
        }))
    }

    fn awaiting_answer(&self, w: &Workspace) -> bool {
        self.round_questions().any(|q| {
            crate::records::read(w, &q.path).is_ok_and(|d| {
                self.held_reply(&d).is_none()
                    && self.later_gate_questions.get(&q.path) != Some(&d.hash)
                    && d.metadata["workflow_status"] != "resolved"
            })
        })
    }

    fn current_saves(&self, w: &Workspace, start: usize) -> Result<Vec<SavedDraft>> {
        let ids = self
            .tool_executions
            .range(start..)
            .flat_map(|(_, calls)| calls.values())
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
        let label = match self.outcome {
            Outcome::WaitingForUser => "Waiting for an answer",
            Outcome::ClarificationPending => "Clarification still open",
            Outcome::Reply => "Reply received",
            Outcome::NoOutput => "No output from the provider",
            Outcome::Refused => "Provider refused",
            Outcome::Failed => "Failed",
            Outcome::Paused => "",
        };
        if self.saved_drafts.is_empty() {
            return match self.outcome {
                Outcome::Reply => Some("Reply received · no draft save verified this turn".into()),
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
