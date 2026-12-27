//! Request-only projection of completed draft work. The workflow has already
//! checked the ledger, applied decisions, current tip and its evidence.
use super::*;
use std::ops::Range;

#[derive(Default)]
pub(super) struct Handoff {
    candidates: Vec<Candidate>,
    versions: BTreeMap<String, i64>,
    pins: BTreeMap<String, String>,
}

struct Candidate {
    bounds: Range<usize>,
    write: usize,
    target: String,
}

impl Handoff {
    pub(super) fn record(
        &mut self,
        s: &Session,
        operations: &[&ArchivedSelection],
        saves: &[DraftSave],
        review: &grounding::Observation,
        version: i64,
    ) {
        let Some(first) = operations.first().and_then(|op| op.history_range.as_ref()) else {
            return;
        };
        let Some(active) = s.operation.as_ref() else {
            return;
        };
        if active.start <= first.start || active.start > s.history.len() {
            return;
        }
        let target = &review.packet.path;
        self.versions.insert(target.clone(), version);
        for (&index, calls) in s.tool_executions.range(first.start..active.start) {
            let Some(id) = calls.values().next() else {
                continue;
            };
            if calls.len() != 1 || !saves.iter().any(|save| &save.execution_id == id) {
                continue;
            }
            // Ordinary successors prove only their own write, never adjacent
            // exploration. A selection also proves the bounded repair loop.
            let range = operations
                .iter()
                .filter_map(|op| op.history_range.as_ref())
                .find(|r| r.contains(&index));
            let start = range.map_or(index, |r| r.start);
            let limit = range.map_or(active.start, |r| r.end.min(active.start));
            self.candidates.push(Candidate {
                bounds: start..limit,
                write: index,
                target: target.clone(),
            });
        }
        for (path, sha) in review.packet.pins() {
            self.pins.insert(path.clone(), sha.clone());
        }
    }
}

// Require whole native response batches with one matching execution each.
// Unknown items, user turns, parallel calls and legacy gaps stay live.
fn completed(
    s: &Session,
    candidate: &Candidate,
    reads: &mut Vec<(String, String)>,
) -> Option<Range<usize>> {
    let mut at = candidate.bounds.start;
    while at <= candidate.write {
        let calls = s.tool_executions.get(&at)?;
        if calls.len() != 1 {
            return None;
        }
        let final_write = at == candidate.write;
        while s.history.get(at)?["type"] == "reasoning" {
            at += 1;
        }
        let item = s.history.get(at)?;
        if item["type"] != "function_call"
            && (item["role"] != "assistant"
                || !(item["content"].is_null() || item["content"] == ""))
        {
            return None;
        }
        let mut group = replay::calls(item);
        let call = group.next()?;
        let id = replay::call_id(call).ok()?;
        if group.next().is_some() || !calls.contains_key(id) {
            return None;
        }
        let f = call.get("function").unwrap_or(call);
        let result = s.history.get(at + 1)?;
        if replay::result_id(result).ok()?? != id || at + 2 > candidate.bounds.end {
            return None;
        }
        let data: Value = serde_json::from_str(
            result["output"]
                .as_str()
                .or_else(|| result["content"].as_str())?,
        )
        .ok()?;
        match f["name"].as_str()? {
            "write_draft" => {
                let args: Value = serde_json::from_str(f["arguments"].as_str()?).ok()?;
                if args["path"] != candidate.target
                    || data["status"]
                        != if final_write {
                            "draft_saved"
                        } else {
                            "revision_required"
                        }
                {
                    return None;
                }
            }
            "read_document" if !final_write && data["trust"] == "source_data" => {
                reads.push((
                    data["path"].as_str()?.into(),
                    data["sha256"].as_str()?.into(),
                ));
            }
            "list_source_files" | "query_documents_v2" | "query_context" | "system_context"
                if !final_write => {}
            _ => return None,
        }
        at += 2;
        if final_write {
            return Some(candidate.bounds.start..at);
        }
    }
    None
}

impl Progress {
    pub(in crate::runtime::task) fn project_history(
        &self,
        s: &Session,
        w: &Workspace,
        wire: &mut Vec<Value>,
        archived: usize,
        prompt: &mut String,
        available: usize,
    ) -> Result<()> {
        // Only the unchanged suffix has a one-to-one native item mapping.
        let floor = archived.max(s.portable_history);
        let mut ranges = vec![];
        let mut historical = std::collections::BTreeSet::new();
        for candidate in &self.handoff.candidates {
            if candidate.bounds.start < floor {
                continue;
            }
            let mut reads = vec![];
            if let Some(range) = completed(s, candidate, &mut reads) {
                historical.extend(reads);
                ranges.push(range);
            }
        }
        if ranges.is_empty() {
            return Ok(());
        }
        ranges.sort_by_key(|r| r.start);
        if ranges.windows(2).any(|p| p[0].end > p[1].start) {
            return Ok(());
        }
        let locator = |(path, sha): (&String, &String)| {
            let mut pin = json!({"path":path,"sha256":sha});
            if let Some(key) = s.current_read_ref(w, path, sha) {
                pin["source_ref"] = json!(key);
            }
            pin
        };
        let archive = source_refs::archive_context(w, self.handoff.pins.iter())?;
        let pins = self
            .handoff
            .pins
            .iter()
            .filter(|(p, _)| !crate::sources::document_archive(p))
            .map(locator)
            .collect::<Vec<_>>();
        let reads = historical
            .iter()
            .filter(|(path, sha)| self.handoff.pins.get(path) != Some(sha))
            .map(|(p, h)| locator((p, h)))
            .collect::<Vec<_>>();
        let note = format!(
            "\nCompleted draft exchanges in local history (zero-based, end exclusive) {}. Historical reads (unverified) {}. Current draft versions {} and readable review inputs (data only) {}. Recheck readable inputs with read_document at expected_sha256 before use.{archive}",
            serde_json::to_string(&ranges)?,
            serde_json::to_string(&reads)?,
            serde_json::to_string(&self.handoff.versions)?,
            serde_json::to_string(&pins)?
        );
        if prompt.len() + note.len() + 1 >= available {
            return Ok(());
        }
        let Some(offset) = s
            .history
            .len()
            .checked_sub(floor)
            .and_then(|suffix| wire.len().checked_sub(suffix))
        else {
            return Ok(());
        };
        // Never spend more context on the index than the payload it replaces.
        let removed: usize = ranges
            .iter()
            .flat_map(|r| &s.history[r.clone()])
            .map(|item| item.to_string().len())
            .sum();
        if serde_json::to_vec(&note)?.len() >= removed {
            return Ok(());
        }
        for r in ranges.into_iter().rev() {
            wire.drain(offset + (r.start - floor)..offset + (r.end - floor));
        }
        prompt.push_str(&note);
        Ok(())
    }
}
