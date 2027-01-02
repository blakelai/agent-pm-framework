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

pub(crate) fn recorded_design(records: &Records, d: &Document) -> Result<Vec<Document>> {
    let pins = d.metadata["sources"]
        .as_array()
        .context("Missing inherited pins")?
        .iter()
        .map(|s| serde_json::json!({"path":s["resource"],"sha256":s["sha256"]}))
        .collect::<Vec<_>>();
    design(records, d, &pins)
}

/// Resolve each branch before merging. The ancestry walk above emits
/// children before parents, so the reverse walk propagates only along edges.
pub(crate) fn pending_branches<'a>(
    r: &Records,
    parents: &'a [Document],
    registered_root: impl Fn(&Document) -> bool,
) -> Result<Vec<(&'a Document, BTreeSet<String>)>> {
    let mut by_path = BTreeMap::<String, BTreeSet<String>>::new();
    let mut selected = Vec::new();
    for doc in parents.iter().rev() {
        let mut roots = BTreeSet::new();
        if let Some((field, kind)) = design_parent(&doc.kind) {
            for parent in r.targets(doc.metadata.get(field), &[kind])? {
                if let Some(inherited) = by_path.get(&parent.path) {
                    roots.extend(inherited.iter().cloned());
                }
            }
        }
        if roots.is_empty() && registered_root(doc) {
            roots.insert(doc.path.clone());
        }
        if !roots.is_empty() {
            by_path.insert(doc.path.clone(), roots.clone());
            selected.push((doc, roots));
        }
    }
    Ok(selected)
}

/// Resolve a declaration by its physical body line, not a heading containing
/// the same words. The exact owner, label, mapping and basis must all agree.
pub(super) fn criterion(r: &Records, owner: &Document, ac: &str) -> Result<(usize, Vec<Document>)> {
    traceability::verify_basis(r, owner, ac)?;
    let reqs = traceability::criterion_requirements(r, owner, ac)?;
    let raw = r.workspace.read(&owner.path)?;
    ensure!(
        crate::workspace::hash(raw.as_bytes()) == owner.hash,
        "Acceptance item changed"
    );
    let (_, line) = declaration_position(owner, &raw, ac)?;
    Ok((line, reqs))
}

/// The packet counts nonblank lines. Source references count all physical
/// lines, including the property block. Never search for a matching string.
pub(crate) fn declaration_position(
    owner: &Document,
    raw: &str,
    ac: &str,
) -> Result<(usize, usize)> {
    let mut matches = traceability::located_declarations(&owner.body)
        .into_iter()
        .filter(|d| d.id == ac);
    let d = matches.next().context("Missing acceptance declaration")?;
    ensure!(
        matches.next().is_none(),
        "Duplicate acceptance declaration {ac}"
    );
    let unit = crate::grounding::unit_lines(&owner.body)
        .position(|(n, _)| n == d.body_line)
        .context("Missing AC review unit")?
        + 1;
    Ok((
        unit,
        raw.lines().count() - owner.body.lines().count() + d.body_line,
    ))
}

fn mapped_declarations(r: &Records, d: &Document) -> Result<Vec<(usize, Vec<Document>)>> {
    if d.metadata["satisfies"]
        .as_array()
        .is_none_or(|s| s.len() <= 1)
    {
        return Ok(Vec::new());
    }
    traceability::located_declarations(&d.body)
        .into_iter()
        .map(|decl| {
            Ok((
                decl.body_line,
                traceability::criterion_requirements(r, d, &decl.id)?,
            ))
        })
        .collect()
}

/// Existing snapshots may predate location-aware restrictions. Verify
/// recorded inheritance against the actual declaration before issuing handles.
pub(super) fn verify_recorded_edges(
    w: &crate::workspace::Workspace,
    path: &str,
    raw: &str,
    page: &super::Page,
) -> Result<()> {
    let d = crate::records::parse_document(path, raw)?;
    if d.kind != "pbi"
        || d.metadata["satisfies"]
            .as_array()
            .is_none_or(|a| a.len() < 2)
    {
        return Ok(());
    }
    let r = Records::for_edit(w)?;
    let offset = raw.lines().count() - d.body.lines().count();
    for (line, targets) in mapped_declarations(&r, &d)? {
        let claim = page
            .claims
            .iter()
            .find(|c| c.line == Some(offset + line))
            .context("Missing recorded AC")?;
        ensure!(
            claim
                .support
                .iter()
                .filter(|e| e["kind"] == "upstream")
                .all(|e| targets
                    .iter()
                    .any(|d| e["path"] == d.path && e["sha256"] == d.hash)),
            "Recorded AC cites a different requirement"
        );
    }
    Ok(())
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
        let positions = crate::grounding::unit_lines(&d.body)
            .zip(&p.units)
            .map(|((n, _), u)| (n, u))
            .collect::<BTreeMap<_, _>>();
        for (line, targets) in mapped_declarations(r, &d)? {
            let unit = positions.get(&line).context("Missing AC review unit")?;
            ensure!(
                map.insert(unit.id, targets.into_iter().map(|d| d.path).collect())
                    .is_none(),
                "Ambiguous AC declaration location"
            );
        }
    }
    Ok(map)
}
