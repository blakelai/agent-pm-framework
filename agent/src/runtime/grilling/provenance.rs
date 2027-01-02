//! Bind Reviewer questions to the original execution. A citation added to
//! editable Markdown cannot replace either member of a reviewed document pair.
use super::*;

#[derive(Default, PartialEq, Serialize, Deserialize)]
pub(in crate::runtime) struct ReviewedSources {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    reviewed_sources: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    reviewed_archives: BTreeMap<String, String>,
}

impl ReviewedSources {
    fn from_packet(packet: &grounding::Packet) -> Self {
        Self {
            reviewed_sources: packet
                .sources
                .iter()
                .filter(|src| !src.requires_decision_span())
                .map(|src| (src.path.clone(), src.sha256.clone()))
                .collect(),
            reviewed_archives: packet.archive_pins.clone(),
        }
    }

    pub(in crate::runtime) fn bind(
        packet: &grounding::Packet,
        questions: &mut [PlannedQuestion],
    ) -> Result<()> {
        let fields = serde_json::to_value(Self::from_packet(packet))?;
        for planned in questions {
            let (mut meta, body) = parse_note(&planned.document)?;
            meta.as_object_mut()
                .context("Invalid Question")?
                .extend(fields.as_object().unwrap().clone());
            planned.document = note(meta, &body)?;
            planned.sha256 = hash(planned.document.as_bytes());
        }
        Ok(())
    }

    // Only an observed version mismatch is deferrable. A missing or
    // malformed proof and unreadable evidence remain hard errors.
    pub(super) fn drifted(&self, w: &Workspace) -> Result<bool> {
        let mut changed = false;
        for (path, expected) in self.pins() {
            changed |= crate::sources::citation_digest(w, path)? != *expected;
        }
        Ok(changed)
    }

    pub(super) fn current(w: &Workspace, d: &Document) -> Result<Self> {
        let pins: Self = serde_json::from_value(d.metadata.clone())?;
        for (path, digest) in &pins.reviewed_sources {
            ensure!(
                hash(w.read(path)?.as_bytes()) == *digest,
                "Reviewed source changed: {path}"
            );
        }
        for (archive, digest) in &pins.reviewed_archives {
            let (text, sha) = crate::source_navigation::archive_extraction(w, archive, digest)?;
            ensure!(
                pins.reviewed_sources.get(&text) == Some(&sha),
                "Reviewed extraction changed: {archive}"
            );
        }
        Ok(pins)
    }

    pub(super) fn pins(&self) -> impl Iterator<Item = (&String, &String)> {
        self.reviewed_sources.iter().chain(&self.reviewed_archives)
    }

    pub(super) fn cite(
        &self,
        citations: &mut BTreeSet<String>,
        pins: &mut BTreeMap<String, String>,
    ) {
        for (path, digest) in self.pins() {
            let label = if self.reviewed_archives.contains_key(path) {
                "Original (integrity only)"
            } else {
                "Source"
            };
            citations.insert(format!(
                "[{label}](</{}>) ({digest})",
                crate::okf::encode(path)
            ));
            pins.insert(path.clone(), digest.clone());
        }
    }
}

// Only the creation receipt owns the question. A later reuse can refer
// to the same ID or provider call ID but cannot supply its evidence.
fn created(raw: &str, path: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(raw).ok()?;
    (v["status"] == "blocked_by_grounding"
        && (v["question_path"] == path
            || v["question_paths"]
                .as_array()
                .is_some_and(|ps| ps.iter().any(|p| p == path)))
        && !v["already_open"]
            .as_array()
            .is_some_and(|ps| ps.iter().any(|p| p == path)))
    .then_some(v)
}

impl Session {
    // Reuse the full dependency graph, including ID bindings and descendants.
    pub(super) fn check_independent_replies(
        &self,
        records: &records::Records,
        d: &Document,
    ) -> Result<()> {
        let scope = clarification::affected_for_work(records, d, &BTreeSet::new())?;
        for path in self.phase.replies.keys() {
            let other = records::read(&records.workspace, path)?;
            let targets = clarification::affected_for_work(records, &other, &BTreeSet::new())?;
            ensure!(
                !scope.is_empty()
                    && !scope.contains_key("*")
                    && !targets.is_empty()
                    && !targets.contains_key("*")
                    && !targets.keys().any(|key| scope.contains_key(key)),
                "Stale Reviewer Question shares the staged scope: {}",
                d.path
            );
        }
        Ok(())
    }

    // Authenticate new publications, including resumed journals. Previously
    // committed sections are instead verified from their exact recorded bytes.
    pub(super) fn verify_question_origin(
        &self,
        calls: &[crate::store::CallRecord],
        d: &Document,
    ) -> Result<Option<ReviewedSources>> {
        let mut ledger = calls
            .iter()
            .filter(|c| c.name == "write_draft")
            .filter_map(|c| {
                let raw = c.result.as_deref()?;
                Some((c, raw, created(raw, &d.path)?))
            });
        let mut history = self.history.iter().enumerate().filter_map(|(i, item)| {
            let wire = replay::result_id(item).ok()??;
            let raw = item["output"]
                .as_str()
                .or_else(|| item["content"].as_str())?;
            created(raw, &d.path)?;
            Some((i, wire, raw))
        });
        let Some((call, raw, receipt)) = ledger.next() else {
            ensure!(
                history.next().is_none(),
                "Missing Reviewer creation receipt"
            );
            return Ok(None);
        };
        let (i, wire, result) = history.next().context("Missing original Reviewer result")?;
        let execution = call.call_id.as_str();
        ensure!(
            ledger.next().is_none()
                && history.next().is_none()
                && call.status == "completed"
                && result == raw
                && self.tool_execution_at(i, wire) == Some(execution)
                && self
                    .execution_index(execution)
                    .is_some_and(|index| index < i),
            "Invalid or duplicate Reviewer Question receipt"
        );
        let observations: Vec<_> = self
            .draft_reviews
            .iter()
            .filter(|r| r.execution_id.as_deref() == Some(execution))
            .collect();
        let last = observations
            .last()
            .context("Missing original Reviewer observation")?;
        let packet = &last.packet;
        ensure!(
            self.completed_dispatch(last)?
                && last.call_id == wire
                && receipt["packet_sha256"] == last.packet_sha256
                && packet.candidate_sha256 == hash(packet.candidate.as_bytes())
                && d.metadata["blocking_scope"] == "records"
                && d.metadata["affected_ids"] == json!([])
                && d.metadata["affected_paths"] == json!([packet.path]),
            "Changed Reviewer Question scope"
        );
        let grounding::ReviewStep::Reuse(review) =
            packet.review_step(&observations, &last.execution_scopes, 0)?
        else {
            bail!("Missing completed Reviewer judgment")
        };
        let sources = ReviewedSources::from_packet(packet);
        ensure!(
            matches!(review.decision, grounding::Decision::NeedsClarification)
                && receipt["findings"] == json!(review.findings)
                && self
                    .questions
                    .iter()
                    .any(|q| q.path == d.path && q.question == d.title)
                && sources == serde_json::from_value(d.metadata.clone())?,
            "Missing or altered Reviewer source versions. Obtain a fresh review before publication."
        );
        Ok(Some(sources))
    }
}
