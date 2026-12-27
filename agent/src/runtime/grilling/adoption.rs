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

pub(in crate::runtime) fn current_pins(w: &Workspace, r: &grounding::Observation) -> bool {
    r.packet.pins().all(|(path, sha)| {
        clarification::correction::ensure_current_source(w, path).is_ok()
            && crate::sources::citation_digest(w, path).is_ok_and(|current| &current == sha)
    })
}
