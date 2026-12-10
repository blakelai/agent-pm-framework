//! A persisted withdrawal plan with deterministic before and after versions for every note.
use super::{can_withdraw, withdrawal_note, withdrawn, write_version};
use crate::{
    records,
    workspace::{Document, Workspace, hash},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Round { deferred: Vec<(String, String)> },
    DeleteSession,
}
impl Kind {
    fn reason(&self) -> &'static str {
        match self {
            Self::Round { .. } => "user_withdrew",
            Self::DeleteSession => "session_deletion_requested",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Batch {
    pub(crate) kind: Kind,
    id: String,
    confirmed_at: String,
    entries: Vec<Entry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    path: String,
    before: String,
    after: String,
    // Carried entries may have been published by an earlier batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operation_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReviewStatus {
    Withdrawn,
    EditedAfterWithdrawal,
    Open,
    Changed,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReviewedQuestion {
    pub(crate) path: String,
    pub(crate) status: ReviewStatus,
    version: Option<String>,
}

impl ReviewedQuestion {
    pub(crate) fn verified_withdrawal(&self) -> bool {
        matches!(
            self.status,
            ReviewStatus::Withdrawn | ReviewStatus::EditedAfterWithdrawal
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Progress {
    pub(crate) withdrawn: Vec<String>,
    pub(crate) open: Vec<String>,
    pub(crate) changed: Vec<String>,
}

impl fmt::Display for Progress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (label, paths) in [
            ("Withdrawn", &self.withdrawn),
            ("Still open in this batch", &self.open),
            ("Changed or unavailable", &self.changed),
        ] {
            writeln!(
                f,
                "{label} — {}",
                if paths.is_empty() {
                    "none".into()
                } else {
                    paths.join(", ")
                }
            )?;
        }
        Ok(())
    }
}

impl Batch {
    pub(crate) fn reviewed(
        w: &Workspace,
        session: &str,
        kind: Kind,
        docs: impl IntoIterator<Item = Document>,
        previous: Option<&Self>,
    ) -> Result<Self> {
        let mut batch = Self {
            kind,
            id: uuid::Uuid::new_v4().to_string(),
            confirmed_at: records::timestamp(),
            entries: Vec::new(),
        };
        if let Some(previous) = previous {
            // Only carry forward bytes this operation demonstrably published.
            batch
                .entries
                .extend(previous.entries.iter().filter_map(|entry| {
                    let doc = records::read(w, &entry.path).ok()?;
                    (doc.hash == entry.after).then(|| Entry {
                        operation_id: doc.metadata["withdrawal_operation_id"]
                            .as_str()
                            .map(String::from),
                        ..entry.clone()
                    })
                }));
        }
        for doc in docs {
            let note = batch.note(&doc, session)?;
            batch.entries.push(Entry {
                path: doc.path,
                before: doc.hash,
                after: hash(note.as_bytes()),
                operation_id: None,
            });
        }
        Ok(batch)
    }

    /// Read current versions for explicit recovery without relaxing the checks used for writes.
    pub(crate) fn review_current(&self, w: &Workspace, session: &str) -> Vec<ReviewedQuestion> {
        self.entries
            .iter()
            .map(|entry| {
                let (status, version) = match records::read(w, &entry.path) {
                    Ok(doc) => {
                        let status = if doc.hash == entry.after
                            || (doc.metadata["withdrawal_reason"]
                                == super::force_withdrawal::REASON
                                && withdrawn(&doc))
                        {
                            ReviewStatus::Withdrawn
                        } else if withdrawn(&doc)
                            && doc.metadata["session_id"] == session
                            && doc.metadata["withdrawal_reason"] == self.kind.reason()
                            && doc.metadata["withdrawal_operation_id"]
                                == entry.operation_id.as_deref().unwrap_or(&self.id)
                        {
                            ReviewStatus::EditedAfterWithdrawal
                        } else if doc.metadata["workflow_status"] == "open"
                            || can_withdraw(&doc, session, true)
                        {
                            ReviewStatus::Open
                        } else {
                            ReviewStatus::Changed
                        };
                        (status, Some(doc.hash))
                    }
                    Err(_) => (ReviewStatus::Unavailable, None),
                };
                ReviewedQuestion {
                    path: entry.path.clone(),
                    status,
                    version,
                }
            })
            .collect()
    }

    fn note(&self, doc: &Document, session: &str) -> Result<String> {
        withdrawal_note(
            doc,
            session,
            self.kind.reason(),
            &self.confirmed_at,
            &self.id,
        )
    }

    pub(crate) fn progress(&self, w: &Workspace, session: &str) -> Progress {
        let mut progress = Progress::default();
        for entry in &self.entries {
            match records::read(w, &entry.path) {
                Ok(doc) if doc.hash == entry.after => progress.withdrawn.push(entry.path.clone()),
                Ok(doc) => {
                    if can_withdraw(&doc, session, true)
                        || doc.metadata["workflow_status"] == "open"
                    {
                        progress.open.push(entry.path.clone());
                    }
                    if doc.hash != entry.before {
                        progress.changed.push(entry.path.clone());
                    }
                }
                Err(_) => progress.changed.push(entry.path.clone()),
            }
        }
        progress
    }

    pub(crate) fn require_complete(&self, w: &Workspace, session: &str) -> Result<Progress> {
        let progress = self.progress(w, session);
        ensure!(
            progress.withdrawn.len() == self.entries.len(),
            "Withdrawal is incomplete. Reopen the operation to review it.\n{progress}"
        );
        Ok(progress)
    }

    fn apply_entry(&self, w: &Workspace, session: &str, entry: &Entry) -> Result<()> {
        let doc = records::read(w, &entry.path)?;
        if doc.hash == entry.after {
            return Ok(());
        }
        ensure!(
            doc.hash == entry.before,
            "Question changed after confirmation"
        );
        let note = self.note(&doc, session)?;
        ensure!(
            hash(note.as_bytes()) == entry.after,
            "Prepared withdrawal version changed"
        );
        write_version(w, &doc, &note)
    }

    pub(crate) fn apply(&self, w: &Workspace, session: &str) -> Result<Progress> {
        let progress = self.progress(w, session);
        ensure!(
            progress.changed.is_empty(),
            "Questions changed after confirmation. Reopen the operation to review them.\n{progress}"
        );
        for entry in &self.entries {
            self.apply_entry(w, session, entry).with_context(|| {
                format!(
                    "Could not withdraw {}. Reopen the operation to review or retry it.\n{}",
                    entry.path,
                    self.progress(w, session)
                )
            })?;
        }
        self.require_complete(w, session)
    }
}
