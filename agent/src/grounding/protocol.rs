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
            include_str!("../../resources/prompts/reviewer/repair-fields.md"),
            indices = self.0
        )
    }
}
impl std::error::Error for AssessmentFields {}

pub(crate) fn mechanical_repair(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<eligibility::Fault>()
        .is_some_and(eligibility::Fault::repairable)
        || error.is::<AssessmentFields>()
        || matches!(
            error.downcast_ref::<Location>(),
            Some(Location::Lines {
                mechanical: true,
                ..
            })
        )
}

pub(crate) fn repairable(error: &anyhow::Error) -> bool {
    error.is::<ContractConflict>() || mechanical_repair(error)
}

// A malformed endpoint can hide other coordinates behind schema validation.
// Diagnose only an otherwise schema-valid packet. The temporary schema probe
// never enters the review parser or produces a positive assessment.
fn malformed_endpoints(
    packet: &Packet,
    validator: &jsonschema::Validator,
    original: &Value,
) -> Option<anyhow::Error> {
    let mut probe = original.clone();
    let mut bad = Vec::new();
    for (i, a) in probe
        .get_mut(packet.contract.rows())?
        .as_array_mut()?
        .iter_mut()
        .enumerate()
    {
        for (j, q) in a
            .get_mut("evidence")?
            .as_array_mut()?
            .iter_mut()
            .enumerate()
        {
            let obj = q.as_object_mut()?;
            for key in ["start_line", "end_line"] {
                if obj.get(key).and_then(Value::as_u64).unwrap_or_default() == 0 {
                    bad.push((i, j, key));
                    obj.insert(key.into(), json!(1));
                }
            }
        }
    }
    if bad.is_empty() || !validator.is_valid(&probe) {
        return None;
    }
    for &(i, j, key) in &bad {
        // Zero is never a valid physical row. Include the failing field and
        // gather all other bad ranges using the same digest and bounds checks.
        probe[packet.contract.rows()][i]["evidence"][j][key] = json!(0);
    }
    packet.contract.normalize(&mut probe).ok()?;
    let err = decode_sources(packet, &mut probe, &mut vec![]).err()?;
    let detail = format!(
        "Malformed endpoints (assessment index, evidence index, field) {bad:?}. Zero marks an invalid endpoint. {err}"
    );
    Some(err.context(ReviewFailure::Citation).context(detail))
}

// Only an isolated shape defect qualifies. The temporary view can disqualify
// a retry, never produce a receipt. The observation keeps the original bytes.
pub(super) fn diagnose(
    packet: &Packet,
    validator: &jsonschema::Validator,
    mut view: Value,
    format: WireFormat,
    policy: Interpretation,
) -> Option<anyhow::Error> {
    use jsonschema::error::ValidationErrorKind;
    if let Some(error) = malformed_endpoints(packet, validator, &view) {
        return Some(error);
    }
    let meta = parse_note(&packet.candidate).ok()?.0;
    if (if packet.contract == Contract::DocumentV3 {
        view["units"].as_array()?.iter().any(|u| {
            !matches!(
                u["status"].as_str(),
                Some("supported" | "structural" | "unknown")
            )
        })
    } else if packet.contract == Contract::DocumentV2 {
        !view["findings"].as_array().is_some_and(Vec::is_empty)
    } else {
        view["decision"] != "supported"
    }) || packet.partial_line.is_some()
        || meta.get("pending_decisions").is_some()
        || meta.get("capacity_source").is_some()
        || scoped_packages(&meta).is_some()
        || meta["advisory_only"] == true
    {
        return None;
    }
    let mut defects = Vec::new();
    for error in validator.iter_errors(&view) {
        let ValidationErrorKind::AdditionalProperties { unexpected } = error.kind else {
            return None;
        };
        let index: usize = error
            .instance_path
            .to_string()
            .strip_prefix(&format!("/{}/", packet.contract.rows()))?
            .parse()
            .ok()?;
        defects.push((index, unexpected));
    }
    let mut indices = Vec::new();
    for (index, fields) in defects {
        if packet.contract == Contract::DocumentV3
            && fields.iter().any(|k| {
                matches!(
                    k.as_str(),
                    "finding" | "findings" | "action" | "classification" | "decision"
                )
            })
        {
            return None;
        }
        let item = view[packet.contract.rows()]
            .get_mut(index)?
            .as_object_mut()?;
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
    let probe = if policy == Interpretation::PriorRepair {
        policy
    } else {
        Interpretation::RepairProbe
    };
    let diagnostic = match check_review(packet, view, probe) {
        Ok(review) => review,
        Err(error) if error.is::<Location>() && !repairable(&error) => return Some(error),
        Err(_) => return None,
    };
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
        observations: &[&'a Observation],
        scopes: &[Value],
        reviewed_after: usize,
    ) -> Result<ReviewStep<'a>> {
        self.step_for_policy(observations, scopes, reviewed_after, &CURRENT)
    }

    // Only a source journal with an existing durable confirmation can
    // recover a replacement under the policy used for that confirmation.
    pub(crate) fn confirmed_source_support(
        &self,
        observations: &[&Observation],
        scopes: &[Value],
        reviewed_after: usize,
        digest: &str,
    ) -> Result<()> {
        let policy = if self.fingerprint()? == digest {
            &CURRENT
        } else {
            self.previous_policy(digest)?
                .context("Unrecognized historical source policy")?
                .text()
        };
        ensure!(
            observations
                .last()
                .is_some_and(|r| r.packet_sha256 == digest)
                && matches!(
                    self.step_for_policy(observations, scopes, reviewed_after, policy)?,
                    ReviewStep::Reuse(review) if matches!(review.decision, Decision::Supported)
                ),
            "Missing confirmed source support"
        );
        Ok(())
    }

    fn step_for_policy<'a>(
        &self,
        observations: &[&'a Observation],
        scopes: &[Value],
        reviewed_after: usize,
        policy: &PolicyText,
    ) -> Result<ReviewStep<'a>> {
        let digest = self.digest_with(policy)?;
        let mut prior = observations.iter().copied();
        let Some(first) = prior.next() else {
            return Ok(ReviewStep::Request);
        };
        let current = |r: &Observation| -> Result<()> {
            ensure!(
                r.packet_sha256 == digest
                    && r.execution_scopes == scopes
                    && r.request_number > reviewed_after
                    && r.packet.digest_with(policy)? == digest
                    && r.candidate_sha256 == self.candidate_sha256,
                "Review packet, steering or execution scope changed. Discard the pending draft and re-plan."
            );
            Ok(())
        };
        current(first)?;
        let retry = prior.next();
        let repair = if first.contract_repair.is_some() || !first.conflicting_units.is_empty() {
            ensure!(
                first.state == "failed"
                    && first.outcome == Some(ReviewOutcome::InvalidResponse)
                    && first.review.is_none(),
                "Invalid repair observation"
            );
            Some(first.verify_repair(self, retry.is_some())?)
        } else {
            None
        };
        if first.state == "completed" {
            ensure!(
                retry.is_none(),
                "Unexpected retry following completed review"
            );
            return Ok(ReviewStep::Reuse(first.replay(self)?));
        }
        ensure!(
            matches!(first.state.as_str(), "started" | "failed" | "cancelled")
                && first.review.is_none(),
            "Cannot retry a superseded review"
        );
        if let Some(last) = retry {
            current(last)?;
            ensure!(
                prior.next().is_none()
                    && last.state == "completed"
                    && last.request_number > first.request_number
                    && last.contract_repair.is_none(),
                "Grounding review attempts exhausted (shared contract repair limit). Draft unwritten. Keep the pending candidate and inspect the error or discard pending and re-plan."
            );
            return Ok(ReviewStep::Reuse(last.replay(self)?));
        }
        if let Some(feedback) = repair {
            return Ok(ReviewStep::Repair(format!(
                include_str!("../../resources/prompts/reviewer/repair.md"),
                feedback = feedback
            )));
        }
        Ok(ReviewStep::Request)
    }
}

// Only locally generated schema paths and numeric coordinates can appear
// alongside the public reason. Validation errors can contain the entire input.
#[derive(Debug)]
pub(super) enum Location {
    Schema(String),
    Prerequisite,
    Deferred(Vec<usize>),
    Lines {
        issues: Vec<String>,
        mechanical: bool,
        prior_eligible: bool,
    },
}

impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Prerequisite=>f.write_str("deferred_until must match the exact text of a ready material question in this review. Restate an open prerequisite in the same scope, keep the independent questions, and resubmit the corrected review."),
            Self::Schema(path)=>write!(f,"schema {path}"),
            Self::Deferred(units)=>write!(f,"Explicitly retain the outstanding decision as unknown. Check candidate units {units:?}"),
            Self::Lines{issues,..}=>f.write_str(&issues.join("; ")),
        }
    }
}
impl std::error::Error for Location {}

pub(crate) enum ReviewRecovery {
    Unwritten,
    PendingDraft,
    PendingSource,
}

impl ReviewTerminal {
    pub(crate) fn failure_message(
        &mut self,
        error: &anyhow::Error,
        recovery: ReviewRecovery,
    ) -> String {
        let reason = self.failure.get_or_insert_with(|| {
            error
                .downcast_ref::<ReviewFailure>()
                .copied()
                .unwrap_or(ReviewFailure::Contract)
        });
        let choices = if matches!(recovery, ReviewRecovery::Unwritten) {
            "Correct the submission or continue independent work."
        } else if matches!(recovery, ReviewRecovery::PendingSource) {
            if self.attempt >= 2 {
                "Attempts exhausted. Inspect the error or cancel with --accept-source cancel before replanning."
            } else {
                "Repeat --review-source once (may incur cost) or use --accept-source cancel."
            }
        } else if self.attempt >= 2 {
            "Attempts exhausted. Keep the pending candidate and inspect the error or use /discard-pending (CLI --discard-pending) to re-plan."
        } else if repairable(error) {
            "One contract repair allowed."
        } else {
            "Use /continue once to retry this candidate (may incur cost) or /discard-pending (CLI --discard-pending) to re-plan."
        };
        let detail = if let Some(fault) = error.downcast_ref::<eligibility::Fault>() {
            format!(" ({fault})")
        } else if let Some(location) = error.downcast_ref::<Location>() {
            format!(" ({location})")
        } else if let Some(json) = error.downcast_ref::<serde_json::Error>() {
            format!(" (line {}, column {})", json.line(), json.column())
        } else {
            String::new()
        };
        format!("{reason}{detail}. Draft unwritten. {choices}")
    }

    pub(crate) fn diagnose(
        &self,
        result: &Result<Completion>,
        cancelled: bool,
    ) -> Option<ReviewFailure> {
        use ReviewFailure::*;
        let t = &self.transport;
        Some(match result {
            _ if cancelled => Cancelled,
            _ if t.refusal || t.finish == "content_filter" => Refusal,
            Err(e) if e.is::<crate::provider::HttpRejection>() => Http,
            Err(_) => match t.finish.as_str() {
                "connection" => Connection,
                "invalid_event" | "error" | "response.failed" => Sse,
                "response.incomplete" | "length" | "max_output_tokens" => Incomplete,
                _ => Interrupted,
            },
            Ok(c) => match c.calls.as_slice() {
                [] => ZeroCalls,
                [call] if call.name != spec().name => WrongCall,
                [_] => return None,
                _ => MultipleCalls,
            },
        })
    }
}

impl Observation {
    pub(crate) fn local_id(&self) -> &str {
        self.execution_id.as_deref().unwrap_or(&self.call_id)
    }

    // Before v0.2.8 there was no terminal record. Still replay those calls
    // through the original schema and local semantic checks.
    pub(crate) fn valid_terminal(&self) -> bool {
        self.terminal
            .as_ref()
            .map_or(self.authorization_sha256.is_none(), |terminal| {
                let t = &terminal.transport;
                terminal.failure.is_none()
                    && t.completed
                    && t.terminal_received
                    && !t.refusal
                    && t.tool_calls == 1
                    && matches!(
                        (t.protocol.as_str(), t.finish.as_str()),
                        ("responses", "completed") | ("chat_completions", "stop" | "tool_calls")
                    )
            })
    }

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
        ensure!(
            self.valid_terminal(),
            "Invalid review terminal. Discard the pending draft and re-plan."
        );
        let review = self.review.as_ref().context("Missing completed review")?;
        let policy = if self.state == "completed"
            && parse_note(&packet.candidate).is_ok_and(|(m, _)| m["type"] == "testcase")
            && packet.fingerprint()? != self.packet_sha256
            && let Some(family) = self.packet.previous_policy(&self.packet_sha256)?
            && packet.previous_policy(&self.packet_sha256)? == Some(family)
        {
            family.interpretation()
        } else {
            Interpretation::Current
        };
        let replay =
            parse_for(packet, &self.saved_calls()?, self.wire_format, policy).map_err(|_| {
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
    fn repair_marker(&self, error: &anyhow::Error, replay: bool) -> Option<String> {
        if matches!(
            error.downcast_ref::<ContractConflict>(),
            Some(ContractConflict::PartialOverlap(..))
        ) {
            return Some(format!(
                "partial-overlap-v1:{}",
                hash(self.response.as_ref()?.to_string().as_bytes())
            ));
        }
        // A historical correction must match the exact original bytes and
        // replay a completed second review. Never dispatch under old rules.
        if let Some(Location::Lines {
            mechanical,
            prior_eligible,
            ..
        }) = error.downcast_ref::<Location>()
            && (*mechanical || replay && *prior_eligible)
        {
            return Some(format!(
                "coordinates-v1:{}",
                hash(self.response.as_ref()?.to_string().as_bytes())
            ));
        }
        if error
            .downcast_ref::<eligibility::Fault>()
            .is_some_and(eligibility::Fault::repairable)
        {
            return Some(format!(
                "premise-locator-v1:{}",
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
                self.contract_repair = self.repair_marker(&error, false);
                Err(error)
            }
        }
    }

    pub(crate) fn verify_legacy_failure(
        &self,
        packet: &Packet,
        state: &crate::budget::State,
    ) -> Result<()> {
        use crate::budget::State;
        use ReviewOutcome::*;
        let failed = match (self.state.as_str(), self.outcome, state) {
            ("failed", Some(InvalidResponse), State::Completed) => {
                parse_calls(packet, &self.saved_calls()?, self.wire_format).is_err()
            }
            ("failed", Some(ProviderFailure), State::Failed)
            | ("cancelled", Some(Cancelled), State::Cancelled)
            | ("started", None, State::Started) => self.response.is_none(),
            _ => false,
        };
        ensure!(
            failed && self.review.is_none(),
            "Invalid prior legacy review"
        );
        Ok(())
    }

    pub(super) fn saved_calls(&self) -> Result<Vec<crate::provider::Call>> {
        Ok(serde_json::from_value(
            self.response.as_ref().context("Missing original review")?["calls"].clone(),
        )?)
    }

    /// Older sessions may carry a repair marker from before prerequisite
    /// validation. Only the original wire response can establish eligibility.
    fn verify_repair(&self, packet: &Packet, replay: bool) -> Result<String> {
        let calls = self.saved_calls()?;
        let policy = if replay
            && self
                .contract_repair
                .as_deref()
                .is_some_and(|m| m.starts_with("partial-overlap-v1:"))
        {
            Interpretation::PriorOverlap
        } else if replay {
            Interpretation::PriorRepair
        } else {
            Interpretation::Current
        };
        let error = parse_for(packet, &calls, self.wire_format, policy)
            .err()
            .context("Expected a contradictory review")?;
        ensure!(
            self.contract_repair.is_some()
                && self.contract_repair == self.repair_marker(&error, replay),
            "Saved review is ineligible for repair: {error}"
        );
        let mut feedback = match error.downcast_ref::<ContractConflict>() {
            Some(ContractConflict::RiskShape(rows)) if packet.contract == Contract::DocumentV3 => {
                format!(
                    "{rows:?}. Match risk_supplement status and evidence for supported content. Give independent reasons. For a substantive defect use revision_required or decision_required on that unit."
                )
            }
            _ => error.to_string(),
        };
        if matches!(
            error.downcast_ref::<ContractConflict>(),
            Some(ContractConflict::DecisionLines(_))
        ) {
            // Only relay numeric locators from the already schema-checked response.
            // No model-authored text, rejected decision spans or inferred corrections.
            let original: Value = packet.contract.arguments(&calls[0].arguments)?;
            let bodies = packet.decision_bodies();
            let mut rows = Vec::new();
            for unit in original[packet.contract.rows()]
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
            feedback.push_str(include_str!(
                "../../resources/prompts/reviewer/repair-lines.md"
            ));
            if !rows.is_empty() && rows.len() <= 128 {
                feedback.push_str(&format!(
                    include_str!("../../resources/prompts/reviewer/repair-locators.md"),
                    rows = Value::Array(rows)
                ));
            }
        }
        Ok(feedback)
    }
}
