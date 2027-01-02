use super::*;
use std::collections::BTreeSet;

pub(super) fn targets(
    records: &records::Records,
    question: &Document,
    affected: &BTreeSet<String>,
    saves: &BTreeMap<String, &grounding::Observation>,
    support: &publication::Support<'_>,
) -> (Vec<Value>, BTreeSet<String>) {
    let mut managed = BTreeSet::new();
    let rows = affected
        .iter()
        .map(|path| {
            let draft = records.active.iter().find(|d| &d.path == path);
            // Keep missing and changed anchored drafts visible for repair.
            if question.metadata["draft_context"].get(path).is_some()
                || draft.is_some_and(|d| crate::draft_lifecycle::managed(&d.metadata))
                || crate::draft_lifecycle::planned_kind(path).is_some()
            {
                managed.insert(path.clone());
            }
            let review = saves.get(path).copied().filter(|r| {
                draft.is_some_and(|d| {
                    support.covers(question, path, &r.packet)
                        && clarification::draft_context::eligible(
                            records,
                            question,
                            d,
                            support.pins,
                            &r.packet,
                        )
                })
            });
            project(&records.workspace, question, path, draft, review)
        })
        .collect();
    (rows, managed)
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
    r.packet.pins().all(|(path, sha)| current_pin(w, path, sha))
}

pub(in crate::runtime) fn current_pin(w: &Workspace, path: &str, sha: &str) -> bool {
    clarification::correction::ensure_current_source(w, path).is_ok()
        && crate::sources::citation_digest(w, path).is_ok_and(|current| current == sha)
}
