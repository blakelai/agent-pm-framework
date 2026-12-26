use super::*;
use std::collections::BTreeSet;

pub(super) fn targets(
    records: &records::Records,
    question: &Document,
    saves: &BTreeMap<String, &grounding::Observation>,
    support: &BTreeMap<String, String>,
) -> (Vec<Value>, BTreeSet<String>) {
    let strings = |field: &str| {
        question.metadata[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    };
    let paths = strings("affected_paths").filter_map(|p| records.scope_path(p).ok());
    let ids =
        strings("affected_ids").filter_map(|id| records.by_id(id).ok().map(|d| d.path.clone()));
    let mut brds = BTreeSet::new();
    let rows = paths
        .chain(ids)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|path| {
            let draft = records.active.iter().find(|d| d.path == path);
            // Classify for discovery only. Keep a published BRD visible even
            // when the current file has disappeared or changed kind.
            let kind = question.metadata["draft_context"][&path]["kind"]
                .as_str()
                .or_else(|| draft.map(|d| d.kind.as_str()));
            let is_brd = match kind {
                Some(kind) => kind == "brd",
                None => {
                    path.starts_with("04_Requirements/")
                        && path
                            .rsplit('/')
                            .next()
                            .is_some_and(|name| name.starts_with("BRD-"))
                }
            };
            if is_brd {
                brds.insert(path.clone());
            }
            let review = saves.get(&path).copied().filter(|r| {
                draft.is_some_and(|d| {
                    clarification::draft_context::eligible(records, question, d, support, &r.packet)
                })
            });
            project(&records.workspace, question, &path, draft, review)
        })
        .collect();
    (rows, brds)
}

fn project(
    w: &Workspace,
    question: &Document,
    path: &str,
    draft: Option<&Document>,
    saved: Option<&grounding::Observation>,
) -> Value {
    let digest = draft.map(|d| &d.hash);
    let cited = draft.is_some_and(|d| {
        d.metadata["sources"].as_array().is_some_and(|pins| {
            pins.iter()
                .any(|pin| pin["resource"] == question.path && pin["sha256"] == question.hash)
        })
    });
    let mut row = json!({"path":path,"sha256":digest,"state":"pending","cited":cited});
    if cited
        && let Some(r) = saved
        && digest == Some(&r.candidate_sha256)
        && let Some(unit) = r
            .review
            .as_ref()
            .and_then(|review| r.packet.applied_unit(review, question))
        && current_pins(w, r)
    {
        row["state"] = json!("reflected");
        row["review"] =
            json!({"kind":"automated_model_review","unit_id":unit,"packet_sha256":r.packet_sha256});
    }
    row
}

// Only a completed local execution can connect the isolated review to disk.
// Missing audit data must never affect publication or promote a preview.
pub(in crate::runtime) fn saves<'a>(
    w: &'a Workspace,
    s: &'a Session,
) -> Result<BTreeMap<String, &'a grounding::Observation>> {
    let mut saved = BTreeMap::new();
    if s.draft_reviews.is_empty() {
        return Ok(saved);
    }
    let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
    for call in store.calls(&s.id)? {
        if call.name != "write_draft" || call.status != "completed" {
            continue;
        }
        let result: Value =
            serde_json::from_str(call.result.as_deref().context("Missing result")?)?;
        if result["status"] != "draft_saved" {
            continue;
        }
        let args: Value = serde_json::from_str(&call.arguments)?;
        let path = tools::string(&args, "path")?;
        saved.remove(path);
        if let Some(r) = verified_review(s, &call.call_id, path, &result)? {
            saved.insert(path.to_owned(), r);
        }
    }
    // Source renewal commits in the session, without another write_draft call.
    // Both routes share the same ordered review log. A later ordinary save wins.
    for (path, _, review) in s.committed_source_changes(w) {
        if saved
            .get(path)
            .is_none_or(|prior| prior.request_number < review.request_number)
        {
            saved.insert(path.to_owned(), review);
        }
    }
    Ok(saved)
}

pub(in crate::runtime) fn current_pins(w: &Workspace, r: &grounding::Observation) -> bool {
    r.packet.pins().all(|(path, sha)| {
        clarification::correction::ensure_current_source(w, path).is_ok()
            && crate::sources::citation_digest(w, path).is_ok_and(|current| &current == sha)
    })
}

// Both adoption and revision lineage require a completed, supported review
// of exactly the saved candidate. Only adoption also needs an applied unit.
pub(in crate::runtime) fn verified_review<'a>(
    s: &'a Session,
    execution_id: &str,
    path: &str,
    result: &Value,
) -> Result<Option<&'a grounding::Observation>> {
    if let Some(r) = s.draft_reviews.iter().rev().find(|r| {
        r.execution_id.as_deref().unwrap_or(&r.call_id) == execution_id
            && r.packet.path == path
            && result["grounding_review"]["packet_sha256"] == r.packet_sha256
    }) && r.state == "completed"
        && r.outcome == Some(grounding::ReviewOutcome::Supported)
        && result["sha256"] == r.candidate_sha256
        && r.packet.candidate_sha256 == r.candidate_sha256
        && hash(r.packet.candidate.as_bytes()) == r.candidate_sha256
        && r.packet.fingerprint()? == r.packet_sha256
    {
        return Ok(Some(r));
    }
    Ok(None)
}
