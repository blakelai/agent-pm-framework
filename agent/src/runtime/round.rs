//! Keep a durable receipt for the question being written. The question's source
//! locator identifies the commit even if the process stops before saving Chat history.
use super::*;
use crate::{
    records::{self, Records},
    workspace::Document,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PendingAnswer {
    path: String,
    source: String,
    answer_hash: String,
    // Present on the last actual answer, including when no questions were deferred.
    finish: Option<Vec<String>>,
}

fn finish_round(s: &mut Session, deferred: &[String]) -> Result<()> {
    if !deferred.is_empty() {
        s.history.push(json!({"role":"user","content":format!("[Application control: The user deferred these questions: {}. Keep dependent work pending and proceed only with supported work.]", serde_json::to_string(deferred)?)}));
    }
    s.saved_round_answers.clear();
    s.status = Status::Ready;
    s.error = None;
    Ok(())
}

impl Session {
    pub(crate) fn reconcile_round_answer(&mut self, w: &Workspace, store: &Store) -> Result<bool> {
        let Some(pending) = &self.pending_round_answer else {
            return Ok(false);
        };
        ensure!(
            clarification::is_captured_input(&pending.source),
            "Invalid pending answer source"
        );
        ensure!(
            self.questions.iter().any(|q| q.path == pending.path),
            "Pending receipt belongs to an unknown question"
        );
        let recorded = w.path(&pending.path)?.try_exists()?
            && records::read(w, &pending.path)?.metadata["answer_path"] == pending.source;
        let mut next = self.clone();
        if recorded {
            let answer = w.read(&pending.source)?;
            ensure!(
                hash(answer.as_bytes()) == pending.answer_hash,
                "Recorded answer source changed: {}",
                pending.source
            );
            let context = RewindContext::capture(&next);
            let q = next
                .questions
                .iter_mut()
                .find(|q| q.path == pending.path)
                .context("Missing question for the recorded answer")?;
            q.answer = Some(answer.clone());
            next.rewind_contexts.insert(next.history.len(), context);
            next.history.push(crate::chat_images::message(
                format!(
                    "{answer}\n\n[Application source locator: {}; SHA256: {}; answer target: {}]",
                    pending.source, pending.answer_hash, pending.path
                ),
                &[],
            ));
            next.saved_round_answers.push(pending.path.clone());
            if let Some(deferred) = &pending.finish {
                finish_round(&mut next, deferred)?;
            }
        } else {
            // A captured source without a question receipt has not been submitted.
            let file = w.path(&pending.source)?;
            if file.try_exists()? {
                ensure!(
                    hash(w.read(&pending.source)?.as_bytes()) == pending.answer_hash,
                    "Unlinked answer asset changed: {}",
                    pending.source
                );
                std::fs::remove_file(file)?;
            }
        }
        next.pending_round_answer = None;
        store.save(&next.id, &next)?;
        *self = next;
        Ok(recorded)
    }
}

impl Runtime {
    pub(crate) fn submit_round(&self, s: &mut Session, replies: &[RoundReply]) -> Result<()> {
        self.refresh_questions(s)?;
        self.check_provider(s)?;
        let plan = self.prepare_round(s, replies)?;
        self.apply_round(s, plan)
    }

    fn prepare_round<'a>(
        &self,
        s: &Session,
        replies: &'a [RoundReply],
    ) -> Result<Vec<(&'a RoundReply, Document)>> {
        ensure!(
            s.status == Status::WaitingClarification && s.pending.is_empty(),
            "This clarification round has changed"
        );
        ensure!(
            !replies.is_empty()
                && s.round_questions()
                    .map(|q| &q.path)
                    .eq(replies.iter().map(|r| &r.path)),
            "Question list changed. Press F12 to review the current round."
        );
        let records = Records::load(&self.workspace)?;
        replies
            .iter()
            .map(|reply| {
                let d = records::read(&self.workspace, &reply.path)?;
                ensure!(
                    d.hash == reply.hash,
                    "Question changed: {}. Press F12 to review it.",
                    d.path
                );
                clarification::validate_recipient(&records, &d, &s.id)
                    .with_context(|| format!("Cannot submit {}", d.path))?;
                ensure!(
                    reply
                        .answer
                        .as_ref()
                        .is_none_or(|a| a.len() as u64 <= crate::workspace::MAX_FILE),
                    "Answer for {} exceeds the source file size limit",
                    d.path
                );
                ensure!(
                    reply.answer.as_ref().is_none_or(|a| !a.trim().is_empty()),
                    "An empty answer must be explicitly deferred"
                );
                Ok((reply, d))
            })
            .collect()
    }

    fn apply_round(&self, s: &mut Session, plan: Vec<(&RoundReply, Document)>) -> Result<()> {
        let deferred = plan
            .iter()
            .map(|(r, _)| r)
            .filter(|r| r.answer.is_none())
            .map(|r| r.path.clone())
            .collect::<Vec<_>>();
        let mut answers = plan
            .into_iter()
            .filter_map(|(r, d)| r.answer.as_ref().map(|a| (a, d)))
            .peekable();
        if answers.peek().is_none() {
            let mut next = s.clone();
            finish_round(&mut next, &deferred)?;
            self.save(&next)?;
            *s = next;
        }
        while let Some((answer, d)) = answers.next() {
            let path = d.path.clone();
            let source = format!("01_Sources/Assets/USER-{}.md", uuid::Uuid::new_v4());
            let prior = if s.saved_round_answers.is_empty() {
                "none".to_owned()
            } else {
                s.saved_round_answers.join(", ")
            };
            s.pending_round_answer = Some(PendingAnswer {
                path: path.clone(),
                source: source.clone(),
                answer_hash: hash(answer.as_bytes()),
                finish: answers.peek().is_none().then(|| deferred.clone()),
            });
            self.save(s).with_context(|| {
                format!("Could not start recording {path}. Answers already saved: {prior}.")
            })?;
            let write = (|| {
                crate::workspace::atomic_create(&self.workspace.path(&source)?, answer.as_bytes())?;
                clarification::write_answer(&self.workspace, d, &s.id, &source, answer)
            })();
            let recorded = s.reconcile_round_answer(&self.workspace, &self.store)
                .with_context(|| {
                    let state = if write.is_ok() { "Question receipt written" } else { "Write interrupted" };
                    format!("{state} for {path}. Earlier answers saved: {prior}. Press F12 to reconcile the receipt.")
                })?;
            write.with_context(||format!("Could not save {path}. Answers already saved: {prior}. Press F12 to review remaining questions."))?;
            ensure!(
                recorded,
                "Receipt for {path} changed during submission. Earlier answers saved: {prior}. Press F12 to review remaining questions."
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_contract::{config, fixture};

    async fn round_fixture() -> (tempfile::TempDir, Runtime, Session, Vec<RoundReply>) {
        let (dir, w) = fixture();
        let cfg = config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let mut s = Session::new(&cfg, "workflow").unwrap();
        let rt = Runtime::open(w.clone(), cfg).await.unwrap();
        atomic_write(
            &w.path("04_Requirements/SCOPE.md").unwrap(),
            note(
                json!({"type":"requirement","id":"REQ-SCOPE","title":"Approval"}),
                "# Approval",
            )
            .unwrap()
            .as_bytes(),
        )
        .unwrap();
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        rt.ask(&mut s,&json!({"question":"Who signs?","body":"Owner missing","related":[{"question":"When?","body":"Deadline missing","blocking_scope":"records","affected_ids":["REQ-SCOPE"]}]}),&tx).unwrap();
        let replies = s
            .round_questions()
            .map(|q| RoundReply {
                path: q.path.clone(),
                hash: records::read(&w, &q.path).unwrap().hash,
                answer: Some(format!("Answer for {}", q.question)),
            })
            .collect();
        (dir, rt, s, replies)
    }

    #[tokio::test]
    async fn invalid_second_scope_fails_before_creating_any_answer_sources() {
        let (_dir, rt, mut s, replies) = round_fixture().await;
        let files = || {
            std::fs::read_dir(rt.workspace.path("01_Sources/Assets").unwrap())
                .unwrap()
                .count()
        };
        let before = files();
        std::fs::remove_file(rt.workspace.path("04_Requirements/SCOPE.md").unwrap()).unwrap();
        let err = rt.submit_round(&mut s, &replies).unwrap_err();
        assert!(format!("{err:#}").contains("Missing scoped record REQ-SCOPE"));
        assert_eq!(before, files());
        assert!(s.history.is_empty());
        assert!(s.pending_round_answer.is_none());
        assert_eq!(
            records::read(&rt.workspace, &replies[0].path).unwrap().hash,
            replies[0].hash
        );
    }

    #[tokio::test]
    async fn edit_after_preflight_keeps_first_receipt_and_resumes_only_the_remaining_answer() {
        for legacy in [false, true] {
            let (_dir, rt, mut s, mut replies) = round_fixture().await;
            let w = &rt.workspace;
            let second = &mut replies[1];
            if legacy {
                atomic_write(
                    &w.path(&second.path).unwrap(),
                    note(
                        json!({"type":"question","id":"QUESTION-OLD","title":"When?"}),
                        "# Deadline",
                    )
                    .unwrap()
                    .as_bytes(),
                )
                .unwrap();
                second.hash = records::read(w, &second.path).unwrap().hash;
            }
            let docs = rt.prepare_round(&s, &replies).unwrap();
            let changed = format!(
                "{}\nUpdated by the user.\n",
                w.read(&replies[1].path).unwrap()
            );
            atomic_write(&w.path(&replies[1].path).unwrap(), changed.as_bytes()).unwrap();
            let err = rt.apply_round(&mut s, docs).unwrap_err();
            let error = format!("{err:#}");
            assert!(error.contains(&replies[0].path) && error.contains(&replies[1].path));
            assert_eq!(w.read(&replies[1].path).unwrap(), changed);
            let first = records::read(w, &replies[0].path).unwrap();
            let first_source = clarification::answer(w, &first).unwrap();
            let mut resumed: Session = rt.store.load(&s.id).unwrap();
            assert_eq!(
                resumed
                    .round_questions()
                    .map(|q| &q.path)
                    .collect::<Vec<_>>(),
                [&replies[1].path]
            );
            let first_history = resumed.history.clone();
            assert_eq!(first_history.len(), 1);
            replies[1].hash = hash(changed.as_bytes());
            rt.submit_round(&mut resumed, &replies[1..]).unwrap();
            assert_eq!(resumed.status, Status::Ready);
            assert_eq!(resumed.history.len(), 2);
            assert_eq!(resumed.history[0], first_history[0]);
            assert_eq!(records::read(w, &replies[0].path).unwrap().hash, first.hash);
            assert_eq!(clarification::answer(w, &first).unwrap(), first_source);
        }
    }

    #[tokio::test]
    async fn recovery_before_publishing_discards_only_the_unlinked_source() {
        let (_dir, rt, mut s, replies) = round_fixture().await;
        let source = "01_Sources/Assets/USER-test-unlinked.md";
        let answer = "Uncommitted answer";
        s.pending_round_answer = Some(PendingAnswer {
            path: replies[0].path.clone(),
            source: source.into(),
            answer_hash: hash(answer.as_bytes()),
            finish: None,
        });
        rt.save(&s).unwrap();
        atomic_write(&rt.workspace.path(source).unwrap(), answer.as_bytes()).unwrap();
        let mut resumed: Session = rt.store.load(&s.id).unwrap();
        assert!(
            !resumed
                .reconcile_round_answer(&rt.workspace, &rt.store)
                .unwrap()
        );
        assert!(!rt.workspace.path(source).unwrap().exists());
        assert!(resumed.history.is_empty() && resumed.pending_round_answer.is_none());
        assert_eq!(resumed.round_questions().count(), 2);
        rt.submit_round(&mut resumed, &replies).unwrap();
        assert_eq!(resumed.history.len(), 2);
    }

    #[tokio::test]
    async fn recovery_after_publishing_the_note_finishes_the_last_answer_once() {
        let (_dir, rt, mut s, replies) = round_fixture().await;
        let r = &replies[0];
        let source = "01_Sources/Assets/USER-test-recovery.md";
        let answer = r.answer.as_deref().unwrap();
        s.pending_round_answer = Some(PendingAnswer {
            path: r.path.clone(),
            source: source.into(),
            answer_hash: hash(answer.as_bytes()),
            finish: Some(vec![replies[1].path.clone()]),
        });
        rt.save(&s).unwrap();
        atomic_write(&rt.workspace.path(source).unwrap(), answer.as_bytes()).unwrap();
        clarification::write_answer(
            &rt.workspace,
            records::read(&rt.workspace, &r.path).unwrap(),
            &s.id,
            source,
            answer,
        )
        .unwrap();
        for _ in 0..2 {
            let mut resumed: Session = rt.store.load(&s.id).unwrap();
            resumed
                .reconcile_round_answer(&rt.workspace, &rt.store)
                .unwrap();
            assert_eq!(resumed.status, Status::Ready);
            assert_eq!(resumed.history.len(), 2);
            assert_eq!(resumed.questions[0].answer.as_deref(), Some(answer));
            assert!(resumed.questions[1].answer.is_none());
        }
    }
}
