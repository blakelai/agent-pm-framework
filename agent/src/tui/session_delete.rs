use crate::{
    clarification,
    records::Records,
    runtime::{Session, Status},
    store::{Store, history::SessionExport},
    workspace::{Document, Workspace},
};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub(super) id: String,
    digest: String,
    pub(super) questions: Vec<(String, String)>,
}

fn checked_session(export: &SessionExport) -> Result<Session> {
    let payload: serde_json::Value = serde_json::from_str(&export.payload)?;
    ensure!(
        payload["audit_hold"] != true && payload["retention_hold"] != true,
        "This session is on hold"
    );
    let session: Session = serde_json::from_value(payload)?;
    ensure!(session.id == export.id, "Saved session identity mismatch");
    ensure!(
        session.status != Status::NeedsReconciliation
            && export.calls.iter().all(|call| {
                matches!(call.status.as_str(), "completed" | "reconciled") && call.result.is_some()
            }),
        "Reconcile the uncertain tool outcome before deleting this session"
    );
    Ok(session)
}

fn pending_questions(workspace: &Workspace, session: &Session) -> Result<Vec<Document>> {
    // Find questions published before the session was saved as well as old, ownerless notes.
    let records = Records::load(workspace)?;
    let mut docs = Vec::new();
    for doc in records.active.iter().filter(|d| d.kind == "question") {
        if clarification::can_withdraw(
            doc,
            &session.id,
            session
                .questions
                .iter()
                .any(|q| q.is_pending() && q.path == doc.path),
        ) {
            docs.push(doc.clone());
        } else if doc.metadata["session_id"] == session.id
            && doc.metadata.get("clarification_schema").is_some()
        {
            ensure!(
                clarification::cleared(&records, doc),
                "Repair the question state before deleting its session: {}",
                doc.path
            );
        }
    }
    for question in session.questions.iter().filter(|q| q.is_pending()) {
        if records.active.iter().any(|doc| doc.path == question.path)
            || !workspace.path(&question.path)?.try_exists()?
        {
            continue;
        }
        let doc = crate::records::read(workspace, &question.path)?;
        if clarification::can_withdraw(&doc, &session.id, true) {
            docs.push(doc);
        }
    }
    docs.sort_unstable_by(|left, right| left.path.cmp(&right.path));
    Ok(docs)
}

impl Review {
    pub(super) fn open(workspace: &Workspace, store: &Store, id: &str) -> Result<Self> {
        let export = store.export_active_session(id)?;
        let session = checked_session(&export)?;
        Ok(Self {
            id: id.into(),
            digest: export.archive_sha256()?,
            questions: pending_questions(workspace, &session)?
                .into_iter()
                .map(|d| (d.path, d.hash))
                .collect(),
        })
    }

    pub(super) fn apply(&self, workspace: &Workspace, store: &Store) -> Result<()> {
        store.delete_reviewed_session(&self.id, &self.digest, |export| {
            let docs = pending_questions(workspace, &checked_session(export)?)?;
            ensure!(docs.iter().map(|d| (&d.path, &d.hash)).eq(self.questions.iter().map(|(path, hash)| (path, hash))),
                "Pending questions changed. Reopen the deletion review.");
            for doc in &docs {
                clarification::withdraw(workspace, doc, &self.id, "session_deleted")
                    .with_context(|| format!("Could not withdraw {}. The session is still saved. Reopen deletion to review remaining questions.", doc.path))?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::Protocol,
        session_contract::{config, fixture},
        workspace::{atomic_write, note},
    };
    use serde_json::json;

    fn ask(w: &Workspace, id: &str, owner: &str) -> String {
        let path = format!("07_Decisions/{id}.md");
        let meta = clarification::ask_metadata(w, &json!({"question":id}), id, owner).unwrap();
        atomic_write(
            &w.path(&path).unwrap(),
            note(meta, "# Question").unwrap().as_bytes(),
        )
        .unwrap();
        path
    }

    #[test]
    fn reviewed_deletion_preserves_evidence_and_never_leaves_an_open_owned_question() {
        let (_dir, w) = fixture();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let cfg = config("http://127.0.0.1:9".into(), Protocol::ChatCompletions);
        let session = Session::new(&cfg, "workflow").unwrap();
        store.save(&session.id, &session).unwrap();
        let pending = ask(&w, "Q-PENDING", &session.id);
        let other = Session::new(&cfg, "workflow").unwrap();
        let unrelated = ask(&w, "Q-OTHER", &other.id);
        let resolved = ask(&w, "Q-RESOLVED", &session.id);
        let source = "01_Sources/Assets/USER-confirmed.md";
        atomic_write(&w.path(source).unwrap(), b"Actual answer").unwrap();
        clarification::record_answer(&w, &resolved, &session.id, source).unwrap();
        clarification::resolve(
            &w,
            &resolved,
            &session.id,
            "The user supplied the requested value",
        )
        .unwrap();
        let saved_answer = w.read(&resolved).unwrap();

        store.begin_call(&session.id, "tool", "pm", "{}").unwrap();
        assert!(Review::open(&w, &store, &session.id).is_err());
        store
            .finish_call(&session.id, "tool", "reconciled", "actual outcome")
            .unwrap();
        let stale = Review::open(&w, &store, &session.id).unwrap();
        let another_pending = ask(&w, "Q-NEW", &session.id);
        assert!(stale.apply(&w, &store).is_err());
        assert_eq!(
            crate::records::read(&w, &pending).unwrap().metadata["workflow_status"],
            "open"
        );

        let interrupted = Review::open(&w, &store, &session.id).unwrap();
        assert_eq!(interrupted.questions.len(), 2);
        let result = store.delete_reviewed_session(&session.id, &interrupted.digest, |_| {
            let doc = crate::records::read(&w, &pending)?;
            clarification::withdraw(&w, &doc, &session.id, "session_deleted")?;
            anyhow::bail!("Simulated interruption before the session commit")
        });
        assert!(result.is_err());
        assert_eq!(store.sessions().unwrap().len(), 1);
        let review = Review::open(&w, &store, &session.id).unwrap();
        assert_eq!(review.questions.len(), 1);
        review.apply(&w, &store).unwrap();
        assert!(store.sessions().unwrap().is_empty());
        assert!(store.calls(&session.id).unwrap().is_empty());
        let mut waiting = other;
        waiting.status = Status::WaitingClarification;
        waiting.blocked_questions = vec![pending.clone(), another_pending.clone()];
        waiting.refresh_questions(&w).unwrap();
        assert!(waiting.blocked_questions.is_empty());
        assert_eq!(waiting.status, Status::Ready);

        for path in [pending, another_pending] {
            let doc = crate::records::read(&w, &path).unwrap();
            assert!(clarification::withdrawn(&doc));
            assert_eq!(doc.metadata["withdrawal_reason"], "session_deleted");
        }
        assert_eq!(w.read(&resolved).unwrap(), saved_answer);
        assert_eq!(w.read(source).unwrap(), "Actual answer");
        assert_eq!(
            crate::records::read(&w, &unrelated).unwrap().metadata["workflow_status"],
            "open"
        );
        let blocked = clarification::blockers(&w, "04_Requirements/BRD.md", None, &[]).unwrap();
        assert_eq!(
            blocked.iter().map(|b| b.path.as_str()).collect::<Vec<_>>(),
            [unrelated]
        );
    }
}
