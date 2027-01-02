//! Evidence roles are separate from references to scope and operational plans.
//! Operator-supplied records are attestations. No document proves an identity.
use super::*;
use traceability::execution::{actual_record, identified};

pub(crate) fn observation(r: &Records, d: &Document) -> bool {
    if !actual_record(d) || d.id.as_deref().is_none_or(|id| r.by_id(id).is_err()) {
        return false;
    }
    match d.kind.to_ascii_lowercase().as_str() {
        // Existing operator workflows use the project log or a standalone reference.
        "project" => d.path == "00_Governance/Project.md",
        "reference" => !d.body.trim().is_empty(),
        "evidence" => {
            crate::reviews::summary(r, d).verified
                && crate::source_navigation::evidence_originals(r, d, &[]).is_ok()
        }
        "source" => crate::source_navigation::material_asset(d).is_ok_and(|(asset, sha)| {
            crate::source_navigation::visible(asset)
                && r.workspace
                    .path(asset)
                    .and_then(|p| crate::sources::bytes(&p, 50_000_000))
                    .is_ok_and(|b| crate::workspace::hash(&b) == sha)
        }),
        _ => false,
    }
}

pub(super) fn eligible(
    r: &Records,
    consumer: &Document,
    field: &str,
    target: &Document,
) -> Result<()> {
    let valid = match field {
        "acceptance_evidence" if target.kind == "test_run" => {
            target.metadata["result"] == "passed"
                && traceability::execution::valid_proof(r, target, ProofUse::Current)
        }
        "decision_evidence" if target.kind == "decision" && consumer.kind != "decision" => {
            authorized(r, consumer, target).is_ok()
        }
        "decision_evidence"
        | "dod_evidence"
        | "acceptance_evidence"
        | "release_evidence"
        | "measurement_evidence"
        | "data_sources"
        | "impact_evidence" => observation(r, target),
        _ => true,
    };
    ensure!(
        valid,
        "{} requires actual {field} proof. Ineligible {} at {}",
        consumer.path,
        target.kind,
        target.path
    );
    Ok(())
}

pub(crate) fn authorized(r: &Records, consumer: &Document, target: &Document) -> Result<()> {
    check_basis(r, consumer, target, false)
}
pub(crate) fn check_basis(
    r: &Records,
    consumer: &Document,
    target: &Document,
    recorded: bool,
) -> Result<()> {
    let m = &target.metadata;
    ensure!(
        actual_record(target)
            && m["workflow_status"] == "accepted"
            && matches!(target.kind.as_str(), "decision" | "change"),
        "Unresolved decision at {}",
        target.path
    );
    decision(r, target, "decided_by", "decided_at")?;
    if target.kind == "change" {
        check(r, target)?;
    }
    let time = match consumer.kind.as_str() {
        "uat" => Some("reviewed_at"),
        "release" | "change" => Some("decided_at"),
        _ => None,
    };
    if let Some(key) = time
        && !consumer.metadata[key].is_null()
    {
        let at = chrono::DateTime::parse_from_rfc3339(&records::string(&consumer.metadata, key)?)?;
        let approved = chrono::DateTime::parse_from_rfc3339(&records::string(m, "decided_at")?)?;
        ensure!(approved <= at, "Supporting decision postdates {key}");
    }
    let mut scope = BTreeSet::from([(consumer.path.clone(), None)]);
    let keys =
        |d: &Document, rel: traceability::Relation| -> Result<BTreeSet<(String, Option<String>)>> {
            if !recorded || d.metadata[rel.field()].is_null() {
                return scope_keys(r, d, rel);
            }
            Ok(traceability::scope_links(r, d, rel, true)?
                .into_iter()
                .map(|(p, a)| (p, a.map(str::to_owned)))
                .collect())
        };
    for rel in traceability::relations(&consumer.kind, traceability::View::Lineage) {
        if matches!(
            rel,
            traceability::Relation::Parents
                | traceability::Relation::Items
                | traceability::Relation::Satisfies
                | traceability::Relation::Origins
                | traceability::Relation::Requirements
        ) {
            scope.extend(keys(consumer, rel)?);
        }
    }
    if !recorded {
        traceability::scoped_refs(r, target, traceability::Relation::DecisionEvidence)?;
        refs(r, target, "affected_records", &[], true)?;
    }
    let affected = keys(target, traceability::Relation::Affected)?;
    if !recorded
        && target.kind == "decision"
        && consumer.kind == "uat"
        && consumer.metadata["workflow_status"] == "accepted"
        && consumer.metadata.get("delivery_scope").is_none()
        && affected.contains(&(consumer.path.clone(), None))
    {
        traceability::adoption::check_uat_draft(r, target, consumer)?;
    }
    ensure!(
        !affected.is_disjoint(&scope),
        "Decision {} does not cover {}",
        target.path,
        consumer.path
    );
    Ok(())
}
pub(super) fn actor(value: &str) -> Result<()> {
    ensure!(identified(value), "Expected an identified actor");
    Ok(())
}
