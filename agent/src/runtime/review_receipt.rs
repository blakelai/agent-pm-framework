//! Join the original request reservation to the observation before deciding
//! whether another request, a preview, or a write is possible.
use super::*;
use crate::budget::{ReviewDispatch, State};

impl Session {
    pub(super) fn review_boundary(&self) -> usize {
        self.steering
            .last()
            .map_or(0, |r| r.requests_before_correction)
    }

    // Exclude the response, which does not exist at reservation time. Replay
    // validates it independently against the live packet and the saved verdict.
    fn dispatch_digest(&self, r: &grounding::Observation) -> Result<String> {
        let selected = self
            .operation
            .as_ref()
            .and_then(|op| op.selection.as_ref().map(|selection| (op.start, selection)));
        self.dispatch_digest_for(r, selected)
    }

    fn dispatch_digest_for(
        &self,
        r: &grounding::Observation,
        selected: Option<(usize, &decision_draft::Selection)>,
    ) -> Result<String> {
        let t = r.terminal.as_ref().context("Missing review terminal")?;
        Ok(hash(&serde_json::to_vec(&(
            &self.id,
            selected,
            r.request_number,
            &r.call_id,
            &r.execution_id,
            &r.authorization_sha256,
            &r.packet_sha256,
            &r.execution_scopes,
            r.wire_format,
            t.required,
            t.attempt,
            &t.transport.protocol,
            &t.transport.context_sha256,
        ))?))
    }

    // A later operation may have replaced the selection that was hashed
    // at dispatch. Resolve it by the original native execution position.
    pub(super) fn completed_dispatch(&self, r: &grounding::Observation) -> Result<bool> {
        let Some(index) = r.request_number.checked_sub(1) else {
            return Ok(false);
        };
        let Some(ledger) = &self.request_ledger else {
            return Ok(false);
        };
        let Some(row) = ledger.requests.get(index) else {
            return Ok(false);
        };
        if !matches!(row.state, State::Completed)
            || row.terminal.is_some()
            || self
                .draft_reviews
                .iter()
                .filter(|other| other.request_number == r.request_number)
                .count()
                != 1
        {
            return Ok(false);
        }
        let selected = if let Some(id) = &r.execution_id {
            let Some(position) = self.execution_index(id) else {
                return Ok(false);
            };
            if self.tool_execution_at(position, &r.call_id) != Some(id.as_str()) {
                return Ok(false);
            }
            self.selection_at(position)
        } else {
            None
        };
        // Pre-v0.2.8 has a completed request but no independent reviewer
        // reservation, terminal or authorization. Never downgrade a current
        // policy receipt or a request after reservations were introduced.
        let (Some(dispatch), Some(_)) = (&row.review, &r.terminal) else {
            return Ok(row.review.is_none()
                && r.terminal.is_none()
                && r.authorization_sha256.is_none()
                && (r.execution_id.is_some() || r.call_id.starts_with("source-review-"))
                && r.execution_scopes.iter().all(|scope| {
                    r.packet.path.starts_with("05_Backlog/")
                        && scope["kind"] == "pbi"
                        && scope["target"] == r.packet.path
                })
                && ledger.requests[..index].iter().all(|a| a.review.is_none())
                && r.packet.matches_previous_digest(&r.packet_sha256)?);
        };
        if dispatch.execution != r.local_id() {
            return Ok(false);
        }
        Ok(self.dispatch_digest_for(r, selected)? == dispatch.identity_sha256)
    }

    pub(super) fn bind_review_dispatch(&mut self) -> Result<()> {
        let r = self
            .draft_reviews
            .last()
            .context("Missing review reservation")?;
        let dispatch = ReviewDispatch {
            execution: r.local_id().to_owned(),
            identity_sha256: self.dispatch_digest(r)?,
        };
        let row = self
            .request_ledger
            .as_mut()
            .and_then(|l| l.requests.last_mut())
            .context("Missing request reservation")?;
        row.review = Some(dispatch);
        Ok(())
    }

    pub(super) fn review_chain(&self, execution: &str) -> Result<Vec<&grounding::Observation>> {
        let requests = self
            .request_ledger
            .as_ref()
            .map_or(&[][..], |l| l.requests.as_slice());
        // Older sessions recorded the author terminal but no independent
        // reviewer owner. Only calls issued since the last author response
        // belong to this dispatch. Earlier wire IDs can legitimately recur.
        if let Some(call) = self
            .pending
            .first()
            .filter(|call| call.local_id() == execution)
            && let Some(author) = requests.iter().rposition(|row| row.terminal.is_some())
        {
            ensure!(
                self.draft_reviews
                    .iter()
                    .filter(|r| r.call_id == call.id && r.request_number > author + 1)
                    .all(|r| r.execution_id == call.execution_id),
                "Review owner changed. Discard pending and re-plan."
            );
        }

        // Check both directions. A missing or renamed observation cannot
        // make the reserved execution look new. Other executions (including
        // later uses of the same provider call ID) own independent allowances.
        let mut bound = 0;
        for (i, row) in requests.iter().enumerate() {
            if let Some(dispatch) = &row.review
                && dispatch.execution == execution
            {
                let r = self
                    .draft_reviews
                    .iter()
                    .find(|r| r.request_number == i + 1)
                    .context("Missing reserved review observation. Discard pending and re-plan.")?;
                ensure!(
                    r.local_id() == execution
                        && self.dispatch_digest(r)? == dispatch.identity_sha256,
                    "Review dispatch changed. Discard pending and re-plan."
                );
                ensure!(
                    r.state != "completed" || matches!(row.state, State::Completed),
                    "Review request did not complete"
                );
                bound += 1;
            }
        }
        let mut chain = Vec::new();
        for r in self
            .draft_reviews
            .iter()
            .filter(|r| r.local_id() == execution)
        {
            if let Some(t) = &r.terminal {
                let row = r
                    .request_number
                    .checked_sub(1)
                    .and_then(|i| requests.get(i));
                ensure!(
                    t.attempt == chain.len() + 1
                        && row
                            .and_then(|a| a.review.as_ref())
                            .is_some_and(|d| d.execution == execution),
                    "Review attempt does not match its reservation"
                );
            } else {
                // Pre-terminal receipts retain their original JSON, including
                // when used to recover a previously confirmed source journal.
                ensure!(r.authorization_sha256.is_none(), "Missing review terminal");
            }
            chain.push(r);
        }
        ensure!(
            chain.iter().filter(|r| r.terminal.is_some()).count() == bound,
            "Missing or duplicated review attempt"
        );
        Ok(chain)
    }

    pub(super) fn resumable_selected_review(&self, call: &Call) -> bool {
        let Ok(chain) = self.review_chain(call.local_id()) else {
            return false;
        };
        let Some(review) = chain.last() else {
            return false;
        };
        if chain
            .iter()
            .any(|r| r.call_id != call.id || r.execution_id != call.execution_id)
        {
            return false;
        }
        // A failed preflight can replace LimitReached with Failed before
        // the pending tool is inspected. Re-enter only to reuse proven support.
        // The live selection, guidance, pins and tool ledger are checked on run.
        if review.state == "completed" {
            return review.outcome == Some(grounding::ReviewOutcome::Supported)
                && matches!(
                    review.packet.review_step(
                        &chain,
                        &review.execution_scopes,
                        self.review_boundary()
                    ),
                    Ok(grounding::ReviewStep::Reuse(_))
                );
        }
        chain.len() == 1
            && review.state == "failed"
            && review.review.is_none()
            && matches!(
                review.outcome,
                Some(
                    grounding::ReviewOutcome::InvalidResponse
                        | grounding::ReviewOutcome::ProviderFailure
                )
            )
    }

    // v0.2.7 could issue more than two reviews. Only a preview which
    // already exists may consume that history. Never shorten the chain
    // presented to the request planner or give it another attempt.
    fn legacy_preview_support(
        &self,
        packet: &grounding::Packet,
        chain: &[&grounding::Observation],
        scopes: &[Value],
    ) -> Result<()> {
        let (last, earlier) = chain.split_last().context("Missing preview evidence")?;
        let requests = &self
            .request_ledger
            .as_ref()
            .context("Missing preview request history")?
            .requests;
        let start = chain[0]
            .request_number
            .checked_sub(1)
            .context("Invalid preview request")?;
        ensure!(
            start > 0
                && start < requests.len()
                && (requests[start - 1].terminal.is_some()
                    || self
                        .draft_reviews
                        .iter()
                        .any(|r| r.request_number == start && r.local_id() != last.local_id())),
            "Missing original preview dispatch"
        );
        for (offset, r) in chain.iter().enumerate() {
            let row = requests
                .get(start + offset)
                .context("Missing preview request")?;
            ensure!(
                r.request_number == start + offset + 1
                    && r.call_id == last.call_id
                    && r.execution_id == last.execution_id
                    && r.terminal.is_none()
                    && r.authorization_sha256.is_none()
                    && row.review.is_none()
                    && row.terminal.is_none(),
                "Invalid legacy preview chronology"
            );
            if offset < earlier.len() {
                r.verify_legacy_failure(packet, &row.state)?;
                ensure!(
                    !matches!(
                        packet.review_step(&[r], scopes, self.review_boundary())?,
                        grounding::ReviewStep::Reuse(_)
                    ),
                    "Unexpected prior completed review"
                );
            } else {
                ensure!(
                    matches!(row.state, State::Completed)
                        && r.state == "completed"
                        && r.outcome == Some(grounding::ReviewOutcome::Supported)
                        && matches!(
                            packet.review_step(&[r], scopes, self.review_boundary())?,
                            grounding::ReviewStep::Reuse(_)
                        ),
                    "Missing completed legacy support"
                );
            }
        }
        Ok(())
    }

    pub(super) fn replay_support(
        &self,
        packet: &grounding::Packet,
        execution: &str,
        scopes: &[Value],
    ) -> Result<()> {
        let chain = self.review_chain(execution)?;
        if self.draft_preview.is_some()
            && chain
                .last()
                .is_some_and(|r| r.terminal.is_none() && r.execution_id.is_some())
        {
            return self.legacy_preview_support(packet, &chain, scopes);
        }
        let grounding::ReviewStep::Reuse(review) =
            packet.review_step(&chain, scopes, self.review_boundary())?
        else {
            bail!("Missing completed review. Discard the pending preview and re-plan.");
        };
        ensure!(
            matches!(review.decision, grounding::Decision::Supported),
            "Missing supported review"
        );
        Ok(())
    }
}
