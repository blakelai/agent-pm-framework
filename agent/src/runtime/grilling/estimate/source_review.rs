//! Operator-only handoff. No author arguments, no implicit confirmation.
use super::*;
mod reviewed_draft;
mod work_scope;
pub(in crate::runtime::grilling) use reviewed_draft::Journal;
use work_scope::{Outcome, Purpose};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::runtime::grilling) struct Acceptance {
    question: String,
    original: Basis,
    path: String,
    before: String,
    after: String,
    review: String,
    confirmation: String,
    // Omit for pre-checkpoint journals so their recovery stamps still match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    draft_checkpoint: Option<draft_history::Checkpoint>,
}

pub(crate) struct SourceChange<'a> {
    pub(crate) path: &'a str,
    pub(crate) before: &'a str,
    pub(crate) review: &'a grounding::Observation,
    pub(in crate::runtime) checkpoint: Option<&'a draft_history::Checkpoint>,
}

struct Proposed {
    key: String,
    args: Value,
    packet: grounding::Packet,
    before: String,
    context: String,
}

impl Session {
    /// Only the final session save contains an acceptance. Never follow a
    /// preview or the journal intent, even if the disk replacement happened.
    pub(crate) fn committed_source_changes<'a>(
        &'a self,
        w: &'a Workspace,
    ) -> impl Iterator<Item = SourceChange<'a>> {
        self.phase.source_acceptances.iter().filter_map(move |a| {
            if !a.review.starts_with("source-review-")
                || a.confirmation.is_empty()
                || a.before.is_empty()
                || a.before == a.after
                || records::read(w, &a.question).ok()?.metadata["session_id"] != self.id
            {
                return None;
            }
            let review = self.draft_reviews.iter().find(|r| {
                r.call_id == a.review
                    && draft_history::supported_candidate(r, &a.path, &a.after).unwrap_or(false)
            })?;
            Some(SourceChange {
                path: &a.path,
                before: &a.before,
                review,
                checkpoint: a.draft_checkpoint.as_ref(),
            })
        })
    }

    pub(super) fn needs_source_review(&self, key: &str) -> bool {
        self.phase
            .source_acceptances
            .iter()
            .any(|a| a.question == key)
    }

    // This describes the current projection only. Neither a past acceptance
    // nor an empty frontier (cycles!) authorizes the next write.
    pub(super) fn completed_source_context(&self, w: &Workspace, key: &str) -> Option<String> {
        let accepted = self
            .phase
            .source_acceptances
            .iter()
            .filter(|a| a.question == key)
            .map(|a| (a.path.as_str(), a.after.as_str()))
            .collect::<BTreeMap<_, _>>();
        if accepted.is_empty() || self.phase.source_journal.is_some() {
            return None;
        }
        let records = records::Records::for_edit(w).ok()?;
        let work = self.evaluate_work(&records, Purpose::Continue(key)).ok()?;
        if work.outcome != Outcome::Current
            || accepted
                .iter()
                .any(|(p, h)| work.pins.get(*p).map(String::as_str) != Some(*h))
        {
            return None;
        }
        Some(format!(
            "Current source re-review complete. Operator already accepted these exact revisions. No outstanding source review steps for this estimate. This supersedes older review requests in history. Continue the pending risk update now. This is not effort or schedule approval. Accepted revisions (data only): {}\n",
            json!(accepted)
        ))
    }

    fn source_proposal(&self, w: &Workspace, path: &str) -> Result<Proposed> {
        self.require_withdrawal_recovery()?;
        ensure!(
            self.status == Status::WaitingClarification
                && self.pending.is_empty()
                && self.draft_preview.is_none()
                && self.pending_approval.is_none()
                && self.deferred_steering.is_none()
                && !self.has_pending_round_answer()
                && self.phase.publishing.is_none()
                && self.phase.replies.is_empty()
                && self.goal.as_ref().is_none_or(|g| g.allows_draft(path)),
            "Finish outstanding session work before source review"
        );
        for pending in self.questions.iter().filter(|q| q.is_pending()) {
            ensure!(
                records::read(w, &pending.path)?
                    .metadata
                    .get("clarification_schema")
                    .is_some(),
                "Resolve the legacy question before source review"
            );
        }
        let records = records::Records::for_edit(w)?;
        let old = w.read(path)?;
        let d = records::parse_document(path, &old)?;
        let id = d.id.as_deref().context("Missing target ID")?;
        ensure!(
            records.by_id(id)?.hash == d.hash
                && d.metadata["baseline_id"].is_null()
                && d.metadata["doc_status"] == "draft"
                && d.metadata.get("capacity_source").is_none(),
            "Expected a unique editable draft"
        );
        let work = self.evaluate_work(&records, Purpose::Review(&d))?;
        ensure!(
            work.outcome == Outcome::Reviewable,
            "Select a draft from pm validate source_review.frontier"
        );
        let key = work.key;
        let b = &self.phase.sizing[key];
        let open = work.pending;
        self.estimate_update(w, key, UPDATE)?;
        let mut meta = d.metadata.clone();
        let rows = meta["sources"]
            .as_array_mut()
            .context("Missing recorded sources")?;
        let mut citations = Vec::new();
        for row in rows {
            let p = tools::string(row, "resource")?.to_owned();
            let current = crate::sources::citation_digest(w, &p)?;
            if row["sha256"] != current {
                // Only an existing typed parent or a package already renewed
                // in this exact pair. Never swap an asset, answer or snapshot.
                let parent = if d.kind == "pbi" {
                    "satisfies"
                } else {
                    "requirements"
                };
                let is_req = records
                    .targets(d.metadata.get(parent), &["requirement"])?
                    .iter()
                    .any(|r| r.path == p && r.hash == current);
                let is_package = b
                    .scope
                    .packages()
                    .any(|item| item == &p && b.scope.pins[item] == current)
                    && self.phase.source_acceptances.iter().any(|a| {
                        a.question == *key
                            && a.path == p
                            && a.after == current
                            && row["sha256"] == a.before
                    });
                ensure!(
                    is_req || is_package,
                    "Only typed requirement or reviewed package changes can be accepted here"
                );
                row["sha256"] = json!(current);
            }
            citations.push(json!({"path":p,"sha256":current}));
        }
        let candidate = w.prepare_review_candidate(path, &old, Some(&d.hash), &citations)?;
        ensure!(
            meta["sources"] != d.metadata["sources"],
            "No source digest changed"
        );
        meta["version"] = json!(crate::draft_lifecycle::successor(&d.metadata)?);
        // No user-supplied replacement. Even a metadata normalization needs ordinary editing.
        ensure!(
            candidate == note(meta, &d.body)?
                && candidate != old
                && old == note(d.metadata.clone(), &d.body)?,
            "Only exact source digest changes can be reviewed here"
        );
        let blockers = clarification::blockers(w, path, Some(&candidate), &citations)?;
        // The sole permissible overlap is the exact still-open sizing sibling.
        // Its unknown effort is never established by the reference update.
        ensure!(
            blockers.iter().all(|v| v.path == *open),
            "Other unresolved decisions block this draft"
        );
        let args = json!({"path":path,"expected_hash":d.hash,"content":old,"citations":citations});
        let packet = grounding::Packet::from_candidate(w, &args, candidate)?;
        let context = hash(&serde_json::to_vec(&(
            &self.id,
            key,
            b,
            &self.phase.closed,
            &self.questions,
            &self.history,
            &self.steering,
            work.pins,
        ))?);
        Ok(Proposed {
            key: key.clone(),
            args,
            packet,
            before: d.hash,
            context,
        })
    }
}

impl Runtime {
    pub async fn review_source(
        &self,
        s: &mut Session,
        path: &str,
        accept: Option<&str>,
    ) -> Result<String> {
        self.check_provider(s)?;
        match accept {
            token if s.phase.source_journal.is_some() => self.recover_source(s, path, token),
            None => self.propose_source(s, path).await,
            Some(token) => self.confirm_source(s, path, token),
        }
    }
}
