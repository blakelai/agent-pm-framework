//! Read-only proof over the existing native ledger, review log and replay.
//! Operation receipts can report a save even when review evidence is missing.
//! Neither historical proof nor replay grants permission to write. Callers
//! still check current files, pins and decision scope.
use super::*;
use crate::{records, store::CallRecord};
use continuation::ArchivedSelection;
use decision_draft::Selection;
use std::collections::BTreeMap;

pub(super) struct DraftSave {
    pub(super) execution_id: String,
    pub(super) args: Value,
    pub(super) result: Value,
}

impl DraftSave {
    // The caller has already selected completed native write_draft calls.
    fn parse(call: &CallRecord, raw: &str) -> Result<Option<Self>> {
        let result: Value = serde_json::from_str(raw)?;
        if result["status"] != "draft_saved" {
            return Ok(None);
        }
        Ok(Some(Self {
            execution_id: call.call_id.clone(),
            args: serde_json::from_str(&call.arguments)?,
            result,
        }))
    }

    fn path(&self) -> Result<&str> {
        tools::string(&self.args, "path")
    }

    // Match the last observation first. A rejected repeat cannot borrow
    // support from an earlier review of the same packet.
    fn review<'a>(&self, s: &'a Session) -> Result<Option<&'a grounding::Observation>> {
        let path = self.path()?;
        if let Some(r) = s.draft_reviews.iter().rev().find(|r| {
            r.execution_id.as_deref().unwrap_or(&r.call_id) == self.execution_id
                && r.packet.path == path
                && self.result["grounding_review"]["packet_sha256"] == r.packet_sha256
        }) && let Some(sha) = self.result["sha256"].as_str()
            && supported_candidate(r, path, sha)?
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
            .context("Missing verified BRD review")?;
        let meta = parse_note(&review.packet.candidate)?.0;
        let version = records::positive_version(&meta)?;
        ensure!(
            review.execution_id.as_deref() == Some(self.execution_id.as_str())
                && selection.matches_draft(&meta),
            "Invalid BRD save identity"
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
        && r.packet.fingerprint()? == r.packet_sha256)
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

    // Session-wide proof includes finalized renewals. Path and candidate
    // identity are historical facts even when today's source pins are stale.
    pub(super) fn reviewed_saves<'a>(
        &'a self,
        w: &'a Workspace,
    ) -> Result<BTreeMap<String, &'a grounding::Observation>> {
        enum Latest<'a> {
            Reviewed(&'a grounding::Observation),
            Initial(String),
            Unverified,
        }
        if self.draft_reviews.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut latest = BTreeMap::new();
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        for call in store.calls(&self.id)? {
            if call.name != "write_draft" || call.status != "completed" {
                continue;
            }
            let raw = call.result.as_deref().context("Missing result")?;
            let Some(save) = DraftSave::parse(&call, raw)? else {
                continue;
            };
            let path = save.path()?;
            // Ledger order decides which ordinary execution counts. Keep a
            // missing proof distinct from a path with no ordinary writes.
            let tip = if let Some(review) = save.review(self)? {
                Latest::Reviewed(review)
            } else if !latest.contains_key(path)
                && save.args.get("expected_hash") == Some(&Value::Null)
                && save.result.get("grounding_review").is_none()
                && let Some(sha) = save.result["sha256"].as_str()
            {
                // A legacy create has no review ordinal. It can only be
                // the input to a confirmed renewal, never proof on its own.
                Latest::Initial(sha.to_owned())
            } else {
                Latest::Unverified
            };
            latest.insert(path.to_owned(), tip);
        }
        // Renewals have no ledger ordinal. Compare verified review requests
        // across routes, never a ledger ID with a request number. An unmatched
        // successor cannot be ordered by borrowing an older review's hash.
        for (path, before, review) in self.committed_source_changes(w) {
            let newer = match latest.get(path) {
                None => true,
                Some(Latest::Reviewed(prior)) => prior.request_number < review.request_number,
                Some(Latest::Initial(sha)) => sha == before,
                Some(Latest::Unverified) => false,
            };
            if newer {
                latest.insert(path.to_owned(), Latest::Reviewed(review));
            }
        }
        Ok(latest
            .into_iter()
            .filter_map(|(path, tip)| match tip {
                Latest::Reviewed(review) => Some((path, review)),
                _ => None,
            })
            .collect())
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
            if result["status"] != "draft_saved" {
                continue;
            }
            let execution = self.tool_execution_at(index, wire);
            // Ordinary BRDs can be saved without a preview. Their isolated
            // review identifies the target even if the ledger row is missing.
            if result["applied_preview"]["path"] == target
                || execution.is_some_and(|id| reviewed.contains(id))
            {
                let id = execution.context("Missing BRD execution")?;
                saves.push((id, output));
            }
        }
        Ok(saves)
    }

    // Ownership and workflow projection need a unique dispatch position
    // for this execution. Selection replay additionally rejects duplicates
    // anywhere in the map, including within one dispatch.
    pub(super) fn execution_index(&self, execution: &str) -> Option<usize> {
        let mut positions = self
            .tool_executions
            .iter()
            .filter(|(_, calls)| calls.values().any(|id| id == execution));
        let (&index, _) = positions.next()?;
        positions.next().is_none().then_some(index)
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
                    "Unresolved BRD write in the tool ledger"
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
                "Missing or inconsistent BRD save history"
            );
            ensure!(
                operation.is_some_and(|(start, previous)| start >= at && previous == &cursor),
                "BRD save belongs to a different decision or target"
            );
            cursor.advance(w, self, &save)?;
            last = Some(call.call_id);
        }
        ensure!(outputs.next().is_none(), "Missing BRD save receipt");
        if let Some(id) = last {
            ensure!(
                self.reviewed_save(w, &cursor.target)
                    .and_then(|r| r.execution_id.as_ref())
                    == Some(&id),
                "Missing verified BRD save"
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
