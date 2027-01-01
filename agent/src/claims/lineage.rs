//! A scope walk verifies every edge before coalescing shared ancestors.
//! Its inventory is for pending decisions, never a union of citation rights.
use crate::{
    grounding::design_parent,
    records::{Records, positive_version},
    traceability,
    workspace::Document,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

fn pinned(pins: &[Value], doc: &Document) -> bool {
    pins.iter()
        .any(|c| c["path"] == doc.path && c["sha256"] == doc.hash)
}

fn design_edges(r: &Records, m: &Value) -> Result<Vec<Document>> {
    let Some((field, kind)) = design_parent(crate::tools::string(m, "type")?) else {
        return Ok(Vec::new());
    };
    let docs = r.targets(m.get(field), &[kind])?;
    ensure!(
        !docs.is_empty(),
        "Scoped design needs an explicit {kind} in {field}"
    );
    Ok(docs)
}

fn proposed(m: &Value) -> Result<()> {
    ensure!(
        m["work_type"] == "feature" && m["delivery_status"] == "proposed",
        "Only proposed feature design is eligible"
    );
    Ok(())
}

pub(crate) fn design(r: &Records, d: &Document, pins: &[Value]) -> Result<Vec<Document>> {
    let m = &d.metadata;
    let mut owners = BTreeMap::new();
    let mapped = d.kind == "testcase" && m["covers_ac"].as_array().is_some_and(|a| !a.is_empty());
    let mut level = if mapped {
        let scope = traceability::case_scope(r, m)?;
        for (id, ac) in &scope.criteria {
            let p = r.by_id(id)?;
            ensure!(
                pinned(pins, p),
                "Read and pin the current acceptance item {}",
                p.path
            );
            proposed(&p.metadata)?;
            ensure!(
                p.metadata["doc_status"] == "draft",
                "Expected draft acceptance item"
            );
            positive_version(&p.metadata)?;
            traceability::verify_basis(r, p, ac)?;
            traceability::product_parents(r, p)?;
            owners.insert(p.path.clone(), p.clone());
        }
        for label in traceability::declared_criteria(&d.body) {
            ensure!(
                scope.criteria.iter().any(|(_, ac)| ac == &label),
                "Body declares {label} outside covers_ac"
            );
        }
        scope.requirements
    } else {
        let docs = design_edges(r, m)?;
        for doc in &docs {
            ensure!(
                pinned(pins, doc),
                "Pin the current parent {} at {}",
                doc.kind,
                doc.path
            );
        }
        docs
    };
    if d.kind == "pbi" {
        proposed(m)?;
        traceability::product_parents(r, d)?;
        // Validate the mapping even on a native audit or guided submission
        // that does not construct an ordinary Chat inheritance packet.
        mapped_declarations(r, d)?;
    }
    let mut out = owners.into_values().collect::<Vec<_>>();
    let mut expanded = BTreeSet::new();
    while !level.is_empty() {
        let mut next = BTreeMap::new();
        for child in level {
            if !expanded.insert(child.path.clone()) {
                continue;
            }
            positive_version(&child.metadata)?;
            for parent in design_edges(r, &child.metadata)? {
                ensure!(
                    child.metadata["sources"]
                        .as_array()
                        .is_some_and(|links| links
                            .iter()
                            .any(|s| s["resource"] == parent.path && s["sha256"] == parent.hash)),
                    "Parent lineage changed or lacks a source pin at {}",
                    parent.path
                );
                next.insert(parent.path.clone(), parent);
            }
            out.push(child);
        }
        level = next.into_values().collect();
    }
    if d.kind == "testcase"
        && !mapped
        && let Some(owner) = crate::grounding::legacy_acceptance_parent(r, d, pins, &out)?
    {
        out.insert(0, owner);
    }
    Ok(out)
}

/// A sibling is not on the path to a direct hold just because it was
/// traversed earlier. Shared ancestors still apply to every child branch.
pub(crate) fn segment<'a>(
    r: &Records,
    parents: &'a [Document],
    direct: &BTreeSet<String>,
) -> Result<Vec<&'a Document>> {
    let mut segment = BTreeSet::new();
    let mut selected = Vec::new();
    for doc in parents.iter().rev() {
        let inherited = if let Some((field, kind)) = design_parent(&doc.kind) {
            r.targets(doc.metadata.get(field), &[kind])?
                .iter()
                .any(|p| segment.contains(&p.path))
        } else {
            false
        };
        if direct.contains(&doc.path) || inherited {
            segment.insert(doc.path.clone());
            selected.push(doc);
        }
    }
    Ok(selected)
}

/// Resolve a declaration by its physical body line, not a heading containing
/// the same words. The exact owner, label, mapping and basis must all agree.
pub(super) fn criterion(r: &Records, owner: &Document, ac: &str) -> Result<(usize, Vec<Document>)> {
    traceability::verify_basis(r, owner, ac)?;
    let reqs = traceability::criterion_requirements(r, owner, ac)?;
    let mut matches = traceability::declarations(&owner.body)
        .into_iter()
        .filter(|(id, _)| id == ac);
    let (_, text) = matches.next().context("Missing acceptance declaration")?;
    ensure!(
        matches.next().is_none(),
        "Duplicate acceptance declaration {ac}"
    );
    let raw = r.workspace.read(&owner.path)?;
    let mut lines = raw.lines().enumerate().filter(|(_, s)| *s == text);
    let (i, _) = lines.next().context("Missing physical AC line")?;
    ensure!(lines.next().is_none(), "Ambiguous physical AC line");
    Ok((i + 1, reqs))
}

fn mapped_declarations(r: &Records, d: &Document) -> Result<Vec<(String, Vec<Document>)>> {
    if d.metadata["satisfies"]
        .as_array()
        .is_none_or(|s| s.len() <= 1)
    {
        return Ok(Vec::new());
    }
    traceability::declarations(&d.body)
        .into_iter()
        .map(|(id, line)| Ok((line, traceability::criterion_requirements(r, d, &id)?)))
        .collect()
}

/// A requirement can substantiate the AC mapped to it. Other requirements
/// may appear as context but cannot qualify that unit or its stored proof.
pub(super) fn unit_requirements(
    r: &mut Records,
    p: &crate::grounding::Packet,
    m: &Value,
) -> Result<BTreeMap<usize, BTreeSet<String>>> {
    let mut map = BTreeMap::new();
    if m["type"] == "pbi" && m["satisfies"].as_array().is_some_and(|s| s.len() > 1) {
        let d = crate::records::parse_document(&p.path, &p.candidate)?;
        r.overlay(&d);
        for (line, targets) in mapped_declarations(r, &d)? {
            let unit = p
                .units
                .iter()
                .find(|u| u.text == line)
                .context("Missing AC review unit")?;
            map.insert(unit.id, targets.into_iter().map(|d| d.path).collect());
        }
    }
    Ok(map)
}
