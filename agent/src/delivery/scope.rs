//! Record the inputs of the human decision. A digest detects drift. It cannot
//! authenticate an actor or turn a historical observation into new authority.
use super::*;
use crate::workspace::hash;

pub(super) fn applies(m: &Value) -> bool {
    matches!(
        (m["type"].as_str(), m["workflow_status"].as_str()),
        (Some("uat"), Some("accepted"))
            | (Some("release"), Some("ready" | "released"))
            | (Some("benefit"), Some("measured"))
    )
}
fn seal(d: &Document, scope: &Value) -> Result<String> {
    let mut m = d.metadata.clone();
    m.as_object_mut()
        .context("Expected record")?
        .remove("delivery_scope");
    Ok(hash(&serde_json::to_vec(&json!([
        d.path,
        m,
        d.body.trim(),
        scope
    ]))?))
}
pub(crate) fn recorded(d: &Document) -> Result<Value> {
    let mut scope = d.metadata["delivery_scope"].clone();
    let digest = scope
        .as_object_mut()
        .context("Missing historical scope. Record a new decision.")?
        .remove("sha256")
        .context("Missing scope digest")?;
    ensure!(
        scope["schema"] == 1 && digest == seal(d, &scope)?,
        "Changed historical scope or decision"
    );
    Ok(scope)
}
fn pin(d: &Document) -> Value {
    json!({"id":d.id,"type":d.kind,"path":d.path,"version":d.metadata["version"],"sha256":d.hash})
}
fn proof(r: &Records, d: &Document, field: &str) -> Result<Value> {
    refs(r, d, field, &[], true)?
        .iter()
        .enumerate()
        .map(|(idx, target)| linked_pin(d, field, idx, target))
        .collect::<Result<Vec<_>>>()
        .map(Value::Array)
}
fn linked_pin(d: &Document, field: &str, index: usize, target: &Document) -> Result<Value> {
    let mut row = pin(target);
    let raw = d.metadata[field][index]
        .as_str()
        .context("Invalid evidence reference")?;
    if let Some(locator) = traceability::validate_locator(target, raw)? {
        row["locator"] = json!(locator);
    }
    Ok(row)
}

/// Only scheduling fields may differ from the reviewed acceptance target.
pub(crate) fn acceptance_digest(item: &Document) -> Result<String> {
    let mut basis = item.metadata.clone();
    let fields = basis.as_object_mut().context("Expected PBI metadata")?;
    for key in ["sprint", "ready_after", "due_date"] {
        fields.remove(key);
    }
    Ok(hash(&serde_json::to_vec(&(basis, &item.body))?))
}

fn capture(r: &Records, d: &Document) -> Result<Value> {
    let m = &d.metadata;
    let mut scope = json!({"schema":1,"requirements":{},"records":{}});
    if d.kind != "benefit" {
        let id = records::string(m, "baseline_id")?;
        let (_, sha) = baselines::load(&r.workspace, &id)?;
        let decision = r.resolve(&baselines::approved_decision(r, &id, &sha)?)?;
        super::decision(r, &decision, "decided_by", "decided_at")?;
        ensure!(
            traceability::execution::actual_record(&decision),
            "Invalid baseline approval"
        );
        let at = if d.kind == "uat" {
            "reviewed_at"
        } else {
            "decided_at"
        };
        ensure!(
            chrono::DateTime::parse_from_rfc3339(&records::string(
                &decision.metadata,
                "decided_at"
            )?)? <= chrono::DateTime::parse_from_rfc3339(&records::string(m, at)?)?,
            "Decision precedes baseline approval"
        );
        scope["baseline"] = json!({"id":id,"sha256":sha,"approval":pin(&decision),"evidence":proof(r,&decision,"decision_evidence")?});
    }
    for (key, ty) in fields(&d.kind) {
        if !matches!(ty, FieldType::List) || key == "candidate_manifest" {
            continue;
        }
        for (idx, target) in refs(r, d, key, &[], false)?.into_iter().enumerate() {
            let id = target
                .id
                .as_deref()
                .context("Expected identified delivery record")?;
            let mut row = linked_pin(d, key, idx, &target)?;
            if key == "decision_evidence" && target.kind == "decision" {
                row["decision_evidence"] = proof(r, &target, "decision_evidence")?;
                // refs() has verified this Decision against the actual UAT
                // before acceptance. Preserve that status on later reads.
                if d.kind == "uat"
                    && traceability::scoped_refs(r, &target, traceability::Relation::Affected)?
                        .contains(&(d.path.clone(), None))
                {
                    if let Some(saved) = m.get("delivery_scope") {
                        if let Some(state) = saved["records"][key][id].get("approved_uat_status") {
                            row["approved_uat_status"] = state.clone();
                        }
                    } else {
                        let prior = r.by_id(d.id.as_deref().context("Missing UAT ID")?)?;
                        row["approved_uat_status"] = prior.metadata["workflow_status"].clone();
                    }
                }
            }
            match key {
                "requirements" => {
                    if let Some(locator) = row.get("locator") {
                        scope["requirement_locators"][id] = locator.clone();
                    }
                    scope["requirements"][id] = json!(records::fingerprint(
                        &baselines::pinned_document(r, &records::string(m, "baseline_id")?, id)?
                    )?);
                    continue;
                }
                "items" => {
                    row["acceptance_sha256"] = json!(acceptance_digest(&target)?);
                    for field in ["acceptance_evidence", "dod_evidence"] {
                        row[field] = proof(r, &target, field)?;
                    }
                    row["criteria"] = json!(traceability::declarations(&target.body));
                    row["ac_requirements"] = target.metadata["ac_requirements"].clone();
                    row["satisfies"] = target.metadata["satisfies"].clone();
                    row["ac_coverage"] = target.metadata["ac_coverage"].clone();
                }
                "cases" => row["covers_ac"] = target.metadata["covers_ac"].clone(),
                "test_runs" => {
                    row["evidence"] = proof(r, &target, "evidence")?;
                    for field in [
                        "result",
                        "executed_by",
                        "executed_at",
                        "environment",
                        "build",
                        "execution_scope",
                        "requirement_versions",
                    ] {
                        row[field] = target.metadata[field].clone();
                    }
                }
                "uat_records" | "releases" => {
                    ensure!(
                        target.kind
                            == if key == "uat_records" {
                                "uat"
                            } else {
                                "release"
                            },
                        "Wrong delivery parent"
                    );
                    let parent = recorded(&target)?;
                    if key == "uat_records" {
                        compare(r, &target, &parent)?;
                    }
                    scope["requirements"].as_object_mut().unwrap().extend(
                        parent["requirements"]
                            .as_object()
                            .context("Missing frozen requirements")?
                            .clone(),
                    );
                }
                _ => {}
            }
            scope["records"][key][id] = row;
        }
    }
    Ok(scope)
}
pub(super) fn current(r: &Records, d: &Document) -> Result<()> {
    compare(r, d, &recorded(d)?)
}

fn compare(r: &Records, d: &Document, saved: &Value) -> Result<()> {
    let mut observed = capture(r, d)?;
    preserve_item_pins(&mut observed, saved);
    ensure!(
        saved == &observed,
        "The reviewed delivery scope has changed. Record a new decision."
    );
    Ok(())
}
fn preserve_item_pins(observed: &mut Value, saved: &Value) {
    if let Some(items) = observed["records"]
        .get_mut("items")
        .and_then(Value::as_object_mut)
    {
        for (id, item) in items {
            let prior = &saved["records"]["items"][id];
            if prior["acceptance_sha256"] == item["acceptance_sha256"] {
                item["sha256"] = prior["sha256"].clone();
            }
        }
    }
}
pub(crate) fn freeze(r: &Records, d: &mut Document) -> Result<()> {
    if !applies(&d.metadata) {
        return Ok(());
    }
    let mut scope = capture(r, d)?;
    if let Some(old) = d.metadata.get("delivery_scope") {
        let mut previous = old.clone();
        previous
            .as_object_mut()
            .context("Malformed reviewed scope")?
            .remove("sha256");
        if d.metadata["workflow_status"] == "released" {
            previous["records"]["release_evidence"] = scope["records"]["release_evidence"].clone();
        }
        preserve_item_pins(&mut scope, &previous);
        ensure!(scope == previous, "Cannot replace reviewed scope");
    }
    scope["sha256"] = json!(seal(d, &scope)?);
    d.metadata["delivery_scope"] = scope;
    Ok(())
}

pub(crate) fn recorded_locator(d: &Document, field: &str, t: &Document, block: &str) -> bool {
    if !applies(&d.metadata) {
        return false;
    }
    let (Some(id), Ok(scope)) = (&t.id, recorded(d)) else {
        return false;
    };
    if field == "requirements" {
        return scope["requirement_locators"][id] == block
            && scope["requirements"][id].as_str().is_some_and(|token| {
                token.starts_with(&format!("{id}@"))
                    && records::fingerprint(t).is_ok_and(|now| now != token)
            });
    }
    let row = &scope["records"][field][id];
    row["id"] == *id
        && row["path"] == t.path
        && row["type"] == t.kind
        && row["locator"] == block
        && traceability::digest(row).is_some_and(|h| h != t.hash)
}
