//! A direct approval pins the draft before it can cite the approval.
//! Reverse only the recorded adoption operation and compare exact bytes.
//! Never use semantic equivalence, a matching ID or a matching block alone.
use super::*;
use crate::workspace::{hash, note};
use anyhow::ensure;

pub(crate) fn adopted(r: &Records, decision: &Document, target: &Document) -> bool {
    decision.kind == "decision"
        && decision.metadata["workflow_status"] == "accepted"
        && matches!(target.kind.as_str(), "plan" | "delivery_plan" | "uat")
        && verify(r, decision, target).is_ok()
}

fn verify(r: &Records, decision: &Document, target: &Document) -> Result<()> {
    let Pin::Stale(approved) = resolver::pin(decision, target)? else {
        anyhow::bail!("Expected an approved predecessor")
    };
    ensure!(
        decision.metadata["affected_records"]
            .as_array()
            .is_some_and(|links| links
                .iter()
                .filter_map(Value::as_str)
                .any(|raw| matches!(reference(r,raw),Ok((t,None)) if t.path==target.path))),
        "Direct approval requires whole-record scope"
    );
    ensure!(
        hash(note(target.metadata.clone(), &target.body)?.as_bytes()) == target.hash,
        "Changed adoption bytes"
    );
    if r.candidate_path.as_ref() == Some(&target.path) {
        let disk = hash(r.workspace.read(&target.path)?.as_bytes());
        ensure!(
            disk == approved || disk == target.hash,
            "Changed approval predecessor"
        );
    }
    if target.kind == "uat" {
        let scope = crate::delivery::recorded(target)?;
        let row = &scope["records"]["decision_evidence"]
            [decision.id.as_deref().context("Missing decision ID")?];
        ensure!(
            row["path"] == decision.path
                && row["sha256"] == decision.hash
                && row["type"] == "decision",
            "Missing approval receipt"
        );
    }
    compare(r, decision, target, approved)
}

// Before the editor seals a UAT there is no receipt to inspect. The
// inventory still contains the actual draft. Check it before capturing.
pub(crate) fn check_uat_draft(r: &Records, decision: &Document, target: &Document) -> Result<()> {
    let prior = r.by_id(target.id.as_deref().context("Missing UAT ID")?)?;
    ensure!(
        prior.path == target.path
            && resolver::pin(decision, prior)? == Pin::Current
            && hash(r.workspace.read(&prior.path)?.as_bytes()) == prior.hash,
        "Changed UAT predecessor"
    );
    compare(r, decision, target, &prior.hash)
}

fn compare(r: &Records, decision: &Document, target: &Document, approved: &str) -> Result<()> {
    let mut prior = target.metadata.clone();
    let field = if target.kind == "uat" {
        ensure!(
            prior["workflow_status"] == "accepted",
            "Expected accepted UAT"
        );
        prior.as_object_mut().unwrap().remove("delivery_scope");
        prior["workflow_status"] = json!("draft");
        "decision_evidence"
    } else {
        ensure!(
            prior["doc_status"] == "draft" && resolver::pin(target, decision)? == Pin::Current,
            "Expected a pinned plan draft"
        );
        let version = positive_version(&prior)?;
        ensure!(version > 1, "Missing previous plan version");
        prior["version"] = json!(version - 1);
        let pins = prior["sources"].as_array_mut().context("Missing sources")?;
        let i = pins
            .iter()
            .position(|p| p["resource"] == decision.path)
            .context("Missing decision")?;
        ensure!(
            pins.remove(i) == json!({"resource":decision.path,"sha256":decision.hash}),
            "Changed decision pin"
        );
        let paths = prior["evidence_paths"]
            .as_array_mut()
            .context("Missing evidence paths")?;
        ensure!(
            paths.get(i).is_some_and(|p| p == &decision.path),
            "Missing decision path"
        );
        paths.remove(i);
        "basis"
    };
    let refs = prior[field]
        .as_array_mut()
        .context("Missing direct approval")?;
    let mut found = None;
    for (i, link) in refs.iter().enumerate() {
        let (t, anchor) = reference(r, link.as_str().context("Expected approval link")?)?;
        if t.path == decision.path {
            ensure!(
                anchor.is_none() && found.replace(i).is_none(),
                "Expected one whole decision"
            );
        }
    }
    refs.remove(found.context("Missing decision link")?);
    let empty = refs.is_empty();
    let matches =
        |m: Value| -> Result<bool> { Ok(hash(note(m, &target.body)?.as_bytes()) == approved) };
    if empty && !matches(prior.clone())? {
        prior.as_object_mut().unwrap().remove(field);
    }
    ensure!(matches(prior)?, "Changed approval scope");
    Ok(())
}

pub(super) fn input_pin<'a>(
    r: &Records,
    d: &'a Document,
    rel: Relation,
    t: &Document,
) -> Result<Pin<'a>> {
    let pin = resolver::pin(d, t)?;
    if rel == Relation::Affected && matches!(pin, Pin::Stale(_)) && adopted(r, d, t) {
        return Ok(Pin::Current);
    }
    Ok(pin)
}
