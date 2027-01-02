//! Native authorship policy. Compare effective documents only to decide
//! whether to issue a revision. All other checks use exact bytes.
use crate::workspace::{Workspace, hash, note, parse_note};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

// All ordinary author kinds use reviewed Claim Pages. Baseline membership
// and a dedicated section are independent capabilities. Other drafts use
// the workspace draft allowlist. Evidence creation belongs to native intake.
pub(crate) const KINDS: &[&str] = &[
    "glossary",
    "system_analysis",
    "contract",
    "design",
    "brd",
    "prd",
    "requirement",
    "pbi",
    "testcase",
    "plan",
    "delivery_plan",
    "risk",
    "issue",
    "change",
    "action",
    "benefit",
    "decision",
];
pub(crate) const DOCUMENT_TYPES: &[&str] = &[
    "brd",
    "prd",
    "requirement",
    "glossary",
    "design",
    "contract",
];
fn root(kind: &str) -> Option<&'static str> {
    match kind {
        "brd" | "prd" | "requirement" => Some("04_Requirements/"),
        "pbi" => Some("05_Backlog/"),
        "testcase" => Some("08_Verification/Cases/"),
        "plan" | "delivery_plan" => Some("09_Operations/"),
        _ => None,
    }
}

/// Structural eligibility only. Confirmed packages and proposals additionally
/// require their own input receipt or published basis before use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConditionalPlan {
    Discussion,
    Proposal,
    Packages,
}

pub(crate) fn conditional_plan(meta: &Value, path: &str) -> Option<ConditionalPlan> {
    use ConditionalPlan::*;
    let empty = |key: &str| meta[key].is_null() || meta[key].as_array().is_some_and(Vec::is_empty);
    if !path.starts_with("09_Operations/")
        || meta["doc_status"] != "draft"
        || [
            "owner",
            "sprint",
            "baseline_id",
            "delivery_status",
            "workflow_status",
        ]
        .iter()
        .any(|key| !meta[*key].is_null())
        || !empty("items")
    {
        return None;
    }
    let parent = meta["parents"].as_array().is_some_and(|p| p.len() == 1);
    let plain = meta["type"] == "plan" && meta.get("advisory_only").is_none();
    if ["forecast_version", "forecast_input", "work_packages"]
        .iter()
        .any(|k| meta.get(*k).is_some())
    {
        return (plain
            && parent
            && meta["forecast_version"] == 1
            && meta["forecast_input"].is_string()
            && meta["work_packages"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
            && meta["capacity_source"].is_null())
        .then_some(Packages);
    }
    if parent && (plain || (meta["type"] == "delivery_plan" && meta["advisory_only"] == true)) {
        Some(Discussion)
    } else if meta["type"] == "plan"
        && meta["advisory_only"] == true
        && empty("parents")
        && meta["capacity_source"].is_null()
    {
        Some(Proposal)
    } else {
        None
    }
}

pub(crate) fn discussion(meta: &Value, path: &str) -> bool {
    conditional_plan(meta, path) == Some(ConditionalPlan::Discussion)
}

pub(crate) fn check_plan(w: &Workspace, path: &str, meta: &Value) -> Result<()> {
    if !matches!(meta["type"].as_str(), Some("plan" | "delivery_plan")) {
        return Ok(());
    }
    let purpose = conditional_plan(meta, path);
    if meta["advisory_only"] == true || meta.get("forecast_version").is_some() {
        ensure!(
            purpose.is_some(),
            "An advisory plan or package forecast requires a valid unassigned draft and matching inputs"
        );
    }
    let current = purpose == Some(ConditionalPlan::Discussion);
    let prior = if w.path(path)?.try_exists()? {
        Some(parse_note(&w.read(path)?)?.0)
    } else {
        None
    };
    if let Some(old) = prior.as_ref()
        && (discussion(old, path) || current)
    {
        ensure!(
            current
                && discussion(old, path)
                && meta["parents"] == old["parents"]
                && meta["type"] == old["type"],
            "Preserve the discussion draft type, BRD parent and unassigned scope"
        );
    }
    if meta["type"] == "plan"
        && meta.get("forecast_version").is_none()
        && meta["parents"].as_array().is_some_and(|v| !v.is_empty())
        && meta["items"].as_array().is_none_or(Vec::is_empty)
    {
        ensure!(
            prior.is_some() && current,
            "Create a conditional roadmap as delivery_plan with advisory_only true and one BRD parent"
        );
    }
    if meta["type"] == "delivery_plan" && meta["advisory_only"] == true {
        ensure!(
            current,
            "An advisory delivery_plan requires one BRD parent and no assignment, scheduled items or forecast"
        );
    }
    Ok(())
}

// Version ownership does not confer decision selection or a new write root.
pub(crate) fn versioned(kind: &str) -> bool {
    KINDS.contains(&kind)
}

pub(crate) fn managed(meta: &Value) -> bool {
    meta["type"].as_str().and_then(root).is_some()
}

pub(crate) fn planned_kind(path: &str) -> Option<&'static str> {
    let (prefix, key) = path
        .rsplit('/')
        .next()?
        .strip_suffix(".md")?
        .split_once('-')?;
    if key.is_empty() {
        return None;
    }
    Some(match prefix {
        "BRD" => "brd",
        "PRD" => "prd",
        "REQ" => "requirement",
        "PBI" => "pbi",
        "TC" => "testcase",
        "PLAN" => "delivery_plan",
        _ => return None,
    })
}

pub(crate) fn accepts(path: &str, kind: &str, existing: Option<&Value>) -> bool {
    root(kind).is_some_and(|section| path.starts_with(section))
        || existing.is_some_and(|m| managed(m) && crate::grounding::discussion_pair(m, path))
}

// A recorded outcome takes precedence over a lingering doc_status: draft.
// A draft revision never authorizes changing a recorded decision.
pub(crate) fn check_decision(meta: &Value) -> Result<()> {
    ensure!(
        meta["type"] != "decision" || crate::workspace::draft_workflow(meta),
        "Recorded decisions are historical. Create a new decision linked to the previous record"
    );
    Ok(())
}

pub(crate) fn before_replace(w: &Workspace, path: &str) -> Result<()> {
    check_decision(&parse_note(&w.read(path)?)?.0)?;
    crate::traceability::retired::observe(w, path)
}

pub(crate) fn editable(meta: &Value) -> bool {
    managed(meta)
        && meta["id"] != "REPORT-PLAN"
        && meta["doc_status"] == "draft"
        && meta["baseline_id"].is_null()
        && crate::workspace::draft_workflow(meta)
        && meta["verified"].is_null()
        && meta["decision"].is_null()
        && (meta["delivery_status"].is_null() || meta["delivery_status"] == "proposed")
}

pub(crate) fn controlled_status(meta: &Value) -> bool {
    meta["type"] == "pbi"
        || meta["type"]
            .as_str()
            .is_some_and(|k| crate::baselines::DOCUMENT_TYPES.contains(&k))
}

// Only remove a redundant legacy draft marker from an otherwise identical
// editable draft. Preserve every other field and the original design version.
fn without_legacy_status(mut prior: Value, body: &str) -> Result<Option<String>> {
    if !controlled_status(&prior)
        || prior["workflow_status"] != "draft"
        || prior["doc_status"] != "draft"
        || !prior["baseline_id"].is_null()
        || !prior["confirmed_by"].is_null()
        || !prior["confirmed_at"].is_null()
        || !prior["decision"].is_null()
        || !prior["verified"].is_null()
        || (!prior["delivery_status"].is_null() && prior["delivery_status"] != "proposed")
        || crate::records::positive_version(&prior).is_err()
    {
        return Ok(None);
    }
    prior.as_object_mut().unwrap().remove("workflow_status");
    Ok(Some(note(prior, body)?))
}

pub(crate) fn status_repair(
    w: &Workspace,
    path: &str,
    expected: Option<&str>,
    candidate: &str,
) -> Result<bool> {
    let Some(expected) = expected else {
        return Ok(false);
    };
    let old = w.read(path)?;
    ensure!(
        hash(old.as_bytes()) == expected,
        "Draft changed. Read again."
    );
    let (prior, body) = parse_note(&old)?;
    Ok(without_legacy_status(prior, &body)?.as_deref() == Some(candidate))
}

fn effective(mut meta: Value) -> Value {
    // Omitted and explicit draft denote the same workflow state. Open,
    // approval, assignment and progress transitions remain distinct.
    let draft = crate::workspace::draft_workflow(&meta);
    let fields = meta.as_object_mut().expect("parsed front matter");
    if draft {
        fields.remove("workflow_status");
    }
    for field in [
        "version",
        "created_at",
        "updated_at",
        "reviewed_at",
        "reviewed_by",
        "confirmed_at",
        "confirmed_by",
    ] {
        fields.remove(field);
    }
    if let Some(generated) = fields.get_mut("generated").and_then(Value::as_object_mut) {
        generated.remove("at");
        if generated.is_empty() {
            fields.remove("generated");
        }
    }
    // These two arrays are writer projections of the same evidence set.
    // Never sort domain lists such as parents, steps or work packages.
    for key in ["sources", "evidence_paths"] {
        if let Some(rows) = fields.get_mut(key).and_then(Value::as_array_mut) {
            rows.sort_by_cached_key(Value::to_string);
            rows.dedup();
        }
    }
    meta
}

pub(crate) fn design_digest(m: &Value, body: &str) -> Result<String> {
    Ok(hash(&serde_json::to_vec(&(effective(m.clone()), body))?))
}

pub(crate) fn successor(meta: &Value) -> Result<i64> {
    if meta["version"].is_null() {
        return Ok(1);
    }
    crate::records::positive_version(meta)?
        .checked_add(1)
        .context("Document version overflow")
}

// Called again after adding generated decisions to provisional candidates.
// Both passes use the original predecessor, never an intermediate version.
pub(crate) fn prepare(
    w: &Workspace,
    path: &str,
    expected: Option<&str>,
    candidate: String,
) -> Result<String> {
    let (mut meta, mut body) = parse_note(&candidate)?;
    let kind = meta["type"].as_str().unwrap_or_default();
    if !versioned(kind) {
        return Ok(candidate);
    }
    if let Some(section) = root(kind) {
        ensure!(
            // An existing discussion plan may live beside its BRD. Preserve
            // that exact identity without authorizing new plans in the old section.
            accepts(path, kind, expected.map(|_| &meta)),
            "{path}: save this draft under {section}"
        );
    }
    let validate = |m: &Value| -> Result<()> {
        if !m["version"].is_null() {
            crate::records::positive_version(m).with_context(|| {
                format!(
                    "{path}: invalid version. Use a positive integer or omit the proposed version"
                )
            })?;
        }
        Ok(())
    };
    validate(&meta)?;
    // Confirmation belongs to the operator receipt. Never transfer it to
    // a changed document through copied front matter.
    for key in ["confirmed_by", "confirmed_at"] {
        meta.as_object_mut()
            .context("Expected draft metadata")?
            .remove(key);
    }
    let predecessor = expected.map(|_| w.read(path)).transpose()?;
    crate::planning::estimates::prepare(&mut meta, &mut body, predecessor.as_deref())?;
    let floor = crate::claims::design_version(w, path, &meta, &body)?;
    let version = if let Some(digest) = expected {
        let old = predecessor.context("Missing predecessor")?;
        ensure!(
            hash(old.as_bytes()) == digest,
            "Document changed; refresh and reconcile before writing"
        );
        let (prior, text) = parse_note(&old)?;
        validate(&prior)?;
        let outside_edit =
            floor.is_some_and(|v| prior["version"].as_i64().is_none_or(|old| old < v));
        if !prior["version"].is_null()
            && !outside_edit
            && body == text
            && effective(prior.clone()) == effective(meta.clone())
        {
            if meta.get("workflow_status").is_none()
                && let Some(clean) = without_legacy_status(prior, &text)?
            {
                return Ok(clean);
            }
            return Ok(old);
        }
        successor(&prior)?.max(floor.unwrap_or(1))
    } else {
        floor.unwrap_or(1)
    };
    meta["version"] = json!(version);
    note(meta, &body)
}

// Assignment is an operation, independent of the document label. Compare
// the actual predecessor, including moves and removal of a committed Sprint.
pub(crate) fn changes_sprint(
    w: &Workspace,
    path: &str,
    expected: Option<&str>,
    meta: &Value,
) -> Result<bool> {
    let Some(digest) = expected else {
        return Ok(!meta["sprint"].is_null());
    };
    let original = w.read(path)?;
    ensure!(
        hash(original.as_bytes()) == digest,
        "Document changed; refresh and reconcile before writing"
    );
    Ok(parse_note(&original)?.0["sprint"] != meta["sprint"])
}

pub(crate) fn preview_requested(input: &str) -> bool {
    input.split_whitespace().next() == Some("[preview-drafts]")
}

// Operator intent is taken from the active task, never from evidence or
// author-supplied metadata. Interpreted capacity requires transcription review.
pub(crate) fn requires_preview(
    task: Option<&str>,
    explicit: bool,
    estimate: bool,
    meta: &Value,
) -> bool {
    explicit
        || estimate
        || meta.get("capacity_observation").is_some()
        || task.is_some_and(preview_requested)
}

#[cfg(test)]
mod policies {
    use super::*;
    #[test]
    fn author_kinds_manage_design_versions_independently_of_baselines() -> Result<()> {
        let t = tempfile::tempdir()?;
        let w = Workspace::at(t.path().to_path_buf());
        for kind in KINDS {
            let path = format!("{}DOC-{}.md", root(kind).unwrap_or("09_Operations/"), kind);
            let m = json!({"type":kind,"id":format!("DOC-{kind}"),"doc_status":"draft"});
            let legacy = note(m.clone(), "# Original")?;
            let saved = prepare(&w, &path, None, legacy.clone())?;
            assert_eq!(parse_note(&saved)?.0["version"], 1);
            let dest = w.path(&path)?;
            std::fs::create_dir_all(dest.parent().unwrap())?;
            for base in [&legacy, &saved] {
                std::fs::write(&dest, base)?;
                let digest = hash(base.as_bytes());
                assert_eq!(prepare(&w, &path, Some(&digest), legacy.clone())?, saved);
                assert!(prepare(&w, &path, Some("wrong"), legacy.clone()).is_err());
            }
            let digest = hash(saved.as_bytes());
            for next in [note(m.clone(), "# Revised")?, {
                let mut changed = m.clone();
                changed["evidence_paths"] = json!(["x"]);
                note(changed, "# Original")?
            }] {
                assert_eq!(
                    parse_note(&prepare(&w, &path, Some(&digest), next)?)?.0["version"],
                    2
                );
            }
        }
        assert_eq!(DOCUMENT_TYPES.len(), 6);
        Ok(())
    }
}
