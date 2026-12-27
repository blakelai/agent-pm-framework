use crate::{
    clarification::{
        self,
        withdrawal::{Batch, Kind, Progress},
    },
    records::Records,
    runtime::{Session, Status},
    store::{Store, history::SessionExport},
    workspace::{Document, Workspace, WorkspaceLock, hash},
};
use anyhow::{Context, Result, ensure};
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub(crate) id: String,
    digest: String,
    pub(crate) questions: Vec<(String, String)>,
    pub(crate) pending_answer: bool,
    pub(crate) progress: Option<Progress>,
}

fn checked_session(export: &SessionExport) -> Result<Session> {
    let payload: serde_json::Value = serde_json::from_str(&export.payload)?;
    ensure!(
        payload["audit_hold"] != true && payload["retention_hold"] != true,
        msg!(session_delete.this_session_is_on_hold)
    );
    let session: Session = serde_json::from_value(payload)?;
    ensure!(
        session.id == export.id,
        msg!(session_delete.saved_session_identity_mismatch)
    );
    ensure!(
        session.status != Status::NeedsReconciliation
            && export.calls.iter().all(|call| {
                matches!(call.status.as_str(), "completed" | "reconciled") && call.result.is_some()
            }),
        msg!(session_delete.reconcile_the_uncertain_tool_outcome_before)
    );
    ensure!(
        !session
            .pending_withdrawal
            .as_ref()
            .is_some_and(|batch| matches!(batch.kind, Kind::Round { .. })),
        msg!(session_delete.a_clarification_withdrawal_is_pending_resume)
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
                format!(
                    msg!(fmt session_delete.repair_the_question_state_before_deleting),
                    doc.path
                )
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
    pub fn open(workspace: &Workspace, store: &Store, id: &str) -> Result<Self> {
        let export = store.export_active_session(id)?;
        let session = checked_session(&export)?;
        Ok(Self {
            id: id.into(),
            digest: export.archive_sha256()?,
            pending_answer: session.has_pending_round_answer(),
            progress: session
                .pending_withdrawal
                .as_ref()
                .map(|batch| batch.progress(workspace, id)),
            questions: pending_questions(workspace, &session)?
                .into_iter()
                .map(|d| (d.path, d.hash))
                .collect(),
        })
    }

    /// Bind command-line confirmation to the reviewed session, ledger and question versions.
    pub fn review_sha256(&self) -> Result<String> {
        let progress = self
            .progress
            .as_ref()
            .map(|p| (&p.withdrawn, &p.open, &p.changed));
        Ok(hash(&serde_json::to_vec(&(
            "pm-agent-session-deletion-v1",
            &self.digest,
            &self.questions,
            progress,
        ))?))
    }

    fn reviewed_questions(
        &self,
        workspace: &Workspace,
        session: &Session,
    ) -> Result<Vec<Document>> {
        let docs = pending_questions(workspace, session)?;
        ensure!(
            docs.iter()
                .map(|d| (&d.path, &d.hash))
                .eq(self.questions.iter().map(|(path, hash)| (path, hash))),
            msg!(session_delete.pending_questions_changed_reopen_the_deletion)
        );
        Ok(docs)
    }

    pub fn apply(
        &self,
        workspace: &Workspace,
        store: &Store,
        lock: &WorkspaceLock,
    ) -> Result<usize> {
        lock.verify(workspace)?;
        let export = store.export_active_session(&self.id)?;
        ensure!(
            export.archive_sha256()? == self.digest,
            msg!(session_delete.session_changed_reopen_the_deletion_review)
        );
        let mut session = checked_session(&export)?;
        let mut docs = self.reviewed_questions(workspace, &session)?;
        // Answer recovery saves the session and must finish before taking the deletion store lock.
        if session.has_pending_round_answer() {
            session
                .reconcile_answer_before_deletion(workspace, store)
                .context(msg!(session_delete.could_not_recover_the_pending_answer))?;
            docs = self.reviewed_questions(workspace, &session)?;
        }

        let batch = match (&session.pending_withdrawal, &self.progress) {
            (Some(saved), Some(progress))
                if progress.changed.is_empty()
                    && progress.open.iter().eq(docs.iter().map(|d| &d.path)) =>
            {
                saved.clone()
            }
            (previous, _) => {
                let batch = Batch::reviewed(
                    workspace,
                    &self.id,
                    Kind::DeleteSession,
                    docs,
                    previous.as_ref(),
                )?;
                session.pending_withdrawal = Some(batch.clone());
                store
                    .save(&session.id, &session)
                    .context(msg!(session_delete.could_not_record_the_reviewed_deletion))?;
                batch
            }
        };
        let digest = store.export_active_session(&self.id)?.archive_sha256()?;
        let progress = batch
            .apply(workspace, &self.id)
            .context(msg!(session_delete.the_session_is_still_saved_reopen))?;
        store
            .delete_reviewed_session(&self.id, &digest, |export| {
                let session = checked_session(export)?;
                ensure!(
                    !session.has_pending_round_answer(),
                    msg!(session_delete.a_pending_answer_still_needs_recovery)
                );
                batch.require_complete(workspace, &self.id)?;
                let open = pending_questions(workspace, &session)?;
                ensure!(
                    open.is_empty(),
                    format!(
                        msg!(fmt session_delete.review_newly_open_questions_before_deleting),
                        open.iter()
                            .map(|d| d.path.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                );
                Ok(())
            })
            .with_context(|| {
                format!(
                    msg!(fmt session_delete.could_not_finish_deleting_the_session),
                    batch.progress(workspace, &self.id)
                )
            })?;
        Ok(progress.withdrawn.len())
    }
}

impl fmt::Display for Review {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            msg!(fmt session_delete.delete_saved_session_and_its_tool),
            self.id
        )?;
        if self.pending_answer {
            writeln!(
                f,
                msg!(session_delete.recover_the_pending_answer_before_deletion)
            )?;
        }
        if let Some(progress) = &self.progress {
            write!(f, "{progress}")?;
        }
        writeln!(
            f,
            msg!(fmt session_delete.open_questions_to_withdraw),
            self.questions.len()
        )?;
        for (path, _) in &self.questions {
            writeln!(f, "  {path}")?;
        }
        Ok(())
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
        let lock = WorkspaceLock::acquire(&w).unwrap();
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
        assert!(stale.apply(&w, &store, &lock).is_err());
        assert_eq!(
            crate::records::read(&w, &pending).unwrap().metadata["workflow_status"],
            "open"
        );

        let review = Review::open(&w, &store, &session.id).unwrap();
        assert_eq!(review.questions.len(), 2);
        assert_eq!(review.apply(&w, &store, &lock).unwrap(), 2);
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
            assert_eq!(
                doc.metadata["withdrawal_reason"],
                "session_deletion_requested"
            );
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

    #[test]
    fn deletion_recovers_interrupted_answers_before_discarding_their_receipts() {
        for (linked, changed, moved, force_withdrawn) in [
            (false, false, false, false),
            (true, false, false, false),
            (false, true, false, false),
            (true, true, false, false),
            (true, false, true, false),
            (true, false, false, true),
            (true, true, false, true),
            (false, false, false, true),
        ] {
            let (_dir, w) = fixture();
            let lock = WorkspaceLock::acquire(&w).unwrap();
            let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let cfg = config("http://127.0.0.1:9".into(), Protocol::ChatCompletions);
            let mut session = Session::new(&cfg, "workflow").unwrap();
            let question = ask(&w, "Q-ANSWER", &session.id);
            session.status = Status::WaitingClarification;
            session.questions.push(crate::runtime::Question {
                path: question.clone(),
                question: "Q-ANSWER".into(),
                answer: None,
                resolved: false,
                withdrawn: false,
            });
            let source = "01_Sources/Assets/USER-interrupted.md";
            let answer = "Answer captured before the interruption";
            let original = crate::records::read(&w, &question).unwrap();
            let published =
                clarification::prepare_answer_note(&w, &original, &session.id, source, answer)
                    .unwrap();
            let mut payload = serde_json::to_value(&session).unwrap();
            payload["pending_round_answer"] = json!({
                "path":question, "source":source, "answer_hash":crate::workspace::hash(answer.as_bytes()),
                "published_hash":crate::workspace::hash(published.as_bytes())
            });
            store.save(&session.id, &payload).unwrap();
            let file = w.path(source).unwrap();
            atomic_write(&file, answer.as_bytes()).unwrap();
            if linked {
                clarification::write_version(&w, &original, &published).unwrap();
            }
            if force_withdrawn {
                clarification::force_withdrawal::Review::open(&w, &question)
                    .unwrap()
                    .apply(&w, &lock)
                    .unwrap();
            }
            let question = if moved {
                let moved_question = "07_Decisions/Q-MOVED.md";
                std::fs::rename(w.path(&question).unwrap(), w.path(moved_question).unwrap())
                    .unwrap();
                moved_question.into()
            } else {
                question
            };
            if changed {
                atomic_write(&file, b"The asset was edited").unwrap();
            }
            let review = Review::open(&w, &store, &session.id).unwrap();
            assert!(review.pending_answer);
            assert!(file.is_file());
            let result = review.apply(&w, &store, &lock);
            let doc = crate::records::read(&w, &question).unwrap();
            if changed || moved {
                assert!(result.is_err());
                assert!(
                    store
                        .load::<Session>(&session.id)
                        .unwrap()
                        .has_pending_round_answer()
                );
                assert_eq!(
                    w.read(source).unwrap(),
                    if changed {
                        "The asset was edited"
                    } else {
                        answer
                    }
                );
                assert_eq!(
                    doc.metadata["workflow_status"],
                    if force_withdrawn { "withdrawn" } else { "open" }
                );
            } else {
                assert_eq!(result.unwrap(), usize::from(!force_withdrawn));
                assert!(store.sessions().unwrap().is_empty());
                assert!(clarification::withdrawn(&doc));
                if linked {
                    assert_eq!(clarification::answer(&w, &doc).unwrap(), answer);
                } else {
                    assert!(!file.exists());
                    assert!(doc.metadata["answer_path"].is_null());
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn deletion_reports_partial_withdrawal_and_retries_without_rewriting_completed_notes() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let (_dir, w) = fixture();
        let lock = WorkspaceLock::acquire(&w).unwrap();
        let db = w.path(".pm-agent/runtime.sqlite3").unwrap();
        let store = Store::open(&db).unwrap();
        let cfg = config("http://127.0.0.1:9".into(), Protocol::ChatCompletions);
        let session = Session::new(&cfg, "workflow").unwrap();
        store.save(&session.id, &session).unwrap();
        let first = ask(&w, "Q-FIRST", &session.id);
        let second = ask(&w, "Q-SECOND", &session.id);
        let locked = w.path("07_Decisions/locked").unwrap();
        fs::create_dir(&locked).unwrap();
        fs::rename(w.path(&second).unwrap(), locked.join("Q-SECOND.md")).unwrap();
        let second = "07_Decisions/locked/Q-SECOND.md";
        let review = Review::open(&w, &store, &session.id).unwrap();
        let writable = fs::metadata(&locked).unwrap().permissions();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        let result = review.apply(&w, &store, &lock);
        fs::set_permissions(&locked, writable).unwrap();
        let error = format!("{:#}", result.unwrap_err());
        assert!(error.contains(&format!("Withdrawn — {first}")));
        assert!(error.contains(&format!("Still open in this batch — {second}")));
        let first_bytes = w.read(&first).unwrap();
        let doc = crate::records::read(&w, &first).unwrap();
        assert_eq!(
            doc.metadata["withdrawal_reason"],
            "session_deletion_requested"
        );
        let blocked = clarification::blockers(&w, "04_Requirements/BRD.md", None, &[]).unwrap();
        assert_eq!(
            blocked.iter().map(|b| b.path.as_str()).collect::<Vec<_>>(),
            [second]
        );
        drop(store);

        let store = Store::open(&db).unwrap();
        let retry = Review::open(&w, &store, &session.id).unwrap();
        assert_eq!(retry.progress.as_ref().unwrap().withdrawn, [first.as_str()]);
        assert_eq!(retry.progress.as_ref().unwrap().open, [second]);
        let changed = format!("{}\nEdited during recovery.\n", w.read(second).unwrap());
        atomic_write(&w.path(second).unwrap(), changed.as_bytes()).unwrap();
        assert!(retry.apply(&w, &store, &lock).is_err());
        assert_eq!(w.read(second).unwrap(), changed);
        let retry = Review::open(&w, &store, &session.id).unwrap();
        assert_eq!(retry.progress.as_ref().unwrap().changed, [second]);
        assert_eq!(retry.apply(&w, &store, &lock).unwrap(), 2);
        assert_eq!(w.read(&first).unwrap(), first_bytes);
        assert!(store.sessions().unwrap().is_empty());
        assert!(!clarification::has_open(&w).unwrap());
    }
}
