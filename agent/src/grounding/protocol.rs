//! Classify reviewer output. Transport, interruption and request limits belong to Runtime.
use super::*;

/// The invalid response stays intact in the observation. This diagnosis
/// conveys only schema coordinates, never reviewer-authored feedback.
#[derive(Debug)]
struct AssessmentFields(Vec<usize>);
impl std::fmt::Display for AssessmentFields {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Unexpected assessment properties at zero-based indices {:?}. Regenerate the complete review using exactly the schema fields.",
            self.0
        )
    }
}
impl std::error::Error for AssessmentFields {}

pub(crate) fn repairable(error: &anyhow::Error) -> bool {
    error.is::<ContractConflict>() || error.is::<AssessmentFields>()
}

// Only an isolated shape defect qualifies. The temporary view can disqualify
// a retry, never produce a receipt. The observation keeps the original bytes.
pub(super) fn diagnose(
    packet: &Packet,
    schema: &Value,
    mut view: Value,
    format: WireFormat,
) -> Option<anyhow::Error> {
    use jsonschema::error::ValidationErrorKind;
    let meta = parse_note(&packet.candidate).ok()?.0;
    if view["decision"] != "supported"
        || packet.partial_line.is_some()
        || meta.get("pending_decisions").is_some()
        || meta.get("capacity_source").is_some()
        || scoped_packages(&meta).is_some()
        || meta["advisory_only"] == true
    {
        return None;
    }
    let validator = jsonschema::validator_for(schema).ok()?;
    let mut defects = Vec::new();
    for error in validator.iter_errors(&view) {
        let ValidationErrorKind::AdditionalProperties { unexpected } = error.kind else {
            return None;
        };
        let index: usize = error
            .instance_path
            .to_string()
            .strip_prefix("/assessments/")?
            .parse()
            .ok()?;
        defects.push((index, unexpected));
    }
    let mut indices = Vec::new();
    for (index, fields) in defects {
        let item = view["assessments"].get_mut(index)?.as_object_mut()?;
        for field in fields {
            item.remove(&field)?;
        }
        indices.push(index);
    }
    if indices.is_empty() || !validator.is_valid(&view) {
        return None;
    }
    // Run every semantic check, including evidence-specific conflicts. A
    // good original must not mask another locator outside a decision body.
    format.canonicalize(packet, &mut view).ok()?;
    if view.get("decision_impact").is_some() {
        return None;
    }
    let diagnostic = check_review(packet, view).ok()?;
    if diagnostic
        .assessments
        .iter()
        .flat_map(|a| &a.evidence)
        .all(|e| packet.independent_quote(e, false))
    {
        Some(AssessmentFields(indices).into())
    } else {
        None
    }
}

impl Review {
    fn outcome(&self) -> ReviewOutcome {
        match self.decision {
            Decision::Supported => ReviewOutcome::Supported,
            Decision::NeedsClarification => ReviewOutcome::HumanDecision,
            Decision::ReviseDraft => ReviewOutcome::RevisionRequired,
        }
    }
}

pub(crate) enum ReviewStep<'a> {
    Request,
    Repair(String),
    Reuse(&'a Review),
}

impl Packet {
    /// A single execution has one repair allowance across all defect types.
    /// Even an interrupted second dispatch consumes it.
    pub(crate) fn review_step<'a>(
        &self,
        observations: &'a [Observation],
        execution: &str,
        scopes: &[Value],
        reviewed_after: usize,
    ) -> Result<ReviewStep<'a>> {
        let digest = self.fingerprint()?;
        let mut prior = observations
            .iter()
            .filter(|r| r.execution_id.as_deref().unwrap_or(&r.call_id) == execution);
        let current = |r: &Observation| {
            r.packet_sha256 == digest
                && r.execution_scopes == scopes
                && r.request_number > reviewed_after
        };
        let mut attempts = prior.clone();
        let Some(first) =
            attempts.find(|r| r.contract_repair.is_some() || !r.conflicting_units.is_empty())
        else {
            return match prior.rfind(|r| current(r) && r.state == "completed") {
                Some(saved) => Ok(ReviewStep::Reuse(
                    saved.review.as_ref().context("Missing completed review")?,
                )),
                None => Ok(ReviewStep::Request),
            };
        };
        ensure!(
            current(first)
                && first.packet.fingerprint()? == digest
                && first.candidate_sha256 == self.candidate_sha256,
            "Review packet, steering or execution scope changed. Discard the pending draft and re-plan."
        );
        let feedback = first.verify_repair(self)?;
        ensure!(
            first.state == "failed"
                && first.outcome == Some(ReviewOutcome::InvalidResponse)
                && first.review.is_none(),
            "Invalid repair observation"
        );
        let Some(retry) = attempts.next() else {
            return Ok(ReviewStep::Repair(format!(
                "One contract repair. {feedback} Reassess every unit of the unchanged packet under the same policy. Findings must correspond exactly to needs_clarification units. Never infer missing facts, drop real gaps or assume approval. Return one complete review."
            )));
        };
        ensure!(
            attempts.next().is_none()
                && retry.state == "completed"
                && current(retry)
                && retry.packet.fingerprint()? == digest
                && retry.candidate_sha256 == self.candidate_sha256
                && retry.request_number > first.request_number
                && retry.contract_repair.is_none(),
            "Grounding contract repair already attempted; discard the pending draft and re-plan"
        );
        Ok(ReviewStep::Reuse(retry.replay(self)?))
    }

    // Reconstruct a lost preview only from a complete, verified execution.
    // This path must never dispatch, even if the history is incomplete.
    pub(crate) fn verify_support(
        &self,
        observations: &[Observation],
        execution: &str,
        scopes: &[Value],
        reviewed_after: usize,
    ) -> Result<()> {
        let last = observations.last().context("Missing source review")?;
        ensure!(
            last.call_id == execution && last.candidate_sha256 == self.candidate_sha256,
            "Superseded source review"
        );
        let attempts: Vec<_> = observations
            .iter()
            .filter(|r| r.call_id == execution || r.execution_id.as_deref() == Some(execution))
            .collect();
        ensure!(
            attempts.iter().all(|r| r.execution_id.is_none()),
            "Invalid source review execution"
        );
        match attempts.as_slice() {
            [single] => {
                single.replay(self)?;
            }
            [first, _] if first.contract_repair.is_some() => {} // review_step replays both
            _ => anyhow::bail!("Invalid source review history"),
        }
        let ReviewStep::Reuse(review) =
            self.review_step(observations, execution, scopes, reviewed_after)?
        else {
            anyhow::bail!("Incomplete source review")
        };
        ensure!(
            matches!(review.decision, Decision::Supported),
            "Missing source support"
        );
        Ok(())
    }
}

impl Observation {
    // Restricted reviews with blank evidence may still request a wording
    // correction. Replay only this precise failure, never a generic error.
    pub(crate) fn replays_rejected_wording(&self, packet: &Packet) -> Result<bool> {
        Ok(self.state == "failed"
            && self.outcome == Some(ReviewOutcome::InvalidResponse)
            && self.review.is_none()
            && parse_calls(packet, &self.saved_calls()?, self.wire_format)
                .is_err_and(|error| error.is::<RejectedWording>()))
    }

    pub(crate) fn replay(&self, packet: &Packet) -> Result<&Review> {
        let review = self.review.as_ref().context("Missing completed review")?;
        let replay = parse_calls(packet, &self.saved_calls()?, self.wire_format).map_err(|_| {
            anyhow::anyhow!(
                "Saved review response is invalid; discard the pending draft and re-plan"
            )
        })?;
        ensure!(
            self.outcome == Some(replay.outcome())
                && serde_json::to_value(&replay)? == serde_json::to_value(review)?,
            "Saved review does not match its response"
        );
        Ok(review)
    }

    // Existing evidence-specific markers retain their wire representation.
    // A shape diagnosis alone cannot distinguish two different bad responses.
    fn repair_marker(&self, error: &anyhow::Error) -> Option<String> {
        if matches!(
            error.downcast_ref::<ContractConflict>(),
            Some(ContractConflict::PartialOverlap(..))
        ) {
            return Some(format!(
                "partial-overlap-v1:{}",
                hash(self.response.as_ref()?.to_string().as_bytes())
            ));
        }
        if error.is::<AssessmentFields>() {
            return Some(format!(
                "assessment-fields-v1:{}",
                hash(self.response.as_ref()?.to_string().as_bytes())
            ));
        }
        error
            .downcast_ref::<ContractConflict>()
            .map(ToString::to_string)
    }

    pub(crate) fn assess(&mut self, completion: &Completion) -> Result<Review> {
        self.response = Some(json!({"text":completion.text,"calls":completion.calls}));
        match parse_calls(&self.packet, &completion.calls, self.wire_format) {
            Ok(review) => {
                self.state = "completed".into();
                self.outcome = Some(review.outcome());
                self.review = Some(review.clone());
                Ok(review)
            }
            Err(error) => {
                self.contract_repair = self.repair_marker(&error);
                Err(error)
            }
        }
    }

    fn saved_calls(&self) -> Result<Vec<crate::provider::Call>> {
        Ok(serde_json::from_value(
            self.response.as_ref().context("Missing original review")?["calls"].clone(),
        )?)
    }

    /// Older sessions may carry a repair marker from before prerequisite
    /// validation. Only the original wire response can establish eligibility.
    fn verify_repair(&self, packet: &Packet) -> Result<String> {
        let calls = self.saved_calls()?;
        let error = parse_calls(packet, &calls, self.wire_format)
            .err()
            .context("Expected a contradictory review")?;
        ensure!(
            self.contract_repair.is_some() && self.contract_repair == self.repair_marker(&error),
            "Saved review is ineligible for repair: {error}"
        );
        let mut feedback = error.to_string();
        if matches!(
            error.downcast_ref::<ContractConflict>(),
            Some(ContractConflict::DecisionLines(_))
        ) {
            // Only relay numeric locators from the already schema-checked response.
            // No model-authored text, rejected decision spans or inferred corrections.
            let original: Value = serde_json::from_str(&calls[0].arguments)?;
            let bodies = packet.decision_bodies();
            let mut rows = Vec::new();
            for unit in original["assessments"]
                .as_array()
                .context("Missing assessments")?
            {
                for span in unit["evidence"]
                    .as_array()
                    .context("Missing evidence list")?
                {
                    let source = span["source_id"].as_u64().context("Missing source ID")?;
                    if !bodies.iter().any(|b| b.source_id as u64 == source) {
                        rows.push(json!([
                            unit["unit_id"],
                            source,
                            span["start_line"],
                            span["end_line"]
                        ]));
                    }
                }
            }
            feedback.push_str(" Keep the printed physical line numbers, including blank rows. Never renumber by nonblank text or cite a blank row alone. Recheck all evidence; retain unchanged citations wherever supported.");
            if !rows.is_empty() && rows.len() <= 128 {
                feedback.push_str(&format!(" Prior non-decision locators [unit,source,start,end] for comparison only, not proof: {}",Value::Array(rows)));
            }
        }
        Ok(feedback)
    }
}
