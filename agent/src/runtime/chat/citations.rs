//! Citation edits are relative to one session read of one exact predecessor.
//! Only canonical ranges leave this adapter.
use super::*;
use contract::{list, object, text};
use std::collections::BTreeSet;

pub(super) fn schema(item: Value) -> Value {
    let rows = list(item);
    let mut delta = object(json!({"add":rows,"remove":list(text())}), &[]);
    delta["minProperties"] = json!(1);
    json!({"description":"Create with an array. On revision omit to retain, use {add,remove} to patch (remove citation_ref strings from the base read), or {replace} for a complete replacement. An array always replaces.","anyOf":[rows,delta,object(json!({"replace":rows}),&["replace"])]})
}
fn key(base: &str, row: &Value) -> String {
    format!(
        "C{}",
        &hash(json!([base, row]).to_string().as_bytes())[..24]
    )
}
pub(super) fn project(w: &Workspace, meta: &Value, base: &str) -> Vec<Value> {
    let mut current = BTreeMap::new();
    let mut result = Vec::new();
    for row in meta["evidence_ranges"].as_array().into_iter().flatten() {
        let path = row["path"].as_str().unwrap_or_default();
        let observed = current.entry(path).or_insert_with(|| {
            w.read(path)
                .ok()
                .map(|s| (hash(s.as_bytes()), s.lines().count() as u64))
        });
        let valid = observed.as_ref().is_some_and(|(digest, lines)| {
            row["sha256"] == *digest
                && row["start_line"]
                    .as_u64()
                    .zip(row["end_line"].as_u64())
                    .is_some_and(|(first, last)| first > 0 && first <= last && last <= *lines)
        });
        result.push(json!({"citation_ref":key(base,row),"path":path,"start_line":row["start_line"],"end_line":row["end_line"],"current":valid}));
    }
    result
}
pub(super) fn patch<'a>(
    wire: &'a Value,
    prior: Option<&Value>,
    managed: bool,
) -> Result<(Vec<Value>, &'a [Value])> {
    let change = &wire["citations"];
    if change.is_array() || change.get("replace").is_some() {
        ensure!(
            change.is_array() || (prior.is_some() && change.as_object().unwrap().len() == 1),
            "Use an initial array or replace alone on revision"
        );
        return Ok((
            vec![],
            change
                .as_array()
                .or_else(|| change["replace"].as_array())
                .context("Expected citation array")?,
        ));
    }
    let base = tools::string(wire, "base_ref").context("Supply citations on creation")?;
    let mut remove = BTreeSet::new();
    for r in change["remove"].as_array().into_iter().flatten() {
        ensure!(
            remove.insert(r.as_str().context("Expected citation_ref")?),
            "Duplicate citation_ref"
        );
    }
    let prior = prior.context("Supply citations on creation")?;
    // Only the first edit of an untracked document starts without a basis.
    let rows = match prior.get("evidence_ranges") {
        Some(Value::Array(rows)) => rows.as_slice(),
        None if !managed
            && prior.get("version").is_none()
            && prior.get("evidence_paths").is_none() =>
        {
            &[]
        }
        _ => anyhow::bail!("Missing or invalid prior evidence ranges. Replace citations."),
    };
    let retained = rows
        .iter()
        .filter(|r| !remove.remove(key(base, r).as_str()))
        .cloned()
        .collect();
    ensure!(
        remove.is_empty(),
        "Unknown citation_ref for this base. Use existing_citations from the same read."
    );
    Ok((
        retained,
        change["add"].as_array().map_or(&[], Vec::as_slice),
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_absent_legacy_basis_starts_empty() -> Result<()> {
        let edit = json!({"base_ref":"R","citations":{"add":[{"path":"source"}]}});
        let (old, new) = patch(&edit, Some(&json!({})), false)?;
        assert!(old.is_empty() && new.len() == 1);
        for p in [
            json!({"evidence_ranges":null}),
            json!({"evidence_ranges":{}}),
            json!({"version":1}),
            json!({"evidence_paths":["source"]}),
        ] {
            assert!(patch(&edit, Some(&p), false).is_err());
        }
        assert!(patch(&edit, Some(&json!({})), true).is_err());
        Ok(())
    }
    #[test]
    fn edits_are_atomic_and_bound_to_the_base() -> Result<()> {
        let p = json!({"evidence_ranges":[{"path":"a"},{"path":"b"}]});
        let r = key("base", &p["evidence_ranges"][0]);
        let mut w = json!({"base_ref":"base","citations":{"remove":[r],"add":[{"path":"c"}]}});
        let (old, new) = patch(&w, Some(&p), true)?;
        assert_eq!(old[0]["path"], "b");
        assert_eq!(new[0]["path"], "c");
        w["base_ref"] = json!("other");
        assert!(patch(&w, Some(&p), true).is_err());
        w["citations"]["replace"] = json!([]);
        assert!(patch(&w, Some(&p), true).is_err());
        Ok(())
    }
}
