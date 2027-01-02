//! Durable lifecycle of one exact source revision. The session keeps its
//! existing preview, journal and acceptance format across process restarts.
use super::*;

struct Draft {
    proposal: Proposed,
    call: Call,
    digest: String,
    scopes: Vec<Value>,
    preview: String,
    notice: String,
}
impl Draft {
    fn prepare(rt: &Runtime, s: &Session, path: &str) -> Result<Self> {
        let w = &rt.workspace;
        let proposal = s.source_proposal(w, path)?;
        let digest = proposal.packet.fingerprint()?;
        let call = Call {
            id: format!("source-review-{}", uuid::Uuid::new_v4()),
            execution_id: None,
            name: "write_draft".into(),
            arguments: serde_json::to_string(&proposal.args)?,
        };
        let scopes = rt.design_bindings(s, &proposal.packet, &proposal.args)?;
        let preview = DraftPreview::new(w, &call, &proposal.args, &proposal.packet, false)?;
        let b = &s.phase.sizing[&proposal.key];
        let open = &b.scope.sibling.as_ref().unwrap().0;
        let notice = format!(
            "{}\nRetain only this published expectation for unchanged work: {}\nOriginal evidence: {}\nStill unresolved: {}. No assignment or approval. If scope, effort or dependencies changed, stop and request a new decision.\n",
            preview.text, b.scope.line, b.publication.0, open
        );

        Ok(Self {
            proposal,
            call,
            digest,
            scopes,
            preview: preview.text,
            notice,
        })
    }

    fn preview_message(&self, token: &str) -> String {
        let notice = &self.notice;
        format!(
            "{notice}No draft changed. To discard repeat with --accept-source cancel. To accept these exact source changes and retain the shown expected effort, repeat with --accept-source {token}"
        )
    }

    fn recheck(&self, s: &Session, w: &Workspace) -> Result<Proposed> {
        let proposal = &self.proposal;
        let path = &proposal.packet.path;
        let fresh = s.source_proposal(w, path)?;
        ensure!(
            fresh.context == proposal.context
                && fresh.before == proposal.before
                && fresh.packet.fingerprint()? == self.digest
                && DraftPreview::new(w, &self.call, &fresh.args, &fresh.packet, false)?.text
                    == self.preview,
            "Inputs changed during source review"
        );

        Ok(fresh)
    }

    // Preview and confirmation must independently derive identical proof.
    fn proof(&self, rt: &Runtime, s: &Session) -> Result<Journal> {
        let proposal = &self.proposal;
        let path = &proposal.packet.path;
        let last = s.draft_reviews.last().context("Missing review")?;
        ensure!(
            last.call_id.starts_with("source-review-")
                && last.state == "completed"
                && last.outcome == Some(grounding::ReviewOutcome::Supported)
                && last.packet_sha256 == self.digest
                && last.packet.fingerprint()? == self.digest
                && last.execution_scopes == self.scopes
                && rt.design_bindings(s, &proposal.packet, &proposal.args)? == self.scopes,
            "Missing or stale source review"
        );
        ensure!(
            last.execution_id.is_none()
                && s.phase
                    .source_review
                    .as_ref()
                    .is_none_or(|(target, execution)| target == path && execution == &last.call_id),
            "Invalid source review execution"
        );
        s.replay_support(&proposal.packet, &last.call_id, &self.scopes)?;
        let token = hash(&serde_json::to_vec(&(
            &proposal.context,
            &proposal.before,
            &self.digest,
            &self.notice,
            &last.call_id,
            last.request_number,
        ))?);

        let fresh = self.recheck(s, &rt.workspace)?;
        Ok(Journal {
            acceptance: Acceptance {
                question: fresh.key.clone(),
                original: s.phase.sizing[&fresh.key].clone(),
                path: path.to_owned(),
                before: fresh.before,
                after: fresh.packet.candidate_sha256,
                review: last.call_id.clone(),
                confirmation: token,
                draft_checkpoint: None,
            },
            packet: self.digest.clone(),
            basis: "scope-v1:".into(),
        })
    }
}

impl Session {
    // A completed observation alone may belong to a cancelled or applied preview.
    fn awaiting_source_preview(&self) -> Option<(&str, &str)> {
        let (path, execution) = self.phase.source_review.as_ref()?;
        let last = self
            .draft_reviews
            .iter()
            .rev()
            .find(|r| r.call_id == *execution)?;
        (last.outcome == Some(grounding::ReviewOutcome::Supported)).then_some((path, execution))
    }
}

impl Runtime {
    pub(super) async fn propose_source(&self, s: &mut Session, path: &str) -> Result<String> {
        let mut draft = Draft::prepare(self, s, path)?;
        // Reopening a pending preview must not allocate a new reviewer call.
        // A cancelled preview has no token and a later proposal is a new operation.
        if let Some((target, token)) = &s.phase.source_preview {
            ensure!(
                target == path && draft.proof(self, s)?.acceptance.confirmation == *token,
                "Source preview changed. Cancel the pending preview before reviewing again"
            );
            return Ok(draft.preview_message(token));
        }
        // Resume the same repair allowance across CLI processes. Bind it to
        // the source-only checks which are outside the ordinary packet.
        let identity = hash(&serde_json::to_vec(&(
            &draft.proposal.context,
            &draft.proposal.before,
            &draft.digest,
            &draft.preview,
            &draft.scopes,
        ))?);
        let prefix = format!("source-review-{identity}-");
        if let Some((target, execution)) = s.awaiting_source_preview() {
            self.require_current_source_session(s)?;
            ensure!(
                target == path && execution.starts_with(&prefix),
                "Source review changed. Cancel the pending review before reviewing again"
            );
        } else {
            self.request_source_support(s, &mut draft, &prefix).await?;
        }
        let token = draft.proof(self, s)?.acceptance.confirmation;
        let mut next = s.clone();
        next.phase.source_review = None;
        next.phase.source_preview = Some((path.to_owned(), token.clone()));
        self.save(&next)?;
        *s = next;
        Ok(draft.preview_message(&token))
    }

    async fn request_source_support(
        &self,
        s: &mut Session,
        draft: &mut Draft,
        prefix: &str,
    ) -> Result<()> {
        draft.call.id = if let Some((target, execution)) = &s.phase.source_review {
            ensure!(
                target == &draft.proposal.packet.path && execution.starts_with(prefix),
                "Pending source review changed. Use --accept-source cancel before replanning."
            );
            execution.clone()
        } else {
            format!("{prefix}{}", uuid::Uuid::new_v4())
        };
        // Persist intent alongside the observations. Only a completed support
        // can finish this handoff. Saving or cancelling the preview consumes it.
        s.phase.source_review = Some((draft.proposal.packet.path.clone(), draft.call.id.clone()));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let first = self
            .review_draft(
                s,
                &draft.call,
                &draft.proposal.packet,
                &tx,
                &cancel,
                &cancel,
            )
            .await;
        let review = match first {
            Err(e) if grounding::repairable(&e) => {
                draft
                    .recheck(s, &self.workspace)
                    .context("Inputs changed before source review repair")?;
                self.review_draft(
                    s,
                    &draft.call,
                    &draft.proposal.packet,
                    &tx,
                    &cancel,
                    &cancel,
                )
                .await?
            }
            other => other?,
        }
        .context("Source review paused")?;
        ensure!(
            matches!(review.decision, grounding::Decision::Supported),
            "Source review needs revision or a decision: {:?}",
            review.findings
        );
        Ok(())
    }

    pub(super) fn confirm_source(
        &self,
        s: &mut Session,
        path: &str,
        confirmed: &str,
    ) -> Result<String> {
        self.require_current_source_session(s)?;
        if confirmed == "cancel" {
            ensure!(
                s.phase
                    .source_preview
                    .as_ref()
                    .is_some_and(|(p, _)| p == path)
                    || s.phase
                        .source_review
                        .as_ref()
                        .is_some_and(|(p, _)| p == path),
                "No matching source preview"
            );
            let mut next = s.clone();
            next.phase.source_review = None;
            next.phase.source_preview = None;
            self.save(&next)?;
            *s = next;
            return Ok("Source preview cancelled. No draft changed.".into());
        }

        let mut journal = Draft::prepare(self, s, path)?.proof(self, s)?;
        ensure!(
            journal.acceptance.confirmation == confirmed
                && s.phase
                    .source_preview
                    .as_ref()
                    .is_some_and(|(p, t)| p == path && t == confirmed),
            "Source preview changed. Review again"
        );
        let mut staged = s.clone();

        // Freeze chronology with the confirmed intent, before replacement.
        // Recovery must never move the checkpoint past an intervening write.
        journal.acceptance.draft_checkpoint = s.draft_checkpoint(&self.store, path).ok();
        staged.phase.source_journal = Some(journal);
        let stamp = staged.recovery_stamp(&self.workspace, path)?;
        staged.phase.source_journal.as_mut().unwrap().basis = stamp;
        self.save(&staged)?;
        *s = staged;
        self.recover_source(s, path, Some(confirmed))
    }
}
// Persist the approved intent before replacement. The candidate bytes and all
// source pins already live in the matching completed review observation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::runtime::grilling) struct Journal {
    acceptance: Acceptance,
    packet: String,
    basis: String,
}

impl Journal {
    // Only a durable confirmation can authorize the v0.2.2 digest-only
    // rendering. Derive its bytes from the verified predecessor and the
    // freshly authorized source rows, never from proposed replacement text.
    fn matches_replacement(&self, w: &Workspace, fresh: Proposed, reviewed: &str) -> Result<bool> {
        if fresh.before != self.acceptance.before || fresh.key != self.acceptance.question {
            return Ok(false);
        }
        if fresh.packet.candidate == reviewed {
            return fresh.packet.matches_recorded_digest(&self.packet);
        }
        let (mut meta, body) =
            crate::workspace::parse_note(tools::string(&fresh.args, "content")?)?;
        let (updated, _) = crate::workspace::parse_note(&fresh.packet.candidate)?;
        meta["sources"] = updated["sources"].clone();
        let legacy = note(meta, &body)?;
        Ok(legacy == reviewed
            && grounding::Packet::from_candidate(w, &fresh.args, legacy)?
                .matches_recorded_digest(&self.packet)?)
    }
}

impl Session {
    fn recovery_stamp(&self, w: &Workspace, path: &str) -> Result<String> {
        let journal = self
            .phase
            .source_journal
            .as_ref()
            .context("Missing approved application")?;
        let mut session = self.clone();
        session
            .phase
            .source_journal
            .as_mut()
            .context("Missing approved application")?
            .basis
            .clear();
        let r = records::Records::for_edit(w)?;
        let latest = self.draft_reviews.last().context("Missing review")?;
        let scoped = journal.basis.starts_with("scope-v1:");
        let mut pins = if scoped {
            let mut pins = self
                .evaluate_work(&r, Purpose::Recover(&journal.acceptance.question))?
                .pins;
            ensure!(
                pins.remove(path).is_some(),
                "Target no longer belongs to the reviewed handoff"
            );
            pins
        } else {
            // Old journals must match their original, broader stamp exactly.
            BTreeMap::new()
        };
        let target = records::read(w, path)?;
        for d in &r.active {
            if d.path != path
                && ((!scoped && d.kind == "question")
                    || d.path.starts_with("00_Governance/")
                    || d.id == target.id)
            {
                pins.insert(d.path.clone(), d.hash.clone());
            }
        }
        for (path, sha) in latest.packet.pins() {
            ensure!(
                crate::sources::citation_digest(w, path)? == *sha,
                "Reviewed input changed: {path}"
            );
        }
        let baseline = crate::draft_preview::baseline_digest(&r, &latest.packet)?;
        let digest = hash(&serde_json::to_vec(&(session, pins, baseline))?);
        Ok(if scoped {
            format!("scope-v1:{digest}")
        } else {
            digest
        })
    }
}

impl Runtime {
    pub(super) fn recover_source(
        &self,
        s: &mut Session,
        path: &str,
        confirmed: Option<&str>,
    ) -> Result<String> {
        let result = confirmed
            .context("Resume using the same --accept-source token")
            .and_then(|token| self.commit_source_review(s, path, token));
        result.with_context(|| {
            let state = match &s.phase.source_journal {
                None => "No pending journal",
                Some(journal) => {
                    let a = &journal.acceptance;
                    match self.workspace.read(&a.path).map(|t| hash(t.as_bytes())) {
                        Ok(h) if h == a.before => "Original draft still present",
                        Ok(h) if h == a.after => "Reviewed draft already written, confirmation still pending",
                        _ => "Target missing or changed",
                    }
                }
            };
            format!("{state}. Check the original target, pending questions and pinned inputs before retrying the same confirmation")
        })
    }

    // A retained session can predate a cancellation or a completed retry.
    // Never replace the durable preview or journal with that older copy.
    fn require_current_source_session(&self, s: &Session) -> Result<()> {
        let saved: Session = self.store.load(&s.id)?;
        ensure!(
            serde_json::to_value(saved)? == serde_json::to_value(s)?,
            "Source session changed. Reload the session before continuing"
        );
        Ok(())
    }

    fn commit_source_review(&self, s: &mut Session, path: &str, confirmed: &str) -> Result<String> {
        let w = &self.workspace;
        let journal = s
            .phase
            .source_journal
            .as_ref()
            .context("No source application pending")?;
        let a = &journal.acceptance;
        let last = s.draft_reviews.last().context("Missing source review")?;
        self.require_current_source_session(s)?;
        ensure!(
            a.path == path
                && a.confirmation == confirmed
                && a.review == last.call_id
                && last.packet_sha256 == journal.packet
                && draft_history::supported_response(last, path, &a.after)?
                && s.source_journal_dispatch(last)?
                && s.phase.source_preview.as_ref()
                    == Some(&(path.to_string(), confirmed.to_string()))
                && !s
                    .phase
                    .source_acceptances
                    .iter()
                    .any(|r| r.review == a.review)
                && s.recovery_stamp(w, path)? == journal.basis,
            "Source journal, session or reviewed evidence changed. Stop and reconcile"
        );
        ensure!(
            last.execution_id.is_none(),
            "Invalid source review execution"
        );
        last.packet.confirmed_source_support(
            &s.review_chain(&a.review)?,
            &last.execution_scopes,
            s.review_boundary(),
            &journal.packet,
        )?;
        let mut next = s.clone();
        next.phase.source_preview = None;
        next.phase.source_journal = None;
        let basis = next
            .phase
            .sizing
            .get_mut(&a.question)
            .context("Missing estimate basis")?;
        ensure!(
            serde_json::to_value(&*basis)? == serde_json::to_value(&a.original)?,
            "Changed estimate receipt"
        );
        if basis.scope.packages().any(|p| p == path) {
            let d = records::parse_document(path, &last.packet.candidate)?;
            basis.scope.pins.insert(path.to_owned(), a.after.clone());
            basis
                .scope
                .scope_pins
                .insert(path.to_owned(), semantic_pin(&d)?);
        }
        next.phase.source_acceptances.push(a.clone());
        let dest = w.path(path)?;
        let current = hash(w.read(path)?.as_bytes());
        if current == a.before {
            let mut original = s.clone();
            original.phase.source_journal = None;
            crate::workspace::atomic_write_with(&dest, last.packet.candidate.as_bytes(), |_| {
                let checked = original.source_proposal(w, path)?;
                ensure!(
                    journal.matches_replacement(w, checked, &last.packet.candidate)?,
                    "Review changed before source replacement"
                );
                crate::draft_lifecycle::before_replace(w, path)
            })?;
        }
        ensure!(
            w.read(path)? == last.packet.candidate && s.recovery_stamp(w, path)? == journal.basis,
            "Unexpected source target or inputs. No renewal recorded"
        );
        next.estimate_update(w, &a.question, UPDATE)?;
        self.save(&next).context("Draft written; source confirmation pending. Retry with the same --review-source and --accept-source")?;
        let after = a.after.clone();
        *s = next;
        Ok(format!(
            "Reviewed {path} {after}. Recheck pm validate source_review.frontier and coverage. After all relevant reviews, return with --independent."
        ))
    }
}
