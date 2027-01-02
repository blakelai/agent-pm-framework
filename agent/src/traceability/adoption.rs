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
    let status = if target.kind == "uat" {
        let scope = crate::delivery::recorded(target)?;
        let row = &scope["records"]["decision_evidence"]
            [decision.id.as_deref().context("Missing decision ID")?];
        ensure!(
            row["path"] == decision.path
                && row["sha256"] == decision.hash
                && row["type"] == "decision",
            "Missing approval receipt"
        );
        // The first direct-adoption receipts supported draft only. Even
        // that legacy form must reproduce the exact immutable input hash.
        Some(match row.get("approved_uat_status") {
            Some(value) => value
                .as_str()
                .context("Invalid previous UAT status")?
                .to_owned(),
            None => "draft".to_owned(),
        })
    } else {
        None
    };
    compare(r, decision, target, approved, status.as_deref())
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
    compare(
        r,
        decision,
        target,
        &prior.hash,
        prior.metadata["workflow_status"].as_str(),
    )
}

fn compare(
    r: &Records,
    decision: &Document,
    target: &Document,
    approved: &str,
    status: Option<&str>,
) -> Result<()> {
    let mut prior = target.metadata.clone();
    let field = if target.kind == "uat" {
        ensure!(
            prior["workflow_status"] == "accepted",
            "Expected accepted UAT"
        );
        prior.as_object_mut().unwrap().remove("delivery_scope");
        let state = status.context("Missing prior UAT state")?;
        prior["workflow_status"] = json!(state);
        ensure!(
            crate::delivery::states("uat").contains(&state) && !crate::delivery::historical(&prior),
            "Ineligible UAT predecessor"
        );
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
