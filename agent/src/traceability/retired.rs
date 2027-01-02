//! Historical observations never participate in current resolution. An old
//! source digest alone cannot establish whether a particular block existed.
use super::resolver::{Pin, Relation, View, canonical, pin, relations, resolve, validate_locator};
use crate::{
    records::{self, Records},
    workspace::{self, Document, Workspace},
};
use anyhow::{Result, ensure};
use serde_json::json;

fn observation(d: &Document, rel: Relation, t: &Document, block: &str) -> Option<String> {
    let identity = match pin(d, t).ok()? {
        Pin::Current => json!(["source", t.hash]),
        Pin::Stale(sha) => json!(["source", sha]),
        Pin::Absent
            if rel == Relation::Affected
                && d.kind == "decision"
                && d.metadata["workflow_status"] == "accepted" =>
        {
            json!(["scope", d.path, d.hash])
        }
        _ => return None,
    };
    Some(workspace::hash(
        json!([identity, t.path, t.kind, t.id, block])
            .to_string()
            .as_bytes(),
    ))
}
fn file(key: &str) -> String {
    format!("90_Agent/Locator-History-v1/{key}.sha256")
}

// Capture only observed, uniquely resolved typed blocks before replacement.
// Hash-only, create-only, no source text, consumer list or alternate graph.
pub(crate) fn observe(w: &Workspace, path: &str) -> Result<()> {
    let Ok(old) = records::read(w, path) else {
        return Ok(());
    };
    if !old.body.contains('^') || old.id.is_none() {
        return Ok(());
    }
    let r = Records::for_edit(w)?;
    for owner in r
        .active
        .iter()
        .filter(|d| d.path != path && d.metadata.get("delivery_scope").is_none())
    {
        for rel in relations(&owner.kind, View::InspectionAndEditPaths) {
            for raw in owner.metadata[rel.field()]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str())
                .filter(|s| s.contains("#^"))
            {
                let Ok((t, Some(block))) = resolve(&r, owner, rel, raw) else {
                    continue;
                };
                if t.path != path
                    || t.hash != old.hash
                    || matches!(pin(owner, t), Ok(Pin::Stale(_)))
                {
                    continue;
                }
                if let Some(key) = observation(owner, rel, t, block) {
                    let dest = w.path(&file(&key))?;
                    if dest.try_exists()? {
                        ensure!(observed(w, &key), "Invalid locator observation");
                    } else {
                        workspace::atomic_create(&dest, key.as_bytes())?;
                    }
                }
            }
        }
    }
    Ok(())
}
fn observed(w: &Workspace, key: &str) -> bool {
    w.path(&file(key)).is_ok_and(|p| {
        p.metadata().is_ok_and(|m| m.is_file() && m.len() == 64)
            && std::fs::read(p).is_ok_and(|bytes| bytes == key.as_bytes())
    })
}
pub(crate) fn prior<'a, 'b>(
    r: &'a Records,
    d: &Document,
    rel: Relation,
    raw: &'b str,
) -> Option<(&'a Document, &'b str)> {
    let t = canonical(r, raw).ok()?;
    let expected = rel.expected(d);
    if t.path == d.path
        || r.candidate_path.as_ref() == Some(&d.path)
        || (!expected.is_empty() && !expected.contains(&t.kind.as_str()))
        || (expected.is_empty() && rel == Relation::Origins)
    {
        return None;
    }
    let block = super::resolver::locator(raw)?;
    let id = block.strip_prefix('^')?;
    let count = crate::markdown::Prose::new(&t.body)
        .block_anchors()
        .filter(|(_, a)| *a == id)
        .count();
    if id.is_empty() || count > 1 {
        return None;
    }
    if count == 1 {
        return superseded(r, d, rel, t, Some(block))
            .ok()?
            .then_some((t, block));
    }
    if d.kind == "test_run" && rel == Relation::ExecutionEvidence {
        return super::execution::recorded_proof(r, d, t, block).then_some((t, block));
    }
    if d.metadata.get("delivery_scope").is_some() {
        return crate::delivery::recorded_locator(d, rel.field(), t, block).then_some((t, block));
    }
    if matches!(pin(d, t), Ok(Pin::Current)) {
        return None;
    }
    let key = observation(d, rel, t, block)?;
    if observed(&r.workspace, &key) {
        return Some((t, block));
    }
    if r.candidate_path.as_ref() == Some(&t.path) {
        let old = records::read(&r.workspace, &t.path).ok()?;
        if old.id == t.id
            && old.kind == t.kind
            && !matches!(pin(d, &old), Ok(Pin::Stale(_)))
            && validate_locator(&old, raw).is_ok()
        {
            return Some((t, block));
        }
    }
    None
}
/// Navigation may show the same retired block as an existing typed edge.
/// Match the resolved destination and exact locator, never the display label.
pub(crate) fn matches(r: &Records, d: &Document, path: &str, block: &str) -> bool {
    relations(&d.kind, View::InspectionAndEditPaths).any(|rel| {
        d.metadata[rel.field()]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .any(|raw| {
                super::resolver::locator(raw) == Some(block)
                    && prior(r, d, rel, raw).is_some_and(|(t, _)| t.path == path)
            })
    })
}

/// The same label can return with different semantics. An unversioned
/// historical scope that survived a replacement cannot authorize that label.
pub(super) fn superseded(
    r: &Records,
    d: &Document,
    rel: Relation,
    t: &Document,
    block: Option<&str>,
) -> Result<bool> {
    if d.kind != "decision"
        || d.metadata["workflow_status"] != "accepted"
        || !matches!(rel, Relation::Affected | Relation::DecisionEvidence)
    {
        return Ok(false);
    }
    match super::adoption::input_pin(r, d, rel, t)? {
        Pin::Current => Ok(false),
        Pin::Stale(_) => Ok(true),
        Pin::Absent => {
            let Some(key) = block.and_then(|b| observation(d, rel, t, b)) else {
                return Ok(false);
            };
            r.workspace
                .path(&file(&key))?
                .try_exists()
                .map_err(Into::into)
        }
    }
}
