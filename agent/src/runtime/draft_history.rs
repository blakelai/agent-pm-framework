//! Read-only proof over the existing native ledger, review log and replay.
//! Operation receipts can report a save even when review evidence is missing.
//! Neither historical proof nor replay grants permission to write. Callers
//! still check current files, pins and decision scope.
use super::*;
use crate::{records, store::CallRecord};
use continuation::ArchivedSelection;
use decision_draft::Selection;
use std::collections::{BTreeMap, BTreeSet};

// Source renewals have no ledger row. Distinguish an empty path at
// confirmation from an old session with no checkpoint at all.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Checkpoint {
    execution_id: Option<String>,
}

// Tool executions have history positions. Operator source renewals do not,
// so they need a boundary on the independent review timeline as well.
pub(super) struct PublicationWindow<'a> {
    pub(super) history: usize,
    pub(super) review: Option<usize>,
    pub(super) snapshot: Option<&'a str>,
}

impl PublicationWindow<'_> {
    fn includes(&self, request: usize, legacy_anchor: Option<usize>) -> bool {
        self.review
            .or(legacy_anchor)
            .is_none_or(|boundary| request > boundary)
    }
}

pub(super) struct DraftSave {
    pub(super) execution_id: String,
    pub(super) args: Value,
    pub(super) result: Value,
}

impl DraftSave {
    pub(super) fn completed(call: &CallRecord) -> Result<Option<Self>> {
        if call.name != "write_draft" || call.status != "completed" {
            return Ok(None);
        }
        Self::parse(call, call.result.as_deref().context("Missing result")?)
    }

    // The caller has already selected completed native write_draft calls.
    fn parse(call: &CallRecord, raw: &str) -> Result<Option<Self>> {
        let result: Value = serde_json::from_str(raw)?;
        if !matches!(result["status"].as_str(), Some("saved" | "draft_saved")) {
            return Ok(None);
        }
        Ok(Some(Self {
            execution_id: call.call_id.clone(),
            args: serde_json::from_str(&call.arguments)?,
            result,
        }))
    }

    fn path(&self) -> Result<&str> {
        if self.result["status"] == "saved" {
            tools::string(&self.result["document"], "path")
        } else {
            tools::string(&self.args, "path")
        }
    }

    // Match the last observation first. A rejected repeat cannot borrow
    // support from an earlier review of the same packet.
    pub(super) fn review<'a>(&self, s: &'a Session) -> Result<Option<&'a grounding::Observation>> {
        if self.result["native_revision"] == true
            && self.result["arguments_sha256"] != hash(&serde_json::to_vec(&self.args)?)
        {
            return Ok(None);
        }
        let path = self.path()?;
        if let Some(r) = s.draft_reviews.iter().rev().find(|r| {
            r.local_id() == self.execution_id
                && r.packet.path == path
                && self.result["grounding_review"]["packet_sha256"] == r.packet_sha256
        }) && let Some(sha) = self.result["sha256"].as_str()
            && supported_candidate(s, r, path, sha)?
        {
            return Ok(Some(r));
        }
        Ok(None)
    }

    pub(super) fn confirmed_preview(&self) -> bool {
        let preview = &self.result["applied_preview"];
        preview["id"].is_string()
            && preview["path"] == self.args["path"]
            && preview["confirmed_at"].is_string()
    }

    pub(super) fn revision<'a>(
        &self,
        s: &'a Session,
        selection: &Selection,
    ) -> Result<(&'a grounding::Observation, i64)> {
        let review = self
            .review(s)?
            .filter(|r| r.packet.path == selection.target)
            .context("Missing verified draft review")?;
        let meta = parse_note(&review.packet.candidate)?.0;
        let version = records::positive_version(&meta)?;
        ensure!(
            review.execution_id.as_deref() == Some(self.execution_id.as_str())
                && selection.matches_draft(&meta),
            "Invalid draft save identity"
        );
        Ok((review, version))
    }

    pub(super) fn predecessor(
        &self,
        s: &Session,
        prior: &Self,
        selection: &Selection,
    ) -> Result<Value> {
        let before = prior
            .review(s)?
            .filter(|r| r.packet.path == selection.target)
            .context("Missing predecessor review")?;
        let meta = parse_note(&before.packet.candidate)?.0;
        ensure!(
            self.args["expected_hash"] == before.candidate_sha256 && selection.matches_draft(&meta),
            "Broken revision lineage"
        );
        Ok(meta)
    }
}

// Finalized source renewals have their own identity and chronology, but
// commit to the same reviewed bytes as a native save.
pub(super) fn supported_candidate(
    session: &Session,
    r: &grounding::Observation,
    path: &str,
    sha: &str,
) -> Result<bool> {
    Ok(session.completed_dispatch(r)? && supported_response(r, path, sha)?)
}

// Pending writes separately prove current dispatch, scope, policy and retry
// chronology via replay_support. A saved response alone grants no permission.
pub(super) fn supported_response(
    r: &grounding::Observation,
    path: &str,
    sha: &str,
) -> Result<bool> {
    Ok(r.state == "completed"
        && r.outcome == Some(grounding::ReviewOutcome::Supported)
        && r.packet.path == path
        && r.candidate_sha256 == sha
        && r.packet.candidate_sha256 == sha
        && hash(r.packet.candidate.as_bytes()) == sha
        && (r.packet.fingerprint()? == r.packet_sha256
            || r.packet.matches_previous_digest(&r.packet_sha256)?)
        && r.replay(&r.packet).is_ok())
}

impl Session {
    // Only local executions in the requested range count. Operations use their
    // dispatch boundary. An unscoped Chat task can span several such ranges.
    pub(super) fn draft_saves(
        &self,
        w: &Workspace,
        start: usize,
        resumed: &[String],
    ) -> Result<BTreeMap<String, (String, String)>> {
        let mut latest = BTreeMap::new();
        for (path, saves) in self.draft_history(w, start, resumed)? {
            if let Some(save) = saves.into_iter().next_back() {
                latest.insert(
                    path,
                    (
                        save.execution_id,
                        tools::string(&save.result, "sha256")?.to_owned(),
                    ),
                );
            }
        }
        Ok(latest)
    }

    pub(super) fn draft_history(
        &self,
        w: &Workspace,
        start: usize,
        resumed: &[String],
    ) -> Result<BTreeMap<String, Vec<DraftSave>>> {
        let ids = self
            .tool_executions
            .range(start..)
            .flat_map(|(_, calls)| calls.values())
            .chain(resumed)
            .map(String::as_str)
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(Default::default());
        }
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        let mut history = BTreeMap::<String, Vec<DraftSave>>::new();
        for call in store.draft_calls(&self.id, &ids)? {
            if let Some(raw) = call.result.as_deref()
                && let Some(save) = DraftSave::parse(&call, raw)?
            {
                history
                    .entry(save.path()?.to_owned())
                    .or_default()
                    .push(save);
            }
        }
        Ok(history)
    }

    // Audit evidence is read-only. If unavailable, the caller can still
    // confirm a source change but has only legacy evidence for its order.
    pub(super) fn draft_checkpoint(&self, store: &Store, path: &str) -> Result<Checkpoint> {
        for call in store.calls(&self.id)?.iter().rev() {
            if let Some(save) = DraftSave::completed(call)?
                && save.path()? == path
            {
                return Ok(Checkpoint {
                    execution_id: Some(save.execution_id),
                });
            }
        }
        Ok(Checkpoint { execution_id: None })
    }

    // Physical artifact projection keeps ordinary receipts even without
    // semantic proof. Advance through a renewal chain only if its tip also
    // wins the path-scoped chronology check against that last receipt.
    pub(crate) fn project_renewals(
        &self,
        w: &Workspace,
        saved: &mut BTreeMap<String, String>,
    ) -> Result<()> {
        let mut projected = saved.clone();
        let reviews = self.reviewed_saves(w)?;
        for change in self.committed_source_changes(w) {
            if let Some(current) = projected.get_mut(change.path)
                && (current == change.before
                    || saved
                        .get(change.path)
                        .is_some_and(|digest| digest == change.before))
            {
                current.clone_from(&change.review.candidate_sha256);
                if reviews
                    .get(change.path)
                    .is_some_and(|r| std::ptr::eq(*r, change.review))
                {
                    saved.insert(change.path.to_owned(), current.clone());
                }
            }
        }
        Ok(())
    }

    // Session-wide proof includes finalized renewals. Path and candidate
    // identity are historical facts even when today's source pins are stale.
    pub(super) fn reviewed_saves<'a>(
        &'a self,
        w: &'a Workspace,
    ) -> Result<BTreeMap<String, &'a grounding::Observation>> {
        let mut saved = BTreeMap::new();
        if self.draft_reviews.is_empty() {
            return Ok(saved);
        }
        let mut unmatched = BTreeMap::new();
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        for call in store.calls(&self.id)? {
            let Some(save) = DraftSave::completed(&call)? else {
                continue;
            };
            let path = save.path()?.to_owned();
            let prior = saved.remove(&path);
            let gap = unmatched.remove(&path);
            if let Some(review) = save.review(self)? {
                saved.insert(path, review);
            } else {
                // Before checkpoints, only a sole unreviewed create can
                // independently establish the input to the renewal.
                let legacy_create = save.result["sha256"]
                    .as_str()
                    .filter(|_| {
                        prior.is_none()
                            && gap.is_none()
                            && save.args.get("expected_hash") == Some(&Value::Null)
                            && save.result.get("grounding_review").is_none()
                    })
                    .map(str::to_owned);
                unmatched.insert(path, (save.execution_id, legacy_create));
            }
        }
        // An unmatched write has no review ordinal. Every renewal must
        // independently cross that gap using its own confirmed checkpoint.
        // Compare only verified reviews on the shared request timeline.
        for change in self.committed_source_changes(w) {
            let prior = saved.get(change.path);
            let ordered = match (unmatched.get(change.path), change.checkpoint) {
                (Some((id, _)), Some(c)) => c.execution_id.as_ref() == Some(id),
                (Some((_, create)), None) => create.as_deref() == Some(change.before),
                (None, Some(c)) if prior.is_none() => c.execution_id.is_none(),
                _ => true,
            };
            if ordered && prior.is_none_or(|r| r.request_number < change.review.request_number) {
                saved.insert(change.path.to_owned(), change.review);
            }
        }
        Ok(saved)
    }

    // An available completed receipt can reveal stripped provenance in a
    // same-version external edit. Return only public Question paths. Never
    // reconstruct an answer, authorize a write or apply a prior revision.
    pub(crate) fn recorded_holds(records: &records::Records) -> BTreeMap<String, BTreeSet<String>> {
        let mut index = BTreeMap::<String, BTreeSet<String>>::new();
        let open = records
            .active
            .iter()
            .filter(|q| {
                q.kind == "question"
                    && q.metadata["workflow_status"] == "open"
                    && q.metadata.get("clarification_schema").is_some()
            })
            .filter_map(|q| {
                Some((
                    q.path.as_str(),
                    (q.metadata["session_id"].as_str()?, q.hash.as_str()),
                ))
            })
            .collect::<BTreeMap<_, _>>();
        if open.is_empty() {
            return index;
        }
        let Some(store) = records
            .workspace
            .path(".pm-agent/runtime.sqlite3")
            .ok()
            .and_then(|p| Store::read_only(&p).ok())
        else {
            return index;
        };
        for id in open.values().map(|(id, _)| *id).collect::<BTreeSet<_>>() {
            let Ok(session) = store.load::<Self>(id) else {
                continue;
            };
            if session.id != id || !session.is_chat() {
                continue;
            }
            let Ok(saves) = session.reviewed_saves(&records.workspace) else {
                continue;
            };
            for (path, review) in saves {
                if review.packet.contract != grounding::Contract::DocumentV2
                    || review.packet.plan_holds.is_empty()
                {
                    continue;
                }
                let Some(current) = records
                    .active
                    .iter()
                    .find(|d| d.path == path && d.hash != review.candidate_sha256)
                else {
                    continue;
                };
                let Ok((prior, _)) = parse_note(&review.packet.candidate) else {
                    continue;
                };
                if prior["id"] != current.metadata["id"]
                    || prior["type"] != current.kind
                    || prior["version"] != current.metadata["version"]
                {
                    continue;
                }
                for source in &review.packet.sources {
                    if open.get(source.path.as_str()) == Some(&(id, source.sha256.as_str()))
                        && review
                            .packet
                            .plan_holds
                            .iter()
                            .any(|h| h.path == source.path)
                    {
                        index
                            .entry(path.clone())
                            .or_default()
                            .insert(source.path.clone());
                    }
                }
            }
        }
        index
    }

    // A later review can have an identical packet but a different judgment.
    // Only the local execution that supplied the current receipt can take credit.
    pub(super) fn reviewed_save<'a>(
        &'a self,
        w: &'a Workspace,
        path: &str,
    ) -> Option<&'a grounding::Observation> {
        self.reviewed_saves(w).ok()?.get(path).copied()
    }

    // History can expose a missing or reordered ledger entry, but cannot
    // authorize a revision. Match local executions, not reusable wire IDs.
    fn saved_outputs<'a>(&'a self, target: &str, at: usize) -> Result<Vec<(&'a str, &'a str)>> {
        let reviewed: std::collections::BTreeSet<_> = self
            .draft_reviews
            .iter()
            .filter(|r| r.packet.path == target)
            .filter_map(|r| r.execution_id.as_deref())
            .collect();
        let mut saves = Vec::new();
        for (index, item) in self.history.iter().enumerate().skip(at) {
            let Some(wire) = replay::result_id(item)? else {
                continue;
            };
            let Some(output) = item["output"].as_str().or_else(|| item["content"].as_str()) else {
                continue;
            };
            let Ok(result) = serde_json::from_str::<Value>(output) else {
                continue;
            };
            if !matches!(result["status"].as_str(), Some("saved" | "draft_saved")) {
                continue;
            }
            let execution = self.tool_execution_at(index, wire);
            // Ordinary drafts can be saved without a preview. Their isolated
            // review identifies the target even if the ledger row is missing.
            if result["applied_preview"]["path"] == target
                || execution.is_some_and(|id| reviewed.contains(id))
            {
                let id = execution.context("Missing draft execution")?;
                saves.push((id, output));
            }
        }
        Ok(saves)
    }

    // Every execution has exactly one wire owner, even within one dispatch.
    pub(super) fn execution_index(&self, execution: &str) -> Option<usize> {
        let mut positions = self
            .tool_executions
            .iter()
            .flat_map(|(index, calls)| calls.values().map(move |id| (index, id)))
            .filter(|(_, id)| *id == execution);
        let (&index, _) = positions.next()?;
        positions.next().is_none().then_some(index)
    }

    /// A body citation to an affected draft is a reference to a specific
    /// reviewed baseline. Prove its original bytes and every subsequent save.
    pub(super) fn verify_context_revision(
        &self,
        w: &Workspace,
        path: &str,
        anchor: &Value,
        window: PublicationWindow<'_>,
        live: &str,
    ) -> Result<()> {
        let old = tools::string(anchor, "sha256")?;
        let mut version = records::positive_version(anchor)?;
        let mut digest = old.to_owned();
        let at = window.history;
        let mut original = window.snapshot;
        let mut outputs = self.saved_outputs(path, at)?.into_iter();
        let mut revisions = Vec::new();
        let mut last_save = None;
        let mut baseline = None;
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        for call in store.calls(&self.id)? {
            let Some(save) = DraftSave::completed(&call)? else {
                continue;
            };
            if save.path()? != path {
                continue;
            }
            let index = self
                .execution_index(&save.execution_id)
                .context(msg!(recovery.unbound))?;
            last_save = Some(save.execution_id.clone());
            if index < at {
                baseline = last_save.clone();
                if original.is_none() && save.result["sha256"] == old {
                    original = save.review(self)?.map(|r| r.packet.candidate.as_str());
                }
                continue;
            }
            ensure!(
                outputs.next()
                    == Some((
                        &save.execution_id,
                        call.result.as_deref().unwrap_or_default()
                    )),
                msg!(recovery.inconsistent)
            );
            let review = save.review(self)?.context(msg!(recovery.successor))?;
            revisions.push((
                review,
                tools::string(&save.args, "expected_hash")?.to_owned(),
                save.execution_id,
            ));
        }
        ensure!(outputs.next().is_none(), msg!(recovery.receipt));
        // Only a finalized renewal may bridge ordinary writes. Its checkpoint
        // identifies the last ordinary execution on this path.
        let changes = self
            .committed_source_changes(w)
            .filter(|c| c.path == path)
            .collect::<Vec<_>>();
        let renewed_anchor = changes
            .iter()
            .rev()
            .find(|c| {
                c.review.candidate_sha256 == old
                    && window.review.is_none_or(|r| c.review.request_number <= r)
            })
            .map(|c| c.review);
        if original.is_none() {
            original = renewed_anchor.map(|r| r.packet.candidate.as_str());
        }
        let mut renewals = changes
            .into_iter()
            .filter(|c| {
                window.includes(
                    c.review.request_number,
                    renewed_anchor.map(|r| r.request_number),
                )
            })
            .peekable();
        let mut prior = baseline.as_ref();
        let mut last = None;
        let mut advance = |review: &grounding::Observation, before: &str| -> Result<()> {
            let meta = parse_note(&review.packet.candidate)?.0;
            let next = records::positive_version(&meta)?;
            ensure!(
                before == digest
                    && meta["id"] == anchor["id"]
                    && meta["type"] == anchor["kind"]
                    && crate::draft_lifecycle::editable(&meta)
                    && last.is_none_or(|n| n < review.request_number)
                    && if review.candidate_sha256 == digest {
                        next == version
                    } else {
                        version.checked_add(1) == Some(next)
                    },
                msg!(recovery.chain)
            );
            version = next;
            digest.clone_from(&review.candidate_sha256);
            last = Some(review.request_number);
            Ok(())
        };
        for (review, before, id) in &revisions {
            while let Some(c) =
                renewals.next_if(|c| c.review.request_number < review.request_number)
            {
                if c.checkpoint
                    .is_some_and(|p| p.execution_id.as_ref() == prior)
                {
                    advance(c.review, c.before)?;
                }
            }
            advance(review, before)?;
            prior = Some(id);
        }
        for c in renewals {
            if c.checkpoint.is_some_and(|p| p.execution_id == last_save) {
                advance(c.review, c.before)?;
            }
        }
        let bytes = original.context(msg!(recovery.original))?;
        let meta = parse_note(bytes)?.0;
        ensure!(
            hash(bytes.as_bytes()) == old
                && meta["id"] == anchor["id"]
                && meta["type"] == anchor["kind"]
                && meta["version"] == anchor["version"]
                && last.is_some()
                && digest == live,
            msg!(recovery.mismatch)
        );
        Ok(())
    }

    // Unlike workflow projection, selection requires byte-identical receipts
    // and checks unresolved writes even outside the retained execution map.
    pub(super) fn replay_publication(
        &self,
        w: &Workspace,
        at: usize,
        mut cursor: Selection,
    ) -> Result<Selection> {
        // Use the same native history ordinals as the operation archive.
        // A pre-publication save says nothing about the confirmed snapshot.
        let mut executions = BTreeMap::new();
        for (&index, calls) in &self.tool_executions {
            for id in calls.values() {
                ensure!(
                    executions.insert(id, index).is_none(),
                    "Ambiguous tool execution"
                );
            }
        }
        let mut outputs = self.saved_outputs(&cursor.target, at)?.into_iter();
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        let mut last = None;
        for call in store.calls(&self.id)? {
            if call.name != "write_draft" {
                continue;
            }
            let item = executions.get(&call.call_id).copied();
            let operation = item.and_then(|i| self.selection_at(i));
            if item.is_some_and(|i| i < at) {
                ensure!(
                    operation.is_none_or(|(_, prior)| !cursor.same_publication(prior)),
                    "Publication boundary conflicts with an earlier selected operation"
                );
                continue;
            }
            // Apply revalidates after begin_call. Only the current pending
            // execution may still be in flight for this target.
            if call.status == "started" {
                let args: Value = serde_json::from_str(&call.arguments)?;
                ensure!(
                    args["path"] != cursor.target
                        || self
                            .pending
                            .first()
                            .is_some_and(|p| p.local_id() == call.call_id),
                    "Unresolved draft write in the tool ledger"
                );
            }
            if call.status != "completed" {
                continue;
            }
            let output = call.result.as_deref().context("Missing draft receipt")?;
            let Some(save) = DraftSave::parse(&call, output)? else {
                continue;
            };
            if save.args["path"] != cursor.target {
                continue;
            }
            ensure!(
                outputs.next() == Some((call.call_id.as_str(), output)),
                "Missing or inconsistent draft save history"
            );
            ensure!(
                operation.is_some_and(|(start, previous)| start >= at && previous == &cursor),
                "Draft save belongs to a different decision or target"
            );
            cursor.advance(w, self, &save)?;
            last = Some(call.call_id);
        }
        ensure!(outputs.next().is_none(), "Missing draft save receipt");
        if let Some(id) = last {
            ensure!(
                self.reviewed_save(w, &cursor.target)
                    .and_then(|r| r.execution_id.as_ref())
                    == Some(&id),
                "Missing verified draft save"
            );
        }
        Ok(cursor)
    }

    // Replay the workflow's completed ledger writes in order. History can
    // disprove a missing or reordered write, never authorize one by itself.
    pub(super) fn reviewed_lineage(
        &self,
        w: &Workspace,
        start: usize,
        saves: &[DraftSave],
        operations: &[&ArchivedSelection],
    ) -> bool {
        let Some(first) = operations.first() else {
            return false;
        };
        let target = &first.selection;
        let Ok(outputs) = self.saved_outputs(&target.target, start) else {
            return false;
        };
        if saves.len() != outputs.len()
            || saves.iter().zip(outputs).any(|(save, (id, output))| {
                id != save.execution_id
                    || serde_json::from_str::<Value>(output).ok().as_ref() != Some(&save.result)
            })
        {
            return false;
        }

        let mut adopted = 0;
        let mut end = start;
        for (i, save) in saves.iter().enumerate() {
            let Some(index) = self.execution_index(&save.execution_id) else {
                return false;
            };
            if index < end || index >= self.history.len() {
                return false;
            }
            let selected = self.selection_at(index);
            if let Some((at, selection)) = selected {
                let Some(child) = operations.get(adopted) else {
                    return false;
                };
                let Some(range) = &child.history_range else {
                    return false;
                };
                if at < end || range.end > self.history.len() {
                    return false;
                }
                if range.start == at && range.contains(&index) && &child.selection == selection {
                    end = range.end;
                    adopted += 1;
                } else if index >= range.start || !child.selection.same_decision(selection) {
                    // A confirmed but unapplied attempt can precede a retry
                    // of this exact decision. It cannot satisfy the child.
                    return false;
                }
            }
            if adopted == 0 && selected.is_none() {
                continue;
            }
            let identity = selected.map_or(target, |(_, selection)| selection);
            let review = if i == 0 {
                identity.confirmed_create(w, self, start, save)
            } else {
                identity.archived_revision(w, self, save, &saves[i - 1], selected.is_some())
            };
            let Ok(review) = review else {
                return false;
            };
            // A confirmed predecessor may predate adoption. Require each applied
            // unit from its own adoption save through every subsequent revision.
            if !operations[..adopted]
                .iter()
                .all(|child| child.selection.applied_in(w, review))
            {
                return false;
            }
        }
        adopted == operations.len()
    }
}

impl Session {
    /// Bind only an actual saved, replayable review, never an inventory of reads.
    pub(super) fn bind_reviewed_criteria(
        &self,
        w: &Workspace,
        packet: &mut grounding::Packet,
    ) -> Result<()> {
        let r = records::Records::for_edit(w)?;
        let scope = crate::traceability::case_scope(&r, &parse_note(&packet.candidate)?.0)?;
        let saves = self.reviewed_saves(w)?;
        // A pinned requirement in the packet alone cannot vouch for a
        // derived unit. Its own save must replay at the identical bytes.
        if scope.requirements.iter().any(|req| {
            saves
                .get(&req.path)
                .is_none_or(|o| o.candidate_sha256 != req.hash)
        }) {
            return Ok(());
        }
        for (id, ac) in scope.criteria {
            let p = r.by_id(&id)?;
            let Some(observation) = saves.get(&p.path).filter(|o| o.candidate_sha256 == p.hash)
            else {
                continue;
            };
            let review = observation.replay(&observation.packet)?;
            let Some((_, text)) = crate::traceability::declarations(&p.body)
                .into_iter()
                .find(|(label, _)| label == &ac)
            else {
                continue;
            };
            let mut units = observation.packet.units.iter().filter(|u| u.text == text);
            let Some(unit) = units.next() else {
                continue;
            };
            if units.next().is_some()
                || !review.assessments.iter().any(|a| {
                    a.unit_id == unit.id
                        && a.classification == grounding::Classification::Supported
                        && !a.evidence.is_empty()
                })
            {
                continue;
            }
            let mut lines = observation
                .packet
                .candidate
                .lines()
                .enumerate()
                .filter(|(_, s)| *s == text);
            if let Some((line, _)) = lines.next()
                && lines.next().is_none()
            {
                packet
                    .reviewed_ac_lines
                    .entry(p.path.clone())
                    .or_default()
                    .insert(line + 1);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod publication_window_tests {
    use super::*;
    #[test]
    // Synthetic completed observations from the f321581 release and
    // three previews. Session::completed_dispatch independently authenticates
    // the reservation before supported_candidate can use this response.
    fn completed_preview_receipts_replay_only_as_history() {
        for bytes in [
            include_str!("../../tests/fixtures/f321581-ChatCompletions.json"),
            include_str!("../../tests/fixtures/f321581-Responses.json"),
            include_str!("../../tests/fixtures/2a83bd7-ChatCompletions.json"),
            include_str!("../../tests/fixtures/2a83bd7-Responses.json"),
            include_str!("../../tests/fixtures/205bfb7-ChatCompletions.json"),
            include_str!("../../tests/fixtures/205bfb7-Responses.json"),
            include_str!("../../tests/fixtures/e91b853-ChatCompletions.json"),
            include_str!("../../tests/fixtures/e91b853-Responses.json"),
        ] {
            let r: grounding::Observation = serde_json::from_str(bytes).unwrap();
            let valid = |x: &grounding::Observation| {
                supported_response(x, &r.packet.path, &r.candidate_sha256).unwrap_or(false)
            };
            assert!(valid(&r));
            assert_ne!(r.packet.fingerprint().unwrap(), r.packet_sha256);
            assert!(r.packet.review_step(&[&r], &[], 0).is_err());
            for mutation in 0..9 {
                let mut x = r.clone();
                match mutation {
                    0 if x.packet.reviewed_ac_lines.is_empty() => {
                        x.packet
                            .reviewed_ac_lines
                            .entry("injected".into())
                            .or_default()
                            .insert(1);
                    }
                    0 => x.packet.reviewed_ac_lines.clear(),
                    1 => x.packet_sha256 = "0".repeat(64),
                    2 => x.response = None,
                    3 => x.state = "started".into(),
                    4 => x.packet.sources[0].content.push('!'),
                    5 => x.terminal.as_mut().unwrap().transport.completed = false,
                    6 => x.review.as_mut().unwrap().assessments[0]
                        .rationale
                        .push('!'),
                    7 => x.response.as_mut().unwrap()["calls"][0]["arguments"] = json!("{}"),
                    _ => x.packet.candidate.push(' '),
                }
                assert!(!valid(&x));
            }
        }
    }
    #[test]
    fn recorded_support_does_not_authorize_a_new_dispatch() {
        let data: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/source-journal-022.json"))
                .unwrap();
        let session: Session = serde_json::from_value(data["session"].clone()).unwrap();
        let original = session.draft_reviews.last().unwrap();
        let valid = |r: &grounding::Observation| {
            supported_response(r, &original.packet.path, &original.candidate_sha256)
                .unwrap_or(false)
        };
        assert!(valid(original));
        assert!(!session.completed_dispatch(original).unwrap());
        assert!(session.source_journal_dispatch(original).unwrap());
        assert_ne!(
            original.packet_sha256,
            original.packet.fingerprint().unwrap()
        );
        assert!(
            original
                .packet
                .review_step(&[original], &original.execution_scopes, 0)
                .is_err()
        );
        for defect in [
            "source",
            "pin",
            "digest",
            "response",
            "assessment",
            "candidate",
            "scope",
        ] {
            let mut broken = original.clone();
            match defect {
                "source" => broken.packet.sources[0].content.push('!'),
                "pin" => broken.packet.sources[0].sha256 = "0".repeat(64),
                "digest" => broken.packet_sha256 = "0".repeat(64),
                "response" => {
                    broken.response.as_mut().unwrap()["calls"][0]["arguments"] = json!("{}")
                }
                "assessment" => broken.review.as_mut().unwrap().assessments[0]
                    .rationale
                    .push('!'),
                "candidate" => broken.packet.candidate.push('!'),
                _ => broken.packet.delivery_focused = !broken.packet.delivery_focused,
            }
            assert!(!valid(&broken), "{defect}");
        }
    }

    #[test]
    fn only_replay_source_renewals_after_the_published_revision() {
        // v1 saved, renewal #4 creates the published v2. Renewal #8
        // follows publication with the same ordinary execution checkpoint.
        for (review, anchor) in [(Some(6), None), (None, Some(4))] {
            let window = PublicationWindow {
                history: 2,
                review,
                snapshot: None,
            };
            assert!(!window.includes(4, anchor));
            assert!(window.includes(8, anchor));
        }
    }
}
