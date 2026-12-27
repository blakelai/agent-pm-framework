//! A selected operation outlives any one author response. Keep only references
//! to rejected attempts here. The native observations own packets and evidence.
use super::*;

const MAX_REVISION_REQUESTS: usize = 3;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct NegativeReview {
    execution: String,
    context: String,
    // Every entry in the old revisions list was a correction request.
    #[serde(default)]
    disposition: Disposition,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
enum Disposition {
    #[default]
    Revision,
    Blocked,
}

impl continuation::Operation {
    fn revisions(&self) -> impl Iterator<Item = &NegativeReview> {
        self.negative_reviews
            .iter()
            .filter(|r| matches!(r.disposition, Disposition::Revision))
    }

    pub(super) fn rejected(&self, execution: &str, context: &str) -> bool {
        self.paused_review.as_deref() == Some(context)
            || self
                .negative_reviews
                .iter()
                .any(|r| r.execution == execution && r.context == context)
    }
}

pub(super) enum Step {
    Rejected(Readiness),
    Text(Readiness),
    InvalidCandidate,
    RepeatedDiscovery,
}

pub(super) enum Flow {
    Resample,
    Pause,
}

impl Session {
    pub(super) fn await_confirmation(&mut self, preview: DraftPreview) {
        if let Some(op) = &mut self.operation {
            op.pause = None;
        }
        self.draft_preview = Some(preview);
        self.status = Status::WaitingDraftReview;
    }

    pub(super) fn exhausted(&self) -> bool {
        self.operation.as_ref().is_some_and(|op| {
            op.selection.is_some() && op.revisions().count() >= MAX_REVISION_REQUESTS
        })
    }

    pub(super) fn check_revision_pins(&self, w: &Workspace) -> Result<Option<&grounding::Packet>> {
        let mut latest = None;
        for revision in self
            .operation
            .as_ref()
            .context("Missing operation")?
            .revisions()
        {
            let observation = self
                .draft_reviews
                .iter()
                .rev()
                .find(|r| r.execution_id.as_ref() == Some(&revision.execution))
                .context("Missing revision evidence")?;
            ensure!(
                grilling::adoption::current_pins(w, observation),
                "Revision evidence changed. Check original sources and select again."
            );
            latest = Some(&observation.packet);
        }
        Ok(latest)
    }

    pub(super) fn advance(&mut self, step: Step, events: &UnboundedSender<Event>) -> Flow {
        let outcome = match step {
            Step::Rejected(outcome @ Readiness::ReviseRequired { .. }) if !self.exhausted() => {
                self.operation.as_mut().unwrap().pause = Some(outcome);
                return Flow::Resample;
            }
            Step::Rejected(Readiness::ReviseRequired { findings, .. }) => Readiness::NoProgress {
                next: format!(
                    "Revision limit reached. Inspect the evidence and select again before another review. {}",
                    json!(findings)
                ),
            },
            Step::Rejected(stop) | Step::Text(stop @ Readiness::NeedsPreparation { .. }) => stop,
            Step::Text(_) => match self.operation.as_ref().and_then(|op| op.pause.clone()) {
                Some(required @ (Readiness::ReviseRequired { .. } | Readiness::NeedsDecision { .. })) => required,
                _ => Readiness::NoProgress {
                    next: "No preview or save. Check the selected evidence and use /continue to resume this draft or enter a separate request.".into(),
                },
            },
            Step::InvalidCandidate => Readiness::Unsupported {
                next: "No draft preview. Check the tool result and current scope before continuing.".into(),
            },
            Step::RepeatedDiscovery => Readiness::NoProgress {
                next: "Repeated discovery returned no new information. Check the selected sources and scope before continuing.".into(),
            },
        };
        self.pause_for_readiness(outcome, events);
        Flow::Pause
    }

    pub(super) fn reject_candidate(
        &mut self,
        system: &str,
        call: &Call,
        outcome: Readiness,
        record: impl FnOnce(&mut Vec<Value>, &Call, &str),
        events: &UnboundedSender<Event>,
    ) -> Result<Flow> {
        let context = self.review_context(system, call.local_id())?;
        let op = self.operation.as_mut().unwrap();
        let (disposition, result) = match &outcome {
            Readiness::ReviseRequired { findings, next } => (
                Disposition::Revision,
                json!({"status":"revision_required","findings":findings,"instruction":next}),
            ),
            _ => (Disposition::Blocked, json!({"readiness":outcome})),
        };
        op.negative_reviews.push(NegativeReview {
            execution: call.local_id().into(),
            context,
            disposition,
        });
        record(&mut self.history, call, &result.to_string());
        self.pending.remove(0);
        Ok(self.advance(Step::Rejected(outcome), events))
    }
}

// Both protocols share the same stop rules. A provider failure exits through
// run_controlled without consuming the operation. Tools reenter the executor.
pub(super) enum AuthorStep {
    Tools,
    EndTurn,
}

impl Runtime {
    pub(super) fn accept_author(
        &self,
        s: &mut Session,
        mut completion: crate::provider::Completion,
        events: &UnboundedSender<Event>,
    ) -> Result<AuthorStep> {
        s.record_tool_executions(&mut completion.calls)?;
        s.usage = completion.usage.clone();
        s.last_output = completion.text.clone();
        if self.config.active()?.protocol == crate::config::Protocol::ChatCompletions
            && !completion.reasoning.is_empty()
        {
            s.reasoning_summaries
                .insert(s.history.len(), completion.reasoning.clone());
        }
        self.provider.append_completion(&mut s.history, &completion);
        if completion.refused() {
            s.provider_stop(continuation::Stop::Refused);
            bail!("Provider refused this request. No automatic retry.");
        }
        s.pending = completion.calls;
        // Surface a clarification before executing any other calls in the same response.
        if let Some(pos) = s.pending.iter().position(|c| c.name == "ask_clarification") {
            let c = s.pending.remove(pos);
            s.pending.insert(0, c);
        }
        if !s.pending.is_empty() {
            return Ok(AuthorStep::Tools);
        }

        if s.selection().is_some() && s.last_output.trim().is_empty() {
            return Err(s.empty_response(true));
        }
        if let Some(selection) = s.selection() {
            s.advance(Step::Text(selection.discovery(&self.workspace)), events);
            return Ok(AuthorStep::EndTurn);
        }
        self.refresh_questions(s)?;
        s.status = if s.has_pending_decision(&self.workspace)? || !s.blocked_questions.is_empty() {
            Status::WaitingClarification
        } else if s.last_output.trim().is_empty() {
            return Err(s.empty_response(false));
        } else {
            Status::Completed
        };
        if s.status == Status::WaitingClarification {
            let _ = events.send(Event::Notice(
                "Open questions remain; run is not complete. Review Questions before continuing."
                    .into(),
            ));
        }
        Ok(AuthorStep::EndTurn)
    }
}

impl Session {
    fn empty_response(&mut self, selected: bool) -> anyhow::Error {
        self.provider_stop(continuation::Stop::Empty);
        let t = self
            .request_ledger
            .as_ref()
            .and_then(|l| l.requests.last()?.terminal.as_ref())
            .cloned()
            .unwrap_or_default();
        let guidance = if t.empty_streak > 1 {
            msg!(recovery.repeated)
        } else {
            msg!(recovery.resume)
        };
        anyhow::anyhow!(
            msg!(fmt recovery.no_output),
            if selected {
                msg!(recovery.empty_selected)
            } else {
                msg!(recovery.empty_response)
            },
            t.published,
            t.pending_targets,
            guidance,
            self.id
        )
    }
}
