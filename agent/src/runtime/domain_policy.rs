//! Readiness for a single selected draft. Never a grant or a grounding verdict.
use super::*;
use crate::{
    records::{self, Records},
    validation,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum Readiness {
    ReviseRequired {
        findings: Vec<grounding::Finding>,
        next: String,
    },
    NoProgress {
        next: String,
    },
    Unknown {
        next: String,
    },
    NeedsPreparation {
        gaps: Vec<String>,
        next: String,
    },
    Unsupported {
        next: String,
    },
    NeedsDecision {
        question: String,
        next: String,
    },
    Stale {
        next: String,
    },
    DraftDependenciesChecked,
}

impl Readiness {
    pub(super) fn next(&self) -> &str {
        match self {
            Self::ReviseRequired { next, .. }
            | Self::Unknown { next }
            | Self::NoProgress { next }
            | Self::NeedsPreparation { next, .. }
            | Self::Unsupported { next }
            | Self::NeedsDecision { next, .. }
            | Self::Stale { next } => next,
            Self::DraftDependenciesChecked => {
                "Inspect the exact preview. Draft checks confer no approval."
            }
        }
    }

    fn prepare(gaps: Vec<String>) -> Self {
        Self::NeedsPreparation {
            next: format!(
                include_str!("../../resources/prompts/task/prepare.md"),
                gaps = gaps.join(", ")
            ),
            gaps,
        }
    }

    pub(super) fn revision(findings: &[grounding::Finding]) -> Self {
        Self::ReviseRequired {
            findings: findings.to_vec(),
            next: include_str!("../../resources/prompts/task/revision-required.md").into(),
        }
    }

    pub(super) fn from_review(review: &grounding::Review) -> Self {
        if matches!(review.decision, grounding::Decision::ReviseDraft) {
            return Self::revision(&review.findings);
        }
        // Grounding already normalized incidental findings to ReviseDraft.
        // Full-mode reviews have no top-level decision_impact.
        if matches!(review.decision, grounding::Decision::NeedsClarification)
            && !review.question.trim().is_empty()
        {
            Self::NeedsDecision {
                question: review.question.clone(),
                next: format!(
                    include_str!("../../resources/prompts/task/needs-decision.md"),
                    question = review.question
                ),
            }
        } else {
            Self::unsupported(format!(
                include_str!("../../resources/prompts/task/unsupported-claims.md"),
                findings = serde_json::json!(review.findings)
            ))
        }
    }

    fn unsupported(reason: impl std::fmt::Display) -> Self {
        Self::Unsupported {
            next: format!(
                include_str!("../../resources/prompts/task/unsupported.md"),
                reason = reason
            ),
        }
    }
}

impl decision_draft::Selection {
    pub(super) fn readiness(&self, w: &Workspace, s: &Session) -> Readiness {
        if self.verify(w, s).is_err() {
            return Readiness::Stale {
                next: include_str!("../../resources/prompts/task/stale-selection.md").into(),
            };
        }
        // While preparing a new request the saved pause is historical.
        // Keep it on disk but compute live dependencies for the author.
        if s.status != Status::Running
            && let Some(stop) = s.operation.as_ref().and_then(|op| op.pause.clone())
        {
            return stop;
        }
        if let Some(preview) = &s.draft_preview
            && let Some(call) = s.pending.first()
            && let Ok(args) = serde_json::from_str::<Value>(&call.arguments)
            && self.check_write(w, s, &args).is_ok()
        {
            if !s.draft_reviews.iter().any(|r| {
                r.execution_id.as_deref() == Some(call.local_id())
                    && r.packet_sha256 == preview.packet_sha256
                    && grilling::adoption::current_pins(w, r)
            }) {
                return Readiness::Stale {
                    next: include_str!("../../resources/prompts/task/stale-preview.md").into(),
                };
            }
            return self.assess(w, &args);
        }
        self.discovery(w)
    }

    // Absence of an entire required class is actionable. Presence never
    // establishes applicability. Avoid disclosing unrelated paths or titles.
    pub(super) fn discovery(&self, w: &Workspace) -> Readiness {
        if !matches!(self.kind.as_str(), "brd" | "prd" | "requirement") {
            return Readiness::Unknown {
                next: include_str!("../../resources/prompts/task/upstream.md").into(),
            };
        }
        if let Ok(records) = Records::load(w) {
            let mut gaps = vec![];
            for (kind, label) in [
                ("glossary", "no active glossary"),
                ("evidence", "no active EVD"),
            ] {
                if !records.active.iter().any(|d| d.kind == kind) {
                    gaps.push(label.into());
                }
            }
            if !gaps.is_empty() {
                return Readiness::prepare(gaps);
            }
        }
        Readiness::Unknown {
            next: include_str!("../../resources/prompts/task/discovery.md").into(),
        }
    }

    pub(super) fn assess(&self, w: &Workspace, args: &Value) -> Readiness {
        self.dependencies(w, args)
            .unwrap_or_else(Readiness::unsupported)
    }

    fn dependencies(&self, w: &Workspace, args: &Value) -> Result<Readiness> {
        let records = Records::for_edit(w)?;
        let (meta, body) = crate::workspace::parse_note(tools::string(args, "content")?)?;
        let candidate = records::parse_document(
            &self.target,
            &crate::workspace::sourced_note(
                meta,
                &body,
                args["citations"].as_array().context("Missing citations")?,
            )?,
        )?;
        let m = &candidate.metadata;
        let pins = args["citations"].as_array().context("Missing citations")?;
        let mut gaps = vec![];
        // Reuse the domain's traceability checks without requiring formal
        // readiness or ownership for a work-in-progress draft.
        for finding in validation::candidate_findings(&records, &candidate, &w.language()?) {
            if finding.level == "ERROR"
                && matches!(
                    finding.code,
                    "TRACEABILITY"
                        | "PARENT_TYPE"
                        | "WORK_TYPE"
                        | "WORK_ORIGIN"
                        | "REQUIREMENT_LINK"
                        | "AC_REQUIRED"
                        | "AC_COVERAGE"
                        | "TEST_TRACE"
                )
            {
                gaps.push(format!("{}: {}", finding.code, finding.message));
            }
        }
        let names = m["contexts"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if names.is_empty() && matches!(self.kind.as_str(), "brd" | "prd" | "requirement" | "pbi") {
            gaps.push("contexts".into());
        }
        for name in names {
            let name = name
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .context("Invalid glossary context")?;
            let matching = |d: &&crate::workspace::Document| {
                d.kind == "glossary" && d.metadata["context"] == name
            };
            let mut found = records.active.iter().filter(matching);
            let first = found.next();
            ensure!(
                found.next().is_none()
                    && !records.invalid.iter().map(|(d, _)| d).any(|d| matching(&d)),
                "Ambiguous or invalid glossary {name}"
            );
            let Some(doc) = first else {
                gaps.push(format!("context {name}"));
                continue;
            };
            records.require_usable(&doc.path)?;
            let mut supplied = pins.iter().filter(|p| p["path"] == doc.path).peekable();
            ensure!(
                !supplied.clone().any(|p| p["sha256"] != doc.hash),
                "Glossary changed: {}",
                doc.path
            );
            if supplied.peek().is_none() {
                gaps.push(format!("glossary citation {}", doc.path));
            }
        }
        if crate::traceability::evidence_links(&records, &candidate).is_err() {
            gaps.push("evidence (EVD)".into());
        } else if matches!(self.kind.as_str(), "brd" | "prd" | "requirement" | "pbi")
            && !m["evidence"].is_null()
        {
            for doc in records.targets(m.get("evidence"), &["evidence"])? {
                if let Some(f) = validation::evidence_errors(&records, &doc).first() {
                    bail!("{} {} {}", doc.path, f.code, f.message);
                }
            }
            if let Some(feedback) = source_refs::evidence_feedback(w, args, m, Some(&records))? {
                if ["unverified_original_indices", "stale_citations"]
                    .iter()
                    .any(|key| feedback[*key].as_array().is_some_and(|v| !v.is_empty()))
                {
                    return Ok(Readiness::unsupported(feedback));
                }
                gaps.push(feedback.to_string());
            }
        }
        Ok(if gaps.is_empty() {
            Readiness::DraftDependenciesChecked
        } else {
            Readiness::prepare(gaps)
        })
    }
}

impl Session {
    // Bind each negative review to this operation, including the effective
    // instructions, not the changing conversation or a provider's wire call ID.
    pub(super) fn review_context(&self, system: &str, execution: &str) -> Result<String> {
        let op = self
            .operation
            .as_ref()
            .context("Missing decision operation")?;
        Ok(hash(&serde_json::to_vec(&(
            &self.id,
            op.start,
            &op.selection,
            execution,
            &self.provider_fingerprint,
            self.steering.len(),
            system,
        ))?))
    }

    // Called only after rebuilding the packet under the live selection and
    // clarification gates. Its fingerprint includes candidate bytes, original
    // pins, resolved answers and sections, reviewer policy and schema.
    pub(super) fn unchanged_pause(
        &self,
        system: &str,
        packet: &grounding::Packet,
        fingerprint: &str,
        scopes: &[Value],
    ) -> Result<Option<Readiness>> {
        let op = self
            .operation
            .as_ref()
            .context("Missing decision operation")?;
        for saved in self.draft_reviews.iter().rev() {
            let Some(execution) = saved.execution_id.as_deref() else {
                continue;
            };
            if saved.packet_sha256 != fingerprint
                || saved.execution_scopes != scopes
                || saved.candidate_sha256 != packet.candidate_sha256
                || !op.rejected(execution, &self.review_context(system, execution)?)
                || saved.packet.fingerprint()? != fingerprint
            {
                continue;
            }
            // Recompute the disposition from the original wire response. A
            // reference alone can neither establish a decision nor grant support.
            if saved.state == "completed" {
                let review = saved.replay(packet)?;
                match review.decision {
                    grounding::Decision::Supported => return Ok(None),
                    grounding::Decision::NeedsClarification => {
                        return Ok(Some(Readiness::from_review(review)));
                    }
                    grounding::Decision::ReviseDraft => {}
                }
            } else if !saved.replays_rejected_wording(packet)? {
                continue;
            }
            return Ok(Some(Readiness::NoProgress {
                next: include_str!("../../resources/prompts/task/rejected.md").into(),
            }));
        }
        Ok(None)
    }

    pub(super) fn pause_decision(
        &mut self,
        call: &Call,
        record_tool: impl FnOnce(&mut Vec<Value>, &Call, &str),
        outcome: Readiness,
        events: &UnboundedSender<Event>,
    ) {
        record_tool(
            &mut self.history,
            call,
            &json!({"readiness":outcome}).to_string(),
        );
        self.pending.remove(0);
        self.pause_for_readiness(outcome, events);
    }

    pub(super) fn pause_for_readiness(
        &mut self,
        outcome: Readiness,
        events: &UnboundedSender<Event>,
    ) {
        self.last_output = outcome.next().into();
        self.operation.as_mut().unwrap().pause = Some(outcome);
        self.status = Status::Completed;
        let _ = events.send(Event::Notice(self.last_output.clone()));
    }
}

impl Runtime {
    // Classify the entire batch before dispatch. The selected tool set contains
    // only discovery reads and write_draft. Sibling questions never gain a grant.
    pub(super) fn parallel_questions(
        &self,
        s: &Session,
        selected_tools: &[ToolSpec],
    ) -> Result<Option<Readiness>> {
        let mut draft = None;
        let mut asks = Vec::new();
        for call in &s.pending {
            ensure!(call.arguments.len() <= 64 * 1024, "Oversized parallel call");
            let args: Value = serde_json::from_str(&call.arguments)?;
            if call.name == "ask_clarification" {
                tools::validate_arguments(&tools::clarification_spec().parameters, &args)?;
                asks.push(args);
                continue;
            }
            ensure!(
                draft.is_none(),
                "Submit a single draft write as the final call"
            );
            let spec = selected_tools
                .iter()
                .find(|spec| spec.name == call.name)
                .with_context(|| format!("Unknown tool requested: {}", call.name))?;
            tools::validate_arguments(&spec.parameters, &args)?;
            if call.name == "write_draft" {
                draft = Some(args);
            }
        }
        let mut draft = draft.context("Missing parallel draft")?;
        let w = &self.workspace;
        s.resolve_pins(w, &mut draft)?;
        let selection = s.selection().context("Missing selected revision")?;
        selection.check_write(w, s, &draft)?;
        let mut records = Records::for_edit(w)?;
        let scope = clarification::candidate_scope(
            &records,
            &selection.target,
            Some(tools::string(&draft, "content")?),
            draft["citations"].as_array().context("Missing citations")?,
        )?;
        let mut questions = Vec::new();
        for args in asks {
            let plan = self.prepare_questions(s, &args, QuestionPurpose::CheckScope)?;
            ensure!(
                plan.questions.len() + plan.already_open.len()
                    == 1 + args["related"].as_array().map_or(0, Vec::len),
                "Ambiguous parallel question scope"
            );
            for item in plan.questions {
                let q = records::parse_document(&item.path, &item.document)?;
                records.overlay(&q);
                questions.push(q);
            }
            for path in plan.already_open {
                questions.push(records::read(w, &path)?);
            }
        }
        for q in questions {
            // Even optional management context must have a demonstrably
            // disjoint declared scope before dropping a sibling call.
            let impact = if q.metadata["decision_impact"] == "incidental_management" {
                clarification::affected(&records, &q)?
            } else {
                clarification::affected_for_work(&records, &q, &scope)?
            };
            if impact.contains_key("*") || scope.iter().any(|path| impact.contains_key(path)) {
                return Ok(Some(Readiness::NeedsDecision {
                    question: q.title,
                    next: include_str!("../../resources/prompts/task/parallel-question.md").into(),
                }));
            }
        }
        Ok(None)
    }
}
