//! A persisted withdrawal plan with deterministic before and after versions for every note.
use super::{can_withdraw, withdrawal_note, write_version};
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
            batch.entries.extend(
                previous
                    .entries
                    .iter()
                    .filter(|entry| {
                        records::read(w, &entry.path).is_ok_and(|doc| doc.hash == entry.after)
                    })
                    .cloned(),
            );
        }
        for doc in docs {
            let note = batch.note(&doc, session)?;
            batch.entries.push(Entry {
                path: doc.path,
                before: doc.hash,
                after: hash(note.as_bytes()),
            });
        }
        Ok(batch)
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
