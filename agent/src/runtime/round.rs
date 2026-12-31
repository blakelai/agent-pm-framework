//! Keep a durable receipt for the question being written. The question's source
//! locator identifies the commit even if the process stops before saving Chat history.
use super::*;
use crate::{
    clarification::{
        force_withdrawal,
        withdrawal::{Batch, Kind, Progress, ReviewedQuestion},
    },
    records::{self, Records},
    workspace::Document,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct AnswerReceipt {
    pub(super) path: String,
    source: String,
    answer_hash: String,
    // Older in-flight submissions did not pin the published question bytes.
    #[serde(default)]
    published_hash: Option<String>,
}

impl AnswerReceipt {
    pub(super) fn verified_answer(
        &self,
        w: &Workspace,
        d: &Document,
        session: &str,
    ) -> Result<String> {
        ensure!(
            d.kind == "question"
                && d.path == self.path
                && d.metadata["answer_path"] == self.source
                && clarification::is_captured_input(&self.source)
                && d.metadata["answer_source"] == format!("local-user/session/{session}"),
            "Answer receipt no longer belongs to this question and session"
        );
        ensure!(
            self.published_hash.as_ref().is_none_or(|h| h == &d.hash),
            "Answered question version changed"
        );
        let answer = if d.metadata.get("clarification_schema").is_some() {
            clarification::answer(w, d)?
        } else {
            ensure!(
                self.published_hash.is_some(),
                "Legacy answer has no pinned question version"
            );
            w.read(&self.source)?
        };
        ensure!(
            hash(answer.as_bytes()) == self.answer_hash,
            "Recorded answer source changed"
        );
        Ok(answer)
    }

    fn recover_linked_answer(
        &self,
        w: &Workspace,
        doc: &Document,
        session: &str,
        linked: bool,
        strict: bool,
    ) -> Result<Option<String>> {
        let forced = force_withdrawal::is_forced(doc);
        if forced && let Some(expected) = &self.published_hash {
            let (snapshot, _) = force_withdrawal::snapshot_location(&self.path, expected)?;
            let matching_locator = doc.metadata["withdrawal_backup_path"] == snapshot;
            // A matching locator may identify a published answer whose live link was edited.
            // Keep its receipt and source out of the unlinked-answer cleanup.
            if linked || matching_locator {
                ensure!(
                    linked,
                    "The withdrawn question no longer links to the pending answer"
                );
                ensure!(
                    matching_locator,
                    "The withdrawal snapshot does not match the published question version"
                );
                let original = w
                    .read(&snapshot)
                    .with_context(|| format!("Cannot read withdrawal snapshot {snapshot}"))?;
                let original = records::parse_document(&self.path, &original)?;
                return self.verified_answer(w, &original, session).map(Some);
            }
        }
        if !linked {
            return Ok(None);
        }
        let checked = self.verified_answer(w, doc, session);
        if strict || forced {
            checked.map(Some)
        } else {
            Ok(checked.ok())
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PendingAnswer {
    #[serde(flatten)]
    receipt: AnswerReceipt,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reuses_source: bool,
    // Present on the last actual answer, including when no questions were deferred.
    finish: Option<Vec<String>>,
}

fn finish_round(w: &Workspace, s: &mut Session, deferred: &[String]) -> Result<()> {
    s.refresh_questions(w)?;
    if s.round_questions().any(|q| !deferred.contains(&q.path)) {
        s.status = Status::WaitingClarification;
        return Ok(());
    }
    if !deferred.is_empty() {
        s.history.push(json!({"role":"user","content":format!(include_str!("../../resources/prompts/task/defer.md"), deferred = serde_json::to_string(deferred)?)}));
    }
    s.round_answer_receipts.clear();
    s.status = Status::Ready;
    s.error = None;
    Ok(())
}

fn current_deferrals(w: &Workspace, deferred: &[(String, String)]) -> Vec<String> {
    deferred
        .iter()
        .filter_map(|(path, expected)| {
            records::read(w, path)
                .ok()
                .filter(|doc| &doc.hash == expected)
                .map(|_| path.clone())
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundRecoveryAction {
    Finish,
    Discard,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundRecoveryReview {
    pub(crate) session_id: String,
    session_version: String,
    pub(crate) questions: Vec<ReviewedQuestion>,
}

impl RoundRecoveryReview {
    fn load(store: &Store, id: &str) -> Result<(Session, String)> {
        let export = store.export_active_session(id)?;
        let session: Session = serde_json::from_str(&export.payload)?;
        ensure!(session.id == id, "Saved session identity mismatch");
        Ok((session, export.archive_sha256()?))
    }

    pub(crate) fn open(w: &Workspace, store: &Store, id: &str) -> Result<Self> {
        let (session, session_version) = Self::load(store, id)?;
        let batch = session.round_withdrawal()?;
        Ok(Self {
            session_id: id.into(),
            session_version,
            questions: batch.review_current(w, id),
        })
    }

    pub(crate) fn can_finish(&self) -> bool {
        self.questions
            .iter()
            .all(ReviewedQuestion::verified_withdrawal)
    }

    pub(crate) fn apply(
        &self,
        w: &Workspace,
        store: &Store,
        action: RoundRecoveryAction,
    ) -> Result<Session> {
        let (session, version) = Self::load(store, &self.session_id)?;
        ensure!(
            version == self.session_version,
            "The saved session changed. Reopen F12 to review recovery again."
        );
        let batch = session.round_withdrawal()?;
        ensure!(
            batch.review_current(w, &session.id) == self.questions,
            "Questions changed since the recovery review. Reopen F12 to review them again."
        );
        let deferred = match (&batch.kind, action) {
            (Kind::Round { deferred }, RoundRecoveryAction::Finish) => {
                ensure!(
                    self.can_finish(),
                    "Verify all withdrawals before finishing recovery"
                );
                current_deferrals(w, deferred)
            }
            _ => Vec::new(),
        };
        let mut next = session.clone();
        next.pending_withdrawal = None;
        if let Err(error) = finish_round(w, &mut next, &deferred) {
            if action == RoundRecoveryAction::Finish {
                return Err(error).context("Could not finish withdrawal recovery");
            }
            // The operator can discard the intent while missing records still require repair.
            next = session.clone();
            next.pending_withdrawal = None;
            next.status = Status::WaitingClarification;
            next.error = Some(format!(
                "Review the question records before continuing: {error:#}"
            ));
        }
        ensure!(
            batch.review_current(w, &session.id) == self.questions,
            "Questions changed since the recovery review. Reopen F12 to review them again."
        );
        store.save(&next.id, &next)?;
        Ok(next)
    }
}

impl Session {
    fn round_withdrawal(&self) -> Result<&Batch> {
        self.pending_withdrawal
            .as_ref()
            .filter(|batch| matches!(batch.kind, Kind::Round { .. }))
            .context("No clarification withdrawal is pending in this session")
    }

    pub(crate) fn has_pending_round_answer(&self) -> bool {
        self.pending_round_answer.is_some()
    }

    pub(crate) fn reconcile_answer_before_deletion(
        &mut self,
        w: &Workspace,
        store: &Store,
    ) -> Result<()> {
        ensure!(
            !self.phase.publishing(),
            "Finish the interrupted clarification publication first"
        );
        self.reconcile_answer(w, store, true).map(|_| ())
    }

    pub(crate) fn reconcile_round_answer(&mut self, w: &Workspace, store: &Store) -> Result<bool> {
        self.reconcile_answer(w, store, false)
    }

    fn reconcile_answer(&mut self, w: &Workspace, store: &Store, strict: bool) -> Result<bool> {
        let Some(pending) = &self.pending_round_answer else {
            return Ok(false);
        };
        ensure!(
            clarification::is_captured_input(&pending.receipt.source),
            "Invalid pending answer source"
        );
        ensure!(
            self.questions
                .iter()
                .any(|q| q.path == pending.receipt.path),
            "Pending receipt belongs to an unknown question"
        );
        let receipt = &pending.receipt;
        let doc = if w.path(&receipt.path)?.try_exists()? {
            Some(records::read(w, &receipt.path)?)
        } else {
            None
        };
        let linked = doc
            .as_ref()
            .is_some_and(|d| d.metadata["answer_path"] == receipt.source);
        let answer = if let Some(doc) = &doc {
            receipt
                .recover_linked_answer(w, doc, &self.id, linked, strict)
                .context("The linked answer could not be verified. The session and answer are still saved.")?
        } else {
            None
        };
        let recorded = answer.is_some();
        let mut next = self.clone();
        if let Some(answer) = answer {
            let label = if doc.as_ref().is_some_and(clarification::withdrawn) {
                include_str!("../../resources/prompts/task/withdrawn-answer.md")
            } else {
                ""
            };
            let context = RewindContext::capture(&next);
            let q = next
                .questions
                .iter_mut()
                .find(|q| q.path == pending.receipt.path)
                .context("Missing question for the recorded answer")?;
            q.answer = Some(answer.clone());
            next.rewind_contexts.insert(next.history.len(), context);
            next.history.push(crate::chat_images::message(
                format!(
                    "{label}{answer}\n\n[Application source locator: {}; SHA256: {}; answer target: {}]",
                    receipt.source, receipt.answer_hash, receipt.path
                ),
                &[],
            ));
            next.round_answer_receipts.push(pending.receipt.clone());
            if let Some(deferred) = &pending.finish {
                finish_round(w, &mut next, deferred)?;
            }
        } else if !linked && !pending.reuses_source {
            // A captured source without a question receipt has not been submitted.
            let file = w.path(&pending.receipt.source)?;
            if file.try_exists()? {
                if strict
                    && let Some(link) = Records::load(w)?.active.into_iter().find(|doc| {
                        doc.kind == "question" && doc.metadata["answer_path"] == receipt.source
                    })
                {
                    bail!(
                        "The pending answer is linked from {}. Verify the moved or changed question before deleting its session.",
                        link.path
                    );
                }
                ensure!(
                    hash(w.read(&pending.receipt.source)?.as_bytes())
                        == pending.receipt.answer_hash,
                    "Unlinked answer asset changed: {}",
                    pending.receipt.source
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

impl Session {
    pub(crate) fn require_withdrawal_recovery(&self) -> Result<()> {
        ensure!(
            !self.phase.applying_source(),
            "Resume the pending --review-source with its original --accept-source token first"
        );
        ensure!(
            !self.phase.publishing(),
            "Recover the reviewed conclusion with /finish-grilling before continuing"
        );
        match self.pending_withdrawal.as_ref().map(|batch| &batch.kind) {
            Some(Kind::Round { .. }) => {
                bail!("A clarification withdrawal is pending. Open F12 to recover it.")
            }
            Some(Kind::DeleteSession) => {
                bail!("Session deletion is pending. Open /resume and review deletion again.")
            }
            None => Ok(()),
        }
    }

    pub(crate) fn recover_round_withdrawal(
        &mut self,
        w: &Workspace,
        store: &Store,
    ) -> Result<Option<Progress>> {
        let Some(batch) = &self.pending_withdrawal else {
            return Ok(None);
        };
        let Kind::Round { deferred } = &batch.kind else {
            self.require_withdrawal_recovery()?;
            return Ok(None);
        };
        let progress = batch.apply(w, &self.id)?;
        let deferred = current_deferrals(w, deferred);
        let mut next = self.clone();
        next.pending_withdrawal = None;
        (|| {
            if !next.is_chat() {
                finish_round(w, &mut next, &deferred)?;
            }
            store.save(&next.id, &next)
        })()
        .with_context(|| {
            format!(
                "Could not finalize the clarification withdrawal. Press F12 to retry.\n{progress}"
            )
        })?;
        *self = next;
        Ok(Some(progress))
    }

    pub(crate) fn submit_round(
        &mut self,
        w: &Workspace,
        store: &Store,
        replies: &[RoundReply],
    ) -> Result<()> {
        if self
            .pending_withdrawal
            .as_ref()
            .is_some_and(|b| matches!(b.kind, Kind::DeleteSession))
        {
            self.require_withdrawal_recovery()?;
        }
        self.reconcile_round_answer(w, store)?;
        self.refresh_questions(w)?;
        let plan = self.prepare_round(w, replies)?;
        self.apply_round(w, store, plan)
    }

    fn prepare_round<'a>(
        &self,
        w: &Workspace,
        replies: &'a [RoundReply],
    ) -> Result<Vec<(&'a RoundReply, Document)>> {
        ensure!(
            self.status == Status::WaitingClarification
                && (self.is_chat() || self.pending.is_empty()),
            "This clarification round has changed"
        );
        ensure!(
            !replies.is_empty()
                && self
                    .round_questions()
                    .map(|q| &q.path)
                    .eq(replies.iter().map(|r| &r.path)),
            "Question list changed. Press F12 to review the current questions: {}.",
            self.round_questions()
                .map(|q| q.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        let records = Records::load(w)?;
        replies
            .iter()
            .map(|reply| {
                let d = records::read(w, &reply.path)?;
                ensure!(
                    d.hash == reply.hash,
                    "Question changed: {}. Press F12 to review it.",
                    d.path
                );
                if let Some(index) = reply.selection {
                    ensure!(
                        !reply.withdraw
                            && reply.answer.is_some()
                            && self.answer_choices(&reply.path).get(index) == reply.answer.as_ref(),
                        "Invalid selection"
                    );
                }
                if reply.withdraw {
                    ensure!(
                        reply.answer.is_none() && clarification::can_withdraw(&d, &self.id, true),
                        "Cannot withdraw the question at {}. Press F12 to review it.",
                        d.path
                    );
                } else {
                    clarification::validate_recipient(&records, &d, &self.id)
                        .with_context(|| format!("Cannot submit {}", d.path))?;
                }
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

    fn apply_round(
        &mut self,
        w: &Workspace,
        store: &Store,
        plan: Vec<(&RoundReply, Document)>,
    ) -> Result<()> {
        let deferred_versions = plan
            .iter()
            .map(|(r, _)| r)
            .filter(|r| !r.withdraw && r.answer.is_none())
            .map(|r| (r.path.clone(), r.hash.clone()))
            .collect::<Vec<_>>();
        let deferred = deferred_versions
            .iter()
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>();
        let progress =
            if self.pending_withdrawal.is_some() || plan.iter().any(|(reply, _)| reply.withdraw) {
                let docs = plan
                    .iter()
                    .filter(|(reply, _)| reply.withdraw)
                    .map(|(_, doc)| doc.clone());
                let batch = Batch::reviewed(
                    w,
                    &self.id,
                    Kind::Round {
                        deferred: deferred_versions,
                    },
                    docs,
                    self.pending_withdrawal.as_ref(),
                )?;
                let mut next = self.clone();
                next.pending_withdrawal = Some(batch);
                store
                    .save(&next.id, &next)
                    .context("Could not record the clarification withdrawal plan")?;
                *self = next;
                self.recover_round_withdrawal(w, store)?
            } else {
                None
            };
        if self.is_chat() {
            for (r, _) in plan {
                self.answer_chat(
                    w,
                    store,
                    &r.path,
                    match (r.selection, r.answer.as_deref(), r.withdraw) {
                        (Some(i), _, _) => ChatAnswer::Selection(i),
                        (_, Some(text), _) => ChatAnswer::Text(text),
                        (_, _, true) => ChatAnswer::Decline,
                        _ => ChatAnswer::Defer,
                    },
                )?;
            }
            return Ok(());
        }
        let result = self.apply_round_answers(w, store, plan, &deferred);
        if let Some(progress) = progress {
            result.with_context(|| {
                format!(
                    "Clarification submission stopped after the following withdrawals.\n{progress}"
                )
            })
        } else {
            result
        }
    }

    fn apply_round_answers(
        &mut self,
        w: &Workspace,
        store: &Store,
        plan: Vec<(&RoundReply, Document)>,
        deferred: &[String],
    ) -> Result<()> {
        let mut next = self.clone();
        for (r, d) in plan {
            if r.withdraw {
                continue;
            }
            ensure!(
                records::read(w, &d.path)?.hash == r.hash,
                "Question changed: {}. Reopen the form.",
                d.path
            );
            if let Some(text) = &r.answer {
                if d.metadata["answer_path"].is_string() && clarification::answer(w, &d).is_ok() {
                    ensure!(
                        clarification::existing_answer_source(w, &d, &self.id, text).is_some(),
                        "Review this correction in Chat first"
                    );
                }
                let content = format!(
                    include_str!("../../resources/prompts/task/round-reply.md"),
                    text = text,
                    target = d.path
                );
                next.remember_reply(w, &d, crate::chat_images::message(content, &[]))?;
            }
        }
        finish_round(w, &mut next, deferred)?;
        let waiting = next.status == Status::WaitingClarification;
        store.save(&next.id, &next)?;
        *self = next;
        ensure!(
            !waiting,
            "Review changed questions: {}",
            self.round_questions()
                .map(|q| q.path.clone())
                .collect::<Vec<_>>()
                .join(", ")
        );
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
                withdraw: false,
                selection: None,
            })
            .collect();
        (dir, rt, s, replies)
    }

    #[tokio::test]
    async fn excluding_one_question_preserves_guards_other_questions_and_answer_history() {
        let (_dir, rt, mut s, replies) = round_fixture().await;
        let w = &rt.workspace;
        let path = &replies[1].path;
        let original = w.read(path).unwrap();
        s.exclude_question(w, &rt.store, path).unwrap();
        let mut loaded: Session = rt.store.load(&s.id).unwrap();
        loaded.refresh_questions(w).unwrap();
        assert!(loaded.question_excluded(path));
        assert_eq!(
            loaded
                .round_questions()
                .map(|q| &q.path)
                .collect::<Vec<_>>(),
            vec![&replies[0].path]
        );
        assert_eq!(w.read(path).unwrap(), original);
        assert!(!loaded.phase.has_reply(path));
        assert!(
            clarification::blockers(w, "04_Requirements/SCOPE.md", None, &[])
                .unwrap()
                .iter()
                .any(|q| q.path == *path)
        );
        atomic_write(
            &w.path(path).unwrap(),
            format!("{original}\nChanged question context.").as_bytes(),
        )
        .unwrap();
        loaded.refresh_questions(w).unwrap();
        assert!(!loaded.question_excluded(path));
        assert_eq!(loaded.round_questions().count(), 2);
    }

    #[tokio::test]
    async fn p2_negated_holds_can_be_reviewed_but_not_automatically_confirmed() {
        for (reply, decision) in [
            (
                "The policy is no longer undecided. Reprints keep the original number.",
                "Reprints keep the original number.",
            ),
            (
                "Staffing is no longer undecided.",
                "Staffing has been decided.",
            ),
            ("人力不是尚未定案。", "人力已定案。"),
            (
                "If staffing is undecided, keep the date open.",
                "Keep the date open if staffing is undecided.",
            ),
            ("如果人力尚未定案，就保留日期。", "人力未定案時保留日期。"),
            (
                "The QA estimate is undecided, but the scope is fixed.",
                "The scope is fixed.",
            ),
            ("QA 估算尚未決定；範圍已確定。", "範圍已確定。"),
            ("不是尚未定案。重印保留原號。", "重印保留原號。"),
            (
                "Staffing is undecided, but reprints keep the original number.",
                "Reprints keep the original number.",
            ),
            (
                "Undecided, correction: reprints retain the number.",
                "Reprints retain the number.",
            ),
            ("未定案；更正，重印保留原號。", "重印保留原號。"),
            ("人力尚未定案；重印保留原號。", "重印保留原號。"),
        ] {
            let (_dir, rt, mut s, mut replies) = round_fixture().await;
            let w = &rt.workspace;
            replies[1].answer = Some(reply.into());
            let q = &replies[1].path;
            let before = w.read(q).unwrap();
            s.submit_round(w, &rt.store, &replies).unwrap();
            assert!(s.stage_decision(w, q, decision).unwrap(), "{reply}");
            let preview = s.finish_grilling(w, &rt.store, None).unwrap();
            assert!(preview.contains(decision));
            assert_eq!(w.read(q).unwrap(), before);
        }
    }

    #[tokio::test]
    async fn held_replies_cannot_be_promoted_by_rephrasing() {
        for text in [
            "尚未定案；請標明影響",
            "Staffing is undecided.",
            "人力尚未定案。",
            "Assignment is undecided.",
            "人員指派未定案。",
            "The QA estimate is undecided.",
            "QA 估算尚未決定。",
            "The policy is undecided.",
            "重印規則尚未定案。",
            "Undecided.",
            "Not decided",
            "尚未決定。",
            "不知道",
            "/defer revisit after discovery",
        ] {
            let (_dir, rt, mut s, mut replies) = round_fixture().await;
            replies[1].answer = Some(text.into());
            let w = &rt.workspace;
            s.submit_round(w, &rt.store, &replies).unwrap();
            let p = &replies[1].path;
            let before = w.read(p).unwrap();
            assert!(s.stage_decision(w, p, "Confirmed as decided.").is_err());
            s.stage_decision(w, &replies[0].path, "Design lead.")
                .unwrap();
            let preview = s.finish_grilling(w, &rt.store, None).unwrap();
            assert!(
                preview.contains("Design lead.")
                    && (preview.contains("**Deferred") || preview.contains("**Ambiguous"))
            );
            let token = preview.split_whitespace().last().unwrap();
            s.finish_grilling(w, &rt.store, Some(token)).unwrap();
            let restored: Session = rt.store.load(&s.id).unwrap();
            assert_eq!(before, w.read(p).unwrap());
            let mut ask = json!({"question":"What deadline applies?","existing_question":p,"body":"Still missing","blocking_scope":"records","affected_ids":["REQ-SCOPE"]});
            let same = rt.plan_questions(&restored, &ask).unwrap();
            assert!(same.questions.is_empty() && same.already_open.is_empty());
            atomic_write(
                &w.path(p).unwrap(),
                format!("{before}\nChanged evidence.").as_bytes(),
            )
            .unwrap();
            assert!(
                rt.plan_questions(&restored, &ask)
                    .is_err_and(|e| e.is::<clarification::InvalidQuestionScope>())
            );
            atomic_write(&w.path(p).unwrap(), before.as_bytes()).unwrap();
            ask.as_object_mut().unwrap().remove("existing_question");
            ask["question"] = json!("Which separate limit applies?");
            assert_eq!(
                rt.plan_questions(&restored, &ask).unwrap().questions.len(),
                1
            );
        }
    }

    #[tokio::test]
    async fn phase_preview_binds_citations_and_deferral_is_not_assent() {
        let (_dir, rt, mut s, mut replies) = round_fixture().await;
        let w = &rt.workspace;
        let q = &replies[0].path;
        let version = format!(
            "{}\nSee [[/04_Requirements/SCOPE.md#Boundary|scope]].",
            w.read(q).unwrap()
        );
        atomic_write(&w.path(q).unwrap(), version.as_bytes()).unwrap();
        replies[0].hash = hash(version.as_bytes());
        replies[1].answer = None;
        s.submit_round(w, &rt.store, &replies).unwrap();
        assert!(
            s.stage_decision(w, &replies[1].path, "A suggestion is sufficient")
                .is_ok_and(|was_staged| !was_staged)
        );
        s.stage_decision(
            w,
            &replies[0].path,
            "Only the signatory role was identified.",
        )
        .unwrap();
        let preview = s.finish_grilling(w, &rt.store, None).unwrap();
        let token = preview.split_whitespace().last().unwrap();
        let source = "04_Requirements/SCOPE.md";
        assert!(preview.contains(&format!(
            "[[{source}#Boundary]] ({})",
            hash(w.read(source).unwrap().as_bytes())
        )));
        let edited = format!("{}\nRevised source", w.read(source).unwrap());
        atomic_write(&w.path(source).unwrap(), edited.as_bytes()).unwrap();
        assert!(s.finish_grilling(w, &rt.store, Some(token)).is_err());
        for r in &replies {
            assert!(records::read(w, &r.path).unwrap().metadata["answer_path"].is_null());
        }
    }
    #[tokio::test]
    async fn historical_unanswered_question_accepts_one_later_split() {
        let (_dir, rt, mut session, replies) = round_fixture().await;
        let w = &rt.workspace;
        let store = &rt.store;
        let q = &replies[1].path;
        rt.answer(&mut session, &replies[0].path, "The buyer.")
            .unwrap();
        session
            .stage_decision(w, &replies[0].path, "The buyer.")
            .unwrap();
        let preview = session.finish_grilling(w, store, None).unwrap();
        session
            .finish_grilling(w, store, preview.split_whitespace().last())
            .unwrap();
        rt.answer(&mut session, q, "Before launch.").unwrap();
        session
            .stage_partial(w, q, "Before launch.", "Exact date")
            .unwrap();
        let preview = session.finish_grilling(w, store, None).unwrap();
        session
            .finish_grilling(w, store, preview.split_whitespace().last())
            .unwrap();
        rt.answer(&mut session, q, "Before launch.").unwrap();
        assert!(
            session
                .stage_partial(w, q, "Before launch.", "Exact date")
                .is_err()
        );
        let sibling = &session.questions[2].path.clone();
        let original = w.read(sibling).unwrap();
        rt.answer(&mut session, q, "June 1").unwrap();
        session.stage_decision(w, q, "June 1").unwrap();
        let final_preview = session.finish_grilling(w, store, None).unwrap();
        assert_eq!(final_preview.matches("<!-- decision:").count(), 1);
        session
            .finish_grilling(w, store, final_preview.split_whitespace().last())
            .unwrap();
        assert!(session.held_remainder(q).is_none());
        assert!(session.questions.iter().all(|item| item.resolved));
        assert_eq!(session.questions.len(), 3);
        assert_eq!(w.read(sibling).unwrap(), original);
    }

    #[tokio::test]
    async fn partial_confirmation_recovers_one_sibling_and_keeps_original_open() {
        for boundary in 0..=1 {
            let (_dir, rt, mut session, mut replies) = round_fixture().await;
            let w = &rt.workspace;
            let store = &rt.store;
            let src = "01_Sources/Assets/reviewed.md";
            atomic_write(&w.path(src).unwrap(), b"Input").unwrap();
            let path = &replies[1].path;
            let (mut meta, body) = parse_note(&w.read(path).unwrap()).unwrap();
            let (archive, sha, text) = crate::session_contract::import_docx(w, "EVD-ROUND").await;
            let archive_path = w.path(&archive).unwrap();
            let original = std::fs::read(&archive_path).unwrap();
            // One existing target named by both ID and path, plus a
            // planned document. Recovery must preserve both declarations.
            meta["affected_paths"] =
                json!(["04_Requirements/SCOPE.md", "09_Operations/PLAN-NEW.md"]);
            meta["reviewed_sources"] = json!({(src):hash(b"Input"),(text.clone()):hash(w.read(&text).unwrap().as_bytes())});
            meta["reviewed_archives"] = json!({(archive):sha});
            let updated = note(meta, &body).unwrap();
            atomic_write(&w.path(path).unwrap(), updated.as_bytes()).unwrap();
            replies[1].hash = hash(updated.as_bytes());
            session.submit_round(w, store, &replies).unwrap();
            let q = &replies[1].path;
            let before = w.read(q).unwrap();
            session
                .stage_partial(w, q, "Before launch.", "Exact date")
                .unwrap();
            assert!(session.stage_decision(w, q, "Everything settled.").is_err());
            let preview = session.finish_grilling(w, store, None).unwrap();
            let token = preview.split_whitespace().last().unwrap();
            session
                .publish_grilling(w, store, Some(token), |i| {
                    ensure!(i != boundary, "interrupted");
                    Ok(())
                })
                .unwrap_err();
            let mut reopened: Session = store.load(&session.id).unwrap();
            atomic_write(&w.path(src).unwrap(), b"Changed").unwrap();
            assert!(reopened.finish_grilling(w, store, Some(token)).is_err());
            atomic_write(&w.path(src).unwrap(), b"Input").unwrap();
            atomic_write(&archive_path, b"Changed").unwrap();
            assert!(reopened.finish_grilling(w, store, Some(token)).is_err());
            atomic_write(&archive_path, &original).unwrap();
            for _ in 0..2 {
                reopened.finish_grilling(w, store, Some(token)).unwrap();
                assert_eq!(reopened.questions.len(), 3);
                assert!(reopened.questions[2].resolved);
                let sibling = records::read(w, &reopened.questions[2].path).unwrap();
                assert!(
                    clarification::same_question_scope(
                        &sibling.metadata,
                        &records::read(w, q).unwrap().metadata
                    )
                    .unwrap()
                );
                assert_eq!(w.read(q).unwrap(), before);
            }
        }
    }

    #[tokio::test]
    async fn phase_confirmation_survives_interruption_at_each_publication_boundary() {
        for boundary in 0..=2 {
            let (_dir, rt, mut session, replies) = round_fixture().await;
            session
                .submit_round(&rt.workspace, &rt.store, &replies)
                .unwrap();
            for r in &replies {
                session
                    .stage_decision(&rt.workspace, &r.path, "The supported fixture decision.")
                    .unwrap();
            }
            let preview = session
                .finish_grilling(&rt.workspace, &rt.store, None)
                .unwrap();
            let token = preview.split_whitespace().last().unwrap();
            assert!(
                session
                    .finish_grilling(&rt.workspace, &rt.store, Some("wrong digest"))
                    .is_err()
            );
            let assets = rt.workspace.path("01_Sources/Assets").unwrap();
            let count = || {
                std::fs::read_dir(&assets)
                    .unwrap()
                    .filter(|p| {
                        p.as_ref()
                            .unwrap()
                            .file_name()
                            .to_string_lossy()
                            .starts_with("CLARIFICATION-")
                    })
                    .count()
            };
            assert_eq!(count(), 0);
            let interrupted =
                session.publish_grilling(&rt.workspace, &rt.store, Some(token), |i| {
                    ensure!(i != boundary, "simulated interruption");
                    Ok(())
                });
            assert!(
                interrupted
                    .unwrap_err()
                    .to_string()
                    .contains("simulated interruption")
            );
            let mut reopened: Session = rt.store.load(&session.id).unwrap();
            assert!(reopened.require_withdrawal_recovery().is_err());
            // Older pending journals did not record output digests. Verify
            // the original unpinned recovery route on a persisted copy.
            if boundary == 1 {
                let mut old: Value = rt.store.load(&session.id).unwrap();
                old["phase"]["publishing"]
                    .as_object_mut()
                    .unwrap()
                    .remove("postimages")
                    .unwrap();
                rt.store.save(&session.id, &old).unwrap();
                reopened = rt.store.load(&session.id).unwrap();
            }
            if boundary == 0 {
                let first = &replies[0].path;
                let original = rt.workspace.read(first).unwrap();
                atomic_write(
                    &rt.workspace.path(first).unwrap(),
                    format!("{original}\nEdited.").as_bytes(),
                )
                .unwrap();
                assert!(
                    reopened
                        .finish_grilling(&rt.workspace, &rt.store, Some(token))
                        .is_err()
                );
                atomic_write(&rt.workspace.path(first).unwrap(), original.as_bytes()).unwrap();
                let mut changed: Session = rt.store.load(&session.id).unwrap();
                changed.history.clear();
                assert!(
                    changed
                        .finish_grilling(&rt.workspace, &rt.store, Some(token))
                        .is_err()
                );
            }
            for _ in 0..2 {
                reopened
                    .finish_grilling(&rt.workspace, &rt.store, Some(token))
                    .unwrap();
            }
            assert_eq!(count(), 1);
            for r in &replies {
                assert_eq!(
                    clarification::answer(
                        &rt.workspace,
                        &records::read(&rt.workspace, &r.path).unwrap()
                    )
                    .unwrap(),
                    "The supported fixture decision."
                );
            }
        }
    }

    #[tokio::test]
    async fn answering_a_revised_question_retires_the_original_capture() {
        let (_dir, rt, mut session, replies) = round_fixture().await;
        let w = &rt.workspace;
        let path = &replies[0].path;
        let unrelated = w.read(&replies[1].path).unwrap();
        // Existing source remains immutable when a revised question receives new input.
        let doc = records::read(w, path).unwrap();
        let source = clarification::capture_answer(w, &doc, &session.id, "First owner").unwrap();
        let edited = format!("{}\nUpdated rationale", w.read(path).unwrap());
        atomic_write(&w.path(path).unwrap(), edited.as_bytes()).unwrap();
        rt.answer(&mut session, path, "New owner").unwrap();
        let current = records::read(w, path).unwrap();
        assert!(session.current_reply(&current));
        assert_eq!(w.read(&source).unwrap(), "First owner");
        assert!(clarification::answer(w, &current).is_err());
        assert_eq!(current.metadata["workflow_status"], "open");
        assert_eq!(w.read(&replies[1].path).unwrap(), unrelated);
    }

    #[tokio::test]
    async fn resubmitting_the_same_question_answer_reuses_its_source() {
        let (_dir, rt, mut session, mut replies) = round_fixture().await;
        let w = &rt.workspace;
        let question = records::read(w, &replies[0].path).unwrap();
        let source = clarification::capture_answer(
            w,
            &question,
            &session.id,
            replies[0].answer.as_deref().unwrap(),
        )
        .unwrap();
        let saved = records::read(w, &question.path).unwrap();
        replies[0].hash.clone_from(&saved.hash);
        replies[1].answer = None;

        session.submit_round(w, &rt.store, &replies).unwrap();

        let after = records::read(w, &question.path).unwrap();
        assert_eq!(after.hash, saved.hash);
        assert_eq!(after.metadata["answer_path"], source);
        assert_eq!(
            std::fs::read_dir(w.path("01_Sources/Assets").unwrap())
                .unwrap()
                .filter(|entry| entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("USER-"))
                .count(),
            1
        );
        assert_eq!(session.status, Status::Ready);
    }

    #[tokio::test]
    async fn mixed_round_withdraws_a_question_and_records_the_other_answer() {
        let (_dir, rt, mut s, mut replies) = round_fixture().await;
        replies[0].withdraw = true;
        replies[0].answer = None;
        s.submit_round(&rt.workspace, &rt.store, &replies).unwrap();

        let withdrawn = records::read(&rt.workspace, &replies[0].path).unwrap();
        assert!(clarification::withdrawn(&withdrawn));
        assert_eq!(withdrawn.metadata["withdrawal_reason"], "user_withdrew");
        assert_eq!(withdrawn.metadata["answer_path"], Value::Null);
        assert!(s.questions[0].withdrawn && !s.questions[0].resolved);
        assert!(s.history.iter().any(|item| {
            item["content"]
                .as_str()
                .is_some_and(|text| text.contains("missing information remains unknown"))
        }));
        assert!(
            s.current_reply(&records::read(&rt.workspace, &replies[1].path).unwrap())
                && s.questions[1].is_pending()
        );
        assert_eq!(s.status, Status::Ready);

        let blocked =
            clarification::blockers(&rt.workspace, "04_Requirements/SCOPE.md", None, &[]).unwrap();
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].path, replies[1].path);
        assert!(
            clarification::blockers(&rt.workspace, "04_Requirements/INDEPENDENT.md", None, &[])
                .unwrap()
                .is_empty()
        );
        let id = withdrawn.id.unwrap();
        assert!(rt.answer(&mut s, &id, "text after withdrawal").is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn round_withdrawal_reports_partial_failure_and_recovers_after_reopening() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let (_dir, rt, mut s, mut replies) = round_fixture().await;
        let w = &rt.workspace;
        let store = &rt.store;
        let locked = w.path("07_Decisions/locked").unwrap();
        fs::create_dir(&locked).unwrap();
        let second = "07_Decisions/locked/Q-SECOND.md";
        fs::rename(w.path(&replies[1].path).unwrap(), w.path(second).unwrap()).unwrap();
        s.questions[1].path = second.into();
        s.clarification_round[1] = second.into();
        replies[1].path = second.into();
        for reply in &mut replies {
            reply.answer = None;
            reply.withdraw = true;
        }
        let writable = fs::metadata(&locked).unwrap().permissions();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        let result = s.submit_round(w, store, &replies);
        fs::set_permissions(&locked, writable).unwrap();
        let first = &replies[0].path;
        let error = format!("{:#}", result.unwrap_err());
        assert!(error.contains(&format!("Withdrawn — {first}")));
        assert!(error.contains(&format!("Still open in this batch — {second}")));
        let first_bytes = w.read(first).unwrap();
        assert!(clarification::withdrawn(&records::read(w, first).unwrap()));
        assert_eq!(
            records::read(w, second).unwrap().metadata["workflow_status"],
            "open"
        );

        let reopened = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut resumed: Session = reopened.load(&s.id).unwrap();
        assert_eq!(resumed.status, Status::WaitingClarification);
        assert!(resumed.require_withdrawal_recovery().is_err());
        let recovered = resumed
            .recover_round_withdrawal(w, &reopened)
            .unwrap()
            .unwrap();
        assert_eq!(recovered.withdrawn, [first.as_str(), second]);
        assert!(recovered.open.is_empty());
        assert_eq!(w.read(first).unwrap(), first_bytes);
        assert!(
            resumed
                .recover_round_withdrawal(w, &reopened)
                .unwrap()
                .is_none()
        );
        let saved: Session = reopened.load(&s.id).unwrap();
        assert_eq!(saved.status, Status::Ready);
        assert!(saved.questions.iter().all(|q| q.withdrawn));
        assert!(saved.pending_withdrawal.is_none());
        assert!(!clarification::has_open(w).unwrap());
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
        let err = s
            .submit_round(&rt.workspace, &rt.store, &replies)
            .unwrap_err();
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
            let docs = s.prepare_round(&rt.workspace, &replies).unwrap();
            let changed = format!(
                "{}\nUpdated by the user.\n",
                w.read(&replies[1].path).unwrap()
            );
            atomic_write(&w.path(&replies[1].path).unwrap(), changed.as_bytes()).unwrap();
            let err = s.apply_round(w, &rt.store, docs).unwrap_err();
            assert!(format!("{err:#}").contains(&replies[1].path));
            assert!(s.history.is_empty());
            assert!(records::read(w, &replies[0].path).unwrap().metadata["answer_path"].is_null());
            replies[1].hash = hash(changed.as_bytes());
            s.submit_round(w, &rt.store, &replies).unwrap();
            assert_eq!(s.status, Status::Ready);
            assert_eq!(s.history.len(), 2);
        }
    }

    async fn partial_round(
        legacy_first: bool,
    ) -> (tempfile::TempDir, Runtime, Session, Vec<RoundReply>) {
        let (dir, rt, mut s, mut replies) = round_fixture().await;
        let w = &rt.workspace;
        if legacy_first {
            let q = &mut replies[0];
            let legacy = note(
                json!({"type":"question","id":"QUESTION-OLD","title":"Who signs?"}),
                "# Signatory",
            )
            .unwrap();
            atomic_write(&w.path(&q.path).unwrap(), legacy.as_bytes()).unwrap();
            q.hash = hash(legacy.as_bytes());
        }
        // Reconstruct the durable state produced by the previous writer after only
        // its first answer was published. All retry operations use the current reader.
        let d = records::read(w, &replies[0].path).unwrap();
        let text = replies[0].answer.as_deref().unwrap();
        let source = clarification::capture_answer(w, &d, &s.id, text).unwrap();
        let published = records::read(w, &d.path).unwrap();
        s.round_answer_receipts.push(AnswerReceipt {
            path: d.path,
            source,
            answer_hash: hash(text.as_bytes()),
            published_hash: Some(published.hash),
        });
        s.questions[0].answer = Some(text.into());
        s.history.push(json!({"role":"user","content":text}));
        rt.save(&s).unwrap();
        let changed = format!(
            "{}\nChanged before answer",
            w.read(&replies[1].path).unwrap()
        );
        atomic_write(&w.path(&replies[1].path).unwrap(), changed.as_bytes()).unwrap();
        replies[1].hash = hash(changed.as_bytes());
        let saved = rt.store.load(&s.id).unwrap();
        (dir, rt, saved, replies)
    }

    fn edit_question(w: &Workspace, path: &str) {
        let changed = format!("{}\nDifferent approval scope.", w.read(path).unwrap());
        atomic_write(&w.path(path).unwrap(), changed.as_bytes()).unwrap();
    }

    #[tokio::test]
    async fn reopen_and_submit_recheck_the_saved_first_answer_after_a_partial_write() {
        for legacy in [false, true] {
            for change_source in [false, true] {
                let (_dir, rt, mut s, replies) = partial_round(legacy).await;
                let w = &rt.workspace;
                s.refresh_questions(w).unwrap();
                assert_eq!(s.round_questions().count(), 1);
                if change_source {
                    let source = &s.round_answer_receipts[0].source;
                    atomic_write(&w.path(source).unwrap(), b"Changed answer").unwrap();
                } else {
                    edit_question(w, &replies[0].path);
                }
                let mut reopened = s.clone();
                reopened.refresh_questions(w).unwrap();
                assert_eq!(reopened.round_questions().count(), 2);
                let err = s
                    .submit_round(&rt.workspace, &rt.store, &replies[1..])
                    .unwrap_err();
                assert!(format!("{err:#}").contains("Question list changed"));
                assert_eq!(s.status, Status::WaitingClarification);
                assert!(s.questions[0].answer.is_none());
                assert!(s.questions[1].answer.is_none());
                assert_eq!(s.history.len(), 1);
                assert_eq!(
                    records::read(w, &replies[1].path).unwrap().hash,
                    replies[1].hash
                );
            }
        }
    }

    #[tokio::test]
    async fn final_answer_and_all_deferred_retries_recheck_prior_evidence_before_resuming() {
        for defer in [false, true] {
            let (_dir, rt, mut s, mut replies) = partial_round(false).await;
            if defer {
                replies[1].answer = None;
            }
            let plan = s.prepare_round(&rt.workspace, &replies[1..]).unwrap();
            edit_question(&rt.workspace, &replies[0].path);
            let err = s.apply_round(&rt.workspace, &rt.store, plan).unwrap_err();
            assert!(format!("{err:#}").contains(&replies[0].path));
            let mut saved: Session = rt.store.load(&s.id).unwrap();
            assert_eq!(saved.status, Status::WaitingClarification);
            assert_eq!(saved.round_questions().count(), if defer { 2 } else { 1 });
            let second = records::read(&rt.workspace, &replies[1].path).unwrap();
            replies[0].hash = records::read(&rt.workspace, &replies[0].path).unwrap().hash;
            replies[0].answer = Some("Confirmed for the new approval scope".into());
            let retry = if defer { &replies[..] } else { &replies[..1] };
            saved.submit_round(&rt.workspace, &rt.store, retry).unwrap();
            assert_eq!(saved.status, Status::Ready);
            assert_eq!(
                records::read(&rt.workspace, &replies[1].path).unwrap().hash,
                second.hash
            );
        }
    }

    #[tokio::test]
    async fn recovered_final_receipt_keeps_the_round_open_if_earlier_evidence_changed() {
        let (_dir, rt, mut s, replies) = partial_round(false).await;
        let r = &replies[1];
        let answer = r.answer.as_deref().unwrap();
        let source = "01_Sources/Assets/USER-recovery-second.md";
        let d = records::read(&rt.workspace, &r.path).unwrap();
        let content =
            clarification::prepare_answer_note(&rt.workspace, &d, &s.id, source, answer).unwrap();
        s.pending_round_answer = Some(PendingAnswer {
            reuses_source: false,
            receipt: AnswerReceipt {
                path: r.path.clone(),
                source: source.into(),
                answer_hash: hash(answer.as_bytes()),
                published_hash: Some(hash(content.as_bytes())),
            },
            finish: Some(vec![]),
        });
        rt.save(&s).unwrap();
        atomic_write(&rt.workspace.path(source).unwrap(), answer.as_bytes()).unwrap();
        clarification::write_version(&rt.workspace, &d, &content).unwrap();
        edit_question(&rt.workspace, &replies[0].path);
        let mut recovered: Session = rt.store.load(&s.id).unwrap();
        assert!(
            recovered
                .reconcile_round_answer(&rt.workspace, &rt.store)
                .unwrap()
        );
        assert_eq!(recovered.status, Status::WaitingClarification);
        assert_eq!(
            recovered
                .round_questions()
                .map(|q| &q.path)
                .collect::<Vec<_>>(),
            [&replies[0].path]
        );
        assert_eq!(recovered.history.len(), 2);
    }

    #[tokio::test]
    async fn sessions_with_only_saved_paths_require_confirmation_before_retry() {
        let (_dir, rt, s, replies) = partial_round(true).await;
        let mut old = serde_json::to_value(&s).unwrap();
        old.as_object_mut().unwrap().remove("round_answer_receipts");
        old["saved_round_answers"] = json!([replies[0].path]);
        let mut restored: Session = serde_json::from_value(old).unwrap();
        assert!(
            restored
                .submit_round(&rt.workspace, &rt.store, &replies[1..])
                .is_err()
        );
        assert_eq!(restored.round_questions().count(), 2);
        assert!(restored.questions[0].answer.is_none());
    }

    #[tokio::test]
    async fn recovery_before_publishing_discards_only_the_unlinked_source() {
        let (_dir, rt, mut s, replies) = round_fixture().await;
        let source = "01_Sources/Assets/USER-test-unlinked.md";
        let answer = "Uncommitted answer";
        s.pending_round_answer = Some(PendingAnswer {
            reuses_source: false,
            receipt: AnswerReceipt {
                published_hash: None,
                path: replies[0].path.clone(),
                source: source.into(),
                answer_hash: hash(answer.as_bytes()),
            },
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
        resumed
            .submit_round(&rt.workspace, &rt.store, &replies)
            .unwrap();
        assert_eq!(resumed.history.len(), 2);
    }

    #[tokio::test]
    async fn recovery_after_publishing_the_note_finishes_the_last_answer_once() {
        let (_dir, rt, mut s, replies) = round_fixture().await;
        let r = &replies[0];
        let source = "01_Sources/Assets/USER-test-recovery.md";
        let answer = r.answer.as_deref().unwrap();
        s.pending_round_answer = Some(PendingAnswer {
            reuses_source: false,
            receipt: AnswerReceipt {
                published_hash: None,
                path: r.path.clone(),
                source: source.into(),
                answer_hash: hash(answer.as_bytes()),
            },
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

    #[tokio::test]
    async fn interrupted_answer_recovery_uses_only_the_verified_forced_withdrawal_snapshot() {
        #[derive(Clone, Copy)]
        enum Damage {
            None,
            Snapshot,
            MissingSnapshot,
            Answer,
            Link,
            Locator,
        }

        for damage in [
            Damage::None,
            Damage::Snapshot,
            Damage::MissingSnapshot,
            Damage::Answer,
            Damage::Link,
            Damage::Locator,
        ] {
            let (_dir, rt, mut s, replies) = round_fixture().await;
            let w = &rt.workspace;
            let path = &replies[0].path;
            let source = "01_Sources/Assets/USER-withdrawal-recovery.md";
            let answer = replies[0].answer.as_deref().unwrap();
            let question = records::read(w, path).unwrap();
            let published =
                clarification::prepare_answer_note(w, &question, &s.id, source, answer).unwrap();
            s.pending_round_answer = Some(PendingAnswer {
                reuses_source: false,
                receipt: AnswerReceipt {
                    path: path.clone(),
                    source: source.into(),
                    answer_hash: hash(answer.as_bytes()),
                    published_hash: Some(hash(published.as_bytes())),
                },
                finish: Some(vec![replies[1].path.clone()]),
            });
            rt.save(&s).unwrap();
            atomic_write(&w.path(source).unwrap(), answer.as_bytes()).unwrap();
            clarification::write_version(w, &question, &published).unwrap();

            // Stop after publishing the note, before committing the answer to Chat history.
            let lock = crate::workspace::WorkspaceLock::acquire(w).unwrap();
            let review = force_withdrawal::Review::open(w, path).unwrap();
            review.apply(w, &lock).unwrap();
            assert_eq!(w.read(&review.backup_path).unwrap(), published);
            match damage {
                Damage::None => {}
                Damage::Snapshot => atomic_write(
                    &w.path(&review.backup_path).unwrap(),
                    format!("{published}\n").as_bytes(),
                )
                .unwrap(),
                Damage::MissingSnapshot => {
                    std::fs::remove_file(w.path(&review.backup_path).unwrap()).unwrap()
                }
                Damage::Answer => {
                    atomic_write(&w.path(source).unwrap(), b"Changed answer").unwrap()
                }
                Damage::Link | Damage::Locator => {
                    let doc = records::read(w, path).unwrap();
                    let mut metadata = doc.metadata.clone();
                    let key = if matches!(damage, Damage::Link) {
                        "answer_path"
                    } else {
                        "withdrawal_backup_path"
                    };
                    metadata[key] = Value::Null;
                    clarification::write_version(w, &doc, &note(metadata, &doc.body).unwrap())
                        .unwrap();
                }
            }
            let mut saved: Session = rt.store.load(&s.id).unwrap();
            let result = saved.reconcile_round_answer(w, &rt.store);
            if matches!(damage, Damage::None) {
                assert!(result.unwrap());
                assert!(saved.questions[0].withdrawn);
                assert_eq!(saved.status, Status::Ready);
                assert_eq!(saved.questions[0].answer.as_deref(), Some(answer));
                assert_eq!(w.read(source).unwrap(), answer);

                // Reopening and pressing F12 again must not duplicate the restored answer.
                let mut reopened: Session = rt.store.load(&s.id).unwrap();
                assert!(!reopened.reconcile_round_answer(w, &rt.store).unwrap());
                assert_eq!(reopened.history, saved.history);
                assert_eq!(
                    reopened
                        .history
                        .iter()
                        .filter_map(|entry| entry["content"].as_str())
                        .filter(|text| text
                            .contains(&format!("\n\n{answer}\n\n[Application source locator:")))
                        .count(),
                    1
                );
            } else {
                assert!(result.is_err());
                let persisted: Session = rt.store.load(&s.id).unwrap();
                assert!(persisted.has_pending_round_answer());
                assert!(persisted.history.is_empty());
                assert!(w.path(source).unwrap().is_file());
            }
        }
    }
}
