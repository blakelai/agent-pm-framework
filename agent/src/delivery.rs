//! Evidence gates for human-recorded delivery outcomes, never deployment execution.
pub(crate) mod proof;
mod scope;
pub(crate) use scope::{acceptance_digest, recorded, recorded_locator};
pub(crate) fn completion(r: &Records, item: &Document, key: &str) -> Result<Vec<Document>> {
    refs(r, item, key, &[], true)
}
use crate::traceability::ProofUse;
use crate::{
    baselines,
    editing::FieldType,
    planning,
    records::{self, Records},
    traceability,
    workspace::{Document, Workspace},
};
use anyhow::{Context, Result, ensure};
/// Prepare the exact decision for operator review. Never overwrite a saved scope.
pub fn freeze(r: &Records, d: &mut Document) -> Result<()> {
    check(r, d)?;
    scope::freeze(r, d)
}
pub(crate) fn ready_basis(r: &Records, old: &Document) -> Result<()> {
    scope::current(r, old)
}
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const PROFILE: &str = "delivery-v1";
pub const KINDS: &[&str] = &["change", "uat", "release", "benefit"];
pub fn folder(kind: &str) -> Option<&'static str> {
    match kind {
        "change" => Some("07_Decisions/Changes/"),
        "uat" => Some("08_Verification/UAT/"),
        "release" => Some("06_Delivery/Releases/"),
        "benefit" => Some("09_Operations/Benefits/"),
        _ => None,
    }
}
pub fn states(kind: &str) -> &'static [&'static str] {
    match kind {
        "change" => &["draft", "in_review", "accepted", "rejected"],
        "uat" => &["draft", "in_review", "blocked", "accepted", "rejected"],
        "release" => &["draft", "in_review", "ready", "released", "cancelled"],
        "benefit" => &["draft", "observing", "measured"],
        _ => &[],
    }
}
pub fn historical(m: &Value) -> bool {
    KINDS.contains(&m["type"].as_str().unwrap_or(""))
        && matches!(
            m["workflow_status"].as_str(),
            Some("accepted" | "rejected" | "released" | "cancelled" | "measured")
        )
}
pub fn fields(kind: &str) -> Vec<(&'static str, FieldType)> {
    use FieldType::*;
    if !KINDS.contains(&kind) {
        return vec![];
    }
    let mut f = vec![
        ("workflow_status", Choice(states(kind))),
        ("previous_records", List),
        ("evidence", List),
    ];
    if matches!(kind, "uat" | "release") {
        f.extend([("candidate_build", Text), ("candidate_manifest", List)]);
    }
    match kind {
        "change" => f.extend([
            ("affected_records", List),
            ("baseline_id", Text),
            ("impact_evidence", List),
            ("decided_by", Text),
            ("decided_at", EventTimestamp),
            ("decision_evidence", List),
        ]),
        "uat" => f.extend([
            ("baseline_id", Text),
            ("items", List),
            ("requirements", List),
            ("cases", List),
            ("test_runs", List),
            ("reviewed_by", Text),
            ("reviewed_at", EventTimestamp),
            ("decision_evidence", List),
        ]),
        "release" => f.extend([
            ("baseline_id", Text),
            ("items", List),
            ("test_runs", List),
            ("uat_records", List),
            ("cutover_plan", List),
            ("rollback_plan", List),
            ("handover", List),
            ("go_no_go", Choice(&["go", "no_go"])),
            ("decided_by", Text),
            ("decided_at", EventTimestamp),
            ("decision_evidence", List),
            ("released_by", Text),
            ("released_at", EventTimestamp),
            ("release_evidence", List),
        ]),
        "benefit" => f.extend([
            ("releases", List),
            ("metric", Text),
            ("unit", Text),
            ("measurement_definition", Text),
            ("baseline_value", Number),
            ("target_value", Number),
            ("actual_value", Number),
            ("data_sources", List),
            ("observation_start", Date),
            ("observation_end", Date),
            ("measured_by", Text),
            ("measured_at", EventTimestamp),
            ("measurement_evidence", List),
        ]),
        _ => {}
    }
    f
}
fn refs(
    r: &Records,
    d: &Document,
    field: &str,
    kinds: &[&str],
    required: bool,
) -> Result<Vec<Document>> {
    let docs = r
        .targets(d.metadata.get(field), kinds)
        .with_context(|| field.to_owned())?;
    ensure!(!required || !docs.is_empty(), "Supply {field}");
    let mut ids = BTreeSet::new();
    for (index, target) in docs.iter().enumerate() {
        let raw = d.metadata[field][index]
            .as_str()
            .context("Expected typed reference")?;
        let (resolved, locator) = traceability::reference(r, raw)?;
        ensure!(
            resolved.path == target.path,
            "Inconsistent {field} identity"
        );
        // A decision can explicitly cover separate blocks in one document.
        // Other proof rosters still require distinct record identities.
        let block = if field == "affected_records" && d.kind == "decision" {
            locator
        } else {
            None
        };
        ensure!(
            target.id != d.id && ids.insert((target.id.clone(), block)),
            "{field} cannot contain self or duplicate references"
        );
        proof::eligible(r, d, field, target)?;
        ensure!(
            traceability::execution::actual_record(target),
            "{field} includes simulated evidence"
        );
    }
    Ok(docs)
}
fn actual(m: &Value, actor: &str, time: &str) -> Result<()> {
    proof::actor(&records::string(m, actor)?)?;
    let t = records::string(m, time)?;
    ensure!(
        chrono::DateTime::parse_from_rfc3339(&t).is_ok(),
        "{time} needs an actual RFC3339 timestamp with timezone"
    );
    Ok(())
}
fn decision(r: &Records, d: &Document, actor: &str, time: &str) -> Result<()> {
    actual(&d.metadata, actor, time)?;
    refs(r, d, "decision_evidence", &[], true)?;
    Ok(())
}
fn scope_keys(
    r: &Records,
    d: &Document,
    rel: traceability::Relation,
) -> Result<BTreeSet<(String, Option<String>)>> {
    if d.metadata[rel.field()].is_null() {
        return Ok(BTreeSet::new());
    }
    Ok(traceability::scoped_refs(r, d, rel)?
        .into_iter()
        .map(|(path, locator)| (path, locator.map(str::to_owned)))
        .collect())
}
fn ids(docs: &[Document]) -> BTreeSet<String> {
    docs.iter().filter_map(|d| d.id.clone()).collect()
}

/// Check all selected UAT cases against the approved requirement versions.
/// A selected older pass cannot hide a newer failure for the same version.
fn uat_scope(r: &Records, d: &Document, usage: ProofUse) -> Result<()> {
    let baseline = records::string(&d.metadata, "baseline_id")?;
    baselines::approval(r, &baseline)?;
    let usage = if usage == ProofUse::Current {
        ProofUse::Candidate(&d.metadata, None)
    } else {
        usage
    };
    if let ProofUse::Candidate(_, Some(at)) = usage {
        for run in refs(r, d, "test_runs", &["test_run"], true)? {
            ensure!(
                chrono::DateTime::parse_from_rfc3339(&records::string(
                    &run.metadata,
                    "executed_at"
                )?)? <= at,
                "UAT review precedes selected test execution"
            );
        }
    }
    let requirements = refs(r, d, "requirements", &["requirement"], false)?;
    let mut pinned = vec![];
    for req in &requirements {
        pinned.push(baselines::pinned_document(
            r,
            &baseline,
            req.id.as_deref().unwrap(),
        )?);
    }
    let items = refs(r, d, "items", &["pbi"], true)?;
    let requirement_ids = ids(&requirements);
    let mut item_requirements = BTreeSet::new();
    for item in &items {
        ensure!(
            item.metadata["delivery_status"] == "done",
            "UAT acceptance needs completed item {}",
            item.title
        );
        crate::validation::completed_item(r, item, usage)?;
        if matches!(
            item.metadata["work_type"].as_str(),
            Some("feature" | "migration")
        ) {
            ensure!(
                item.metadata["baseline_id"] == baseline,
                "Item execution baseline differs from UAT"
            );
        }
        item_requirements.extend(scope_keys(r, item, traceability::Relation::Satisfies)?);
    }
    // A document-level roster lists the selected requirement versions.
    // Explicit block selections must match the item, never a sibling block.
    let roster = scope_keys(r, d, traceability::Relation::Requirements)?;
    ensure!(
        item_requirements
            .iter()
            .all(|(path, block)| roster.contains(&(path.clone(), None))
                || roster.contains(&(path.clone(), block.clone())))
            && roster.iter().all(|(path, block)| item_requirements
                .iter()
                .any(|(p, b)| p == path && (block.is_none() || block == b))),
        "UAT requirements must match the selected items' satisfies scope"
    );
    let cases = refs(r, d, "cases", &["testcase"], true)?;
    if usage != ProofUse::Recorded {
        let selected = ids(&cases);
        let mut eligible = BTreeSet::new();
        for item in &items {
            let links = traceability::item_facts(r, item)?;
            for ac in traceability::declared_criteria(&item.body) {
                let designs = links
                    .designs
                    .get(&ac)
                    .context("Missing test design for selected AC")?;
                ensure!(
                    !designs.is_disjoint(&selected)
                        && links
                            .explicit
                            .get(&ac)
                            .is_none_or(|ids| ids.is_subset(&selected)),
                    "Select the accepted designs for {}#{ac}",
                    item.path
                );
                eligible.extend(designs.iter().cloned());
            }
        }
        ensure!(selected.is_subset(&eligible), "Unrelated UAT case");
    }
    let mut covered = BTreeSet::new();
    for case in &cases {
        let resolved = traceability::scope_for(r, &case.metadata, usage)?;
        let scope = ids(&resolved.requirements);
        let owners = ids(&items);
        ensure!(
            resolved.criteria.iter().all(|(id, _)| owners.contains(id)),
            "UAT case outside selected owners"
        );
        ensure!(
            (!scope.is_empty() || !resolved.criteria.is_empty())
                && scope.is_subset(&requirement_ids),
            "UAT case scope is outside selected requirements"
        );
        covered.extend(scope);
    }
    ensure!(
        covered == requirement_ids,
        "Each UAT requirement needs a selected case"
    );
    let runs = refs(r, d, "test_runs", &["test_run"], true)?;
    let latest = traceability::results_for(
        r,
        &cases,
        &pinned,
        r.execution_inventory(),
        usage,
        Some(&baseline),
    )?;
    let run_ids = ids(&runs);
    if usage != ProofUse::Recorded {
        candidate(&d.metadata, &runs)?;
        ensure!(
            ids(&latest.values().cloned().collect::<Vec<_>>()) == run_ids,
            "Latest applicable results must exactly match test_runs"
        );
    }
    for case in &cases {
        let run = latest
            .get(case.id.as_deref().unwrap())
            .context("Missing actual version-matched test result")?;
        ensure!(
            run.metadata["result"] == "passed" && run_ids.contains(run.id.as_deref().unwrap()),
            "Latest version-matched result must pass and appear in test_runs: {}",
            case.title
        );
    }
    for run in &runs {
        ensure!(
            run.metadata["result"] == "passed",
            "UAT cannot select failed or blocked runs"
        );
        ensure!(
            traceability::execution::valid_proof(r, run, usage),
            "Invalid execution metadata or evidence"
        );
        actual(&run.metadata, "executed_by", "executed_at")?;
        refs(r, run, "evidence", &[], true)?;
        ensure!(
            chrono::DateTime::parse_from_rfc3339(run.metadata["executed_at"].as_str().unwrap())?
                <= chrono::DateTime::parse_from_rfc3339(
                    d.metadata["reviewed_at"]
                        .as_str()
                        .context("Supply reviewed_at")?
                )?,
            "UAT review precedes selected test execution"
        );
    }
    Ok(())
}
/// Legacy Change/Release records retain their old contract. They are visibly
/// unreviewed in the delivery view and cannot be edited into new outcomes there.
pub(crate) fn applicability(r: &Records, d: &Document) -> Result<()> {
    check(r, d)?;
    if d.kind == "uat" && d.metadata["workflow_status"] == "accepted" {
        uat_scope(r, d, ProofUse::Current)?;
    }
    Ok(())
}
pub fn check(r: &Records, d: &Document) -> Result<()> {
    check_for(r, d, ProofUse::Current)
}
pub(crate) fn check_for(r: &Records, d: &Document, usage: ProofUse) -> Result<()> {
    let usage = if historical(&d.metadata)
        || d.kind == "release"
            && d.metadata["workflow_status"] == "ready"
            && d.metadata.get("delivery_scope").is_some()
    {
        usage
    } else {
        ProofUse::Current
    };
    if !KINDS.contains(&d.kind.as_str()) {
        return Ok(());
    }
    let m = &d.metadata;
    if m.get("workflow_schema").is_none() && matches!(d.kind.as_str(), "change" | "release") {
        return Ok(());
    }
    ensure!(
        m["workflow_schema"] == PROFILE,
        "Use workflow_schema: {PROFILE}"
    );
    let state = records::string(m, "workflow_status")?;
    ensure!(
        states(&d.kind).contains(&state.as_str()),
        "Invalid {} workflow_status",
        d.kind
    );
    if scope::applies(m) && m.get("delivery_scope").is_some() {
        if usage == ProofUse::Recorded {
            return scope::recorded(d).map(drop);
        }
        scope::current(r, d)?;
    }
    refs(r, d, "previous_records", &[&d.kind], false)?;
    refs(r, d, "evidence", &[], false)?;
    for (field, ty) in fields(&d.kind) {
        if m.get(field).is_none_or(|v| v.is_null()) {
            continue;
        }
        match ty {
            FieldType::List
                if field != "candidate_manifest"
                    && field != "previous_records"
                    && field != "evidence" =>
            {
                let kinds: &[&str] = match field {
                    "items" => &["pbi"],
                    "requirements" => &["requirement"],
                    "cases" => &["testcase"],
                    "test_runs" => &["test_run"],
                    "uat_records" => &["uat"],
                    "releases" => &["release"],
                    _ => &[],
                };
                refs(r, d, field, kinds, false)?;
            }
            FieldType::Number => {
                ensure!(
                    m[field].as_f64().is_some_and(f64::is_finite),
                    "{field} must be a finite number or null"
                );
            }
            FieldType::Date => {
                planning::date(m[field].as_str().context("Expected date string")?)?;
            }
            FieldType::EventTimestamp => {
                ensure!(
                    chrono::DateTime::parse_from_rfc3339(
                        m[field].as_str().context("Expected timestamp string")?
                    )
                    .is_ok(),
                    "{field} needs RFC3339 timezone"
                );
            }
            FieldType::Choice(options) => {
                ensure!(
                    m[field].as_str().is_some_and(|s| options.contains(&s)),
                    "Invalid {field}"
                );
            }
            FieldType::Text => {
                records::string(m, field)?;
            }
            _ => {}
        }
    }
    if state == "draft" || state == "blocked" {
        return Ok(());
    }
    records::string(m, "owner")?;
    if state == "in_review" {
        return Ok(());
    }
    ensure!(
        !records::truth(&m["simulation"]),
        "Simulations cannot establish delivery outcomes"
    );
    match d.kind.as_str() {
        "change" => {
            decision(r, d, "decided_by", "decided_at")?;
            refs(r, d, "affected_records", &[], true)?;
            refs(r, d, "impact_evidence", &[], true)?;
            if let Some(b) = m["baseline_id"].as_str() {
                baselines::approval(r, b)?;
            }
        }
        "uat" => {
            decision(r, d, "reviewed_by", "reviewed_at")?;
            if state == "accepted" {
                let scope_use = if usage == ProofUse::Current {
                    ProofUse::Candidate(
                        m,
                        Some(chrono::DateTime::parse_from_rfc3339(&records::string(
                            m,
                            "reviewed_at",
                        )?)?),
                    )
                } else {
                    usage
                };
                uat_scope(r, d, scope_use)?;
            }
        }
        "release" => {
            decision(r, d, "decided_by", "decided_at")?;
            if state == "cancelled" {
                ensure!(m["go_no_go"] == "no_go", "Cancellation needs no_go");
                return Ok(());
            }
            ensure!(
                m["go_no_go"] == "go",
                "Release readiness needs an actual go decision"
            );
            let baseline = records::string(m, "baseline_id")?;
            baselines::approval(r, &baseline)?;
            let items = refs(r, d, "items", &["pbi"], true)?;
            ensure!(
                items
                    .iter()
                    .all(|i| i.metadata["delivery_status"] == "done"),
                "Release items must be done"
            );
            let uats = refs(r, d, "uat_records", &["uat"], true)?;
            let runs = refs(r, d, "test_runs", &["test_run"], true)?;
            let mut covered_items = BTreeSet::new();
            let mut required_runs = BTreeSet::new();
            for uat in &uats {
                ensure!(
                    uat.metadata["workflow_schema"] == PROFILE
                        && uat.metadata["workflow_status"] == "accepted"
                        && uat.metadata["baseline_id"] == baseline,
                    "Release requires accepted UAT on the same baseline"
                );
                check_for(r, uat, usage)?;
                if usage == ProofUse::Recorded
                    && m.get("delivery_scope").is_none()
                    && uat.metadata.get("delivery_scope").is_some()
                {
                    uat_scope(r, uat, usage)?;
                }
                if usage != ProofUse::Recorded {
                    scope::recorded(uat)?;
                    uat_scope(r, uat, ProofUse::Current)?;
                }
                ensure!(
                    chrono::DateTime::parse_from_rfc3339(
                        uat.metadata["reviewed_at"].as_str().unwrap()
                    )? <= chrono::DateTime::parse_from_rfc3339(m["decided_at"].as_str().unwrap())?,
                    "Go decision precedes UAT acceptance"
                );
                covered_items.extend(scope_keys(r, uat, traceability::Relation::Items)?);
                required_runs.extend(scope_keys(r, uat, traceability::Relation::Runs)?);
            }
            ensure!(
                covered_items == scope_keys(r, d, traceability::Relation::Items)?,
                "Release and UAT item scopes must match"
            );
            ensure!(
                required_runs == scope_keys(r, d, traceability::Relation::Runs)?,
                "Release test_runs must match accepted UAT runs"
            );
            if usage != ProofUse::Recorded {
                candidate(m, &runs)?;
            }
            for field in ["cutover_plan", "rollback_plan", "handover"] {
                refs(r, d, field, &[], true)?;
            }
            if state == "released" {
                actual(m, "released_by", "released_at")?;
                let release =
                    chrono::DateTime::parse_from_rfc3339(m["released_at"].as_str().unwrap())?;
                ensure!(
                    release
                        >= chrono::DateTime::parse_from_rfc3339(m["decided_at"].as_str().unwrap())?,
                    "Release time precedes go decision"
                );
                refs(r, d, "release_evidence", &[], true)?;
            }
        }
        "benefit" => {
            for key in ["metric", "unit", "measurement_definition"] {
                records::string(m, key)?;
            }
            for key in ["baseline_value", "target_value"] {
                ensure!(
                    m[key].as_f64().is_some_and(f64::is_finite),
                    "Supply {key}; unknown is not zero"
                );
            }
            refs(r, d, "data_sources", &[], true)?;
            let start = planning::date(&records::string(m, "observation_start")?)?;
            let end = planning::date(&records::string(m, "observation_end")?)?;
            ensure!(start <= end, "Observation window is inverted");
            if state == "measured" {
                actual(m, "measured_by", "measured_at")?;
                let at = chrono::DateTime::parse_from_rfc3339(m["measured_at"].as_str().unwrap())?;
                if usage != ProofUse::Recorded {
                    for release in refs(r, d, "releases", &["release"], true)? {
                        ensure!(
                            release.metadata["workflow_status"] == "released",
                            "Expected an actual release"
                        );
                        scope::recorded(&release)?;
                        let released = chrono::DateTime::parse_from_rfc3339(&records::string(
                            &release.metadata,
                            "released_at",
                        )?)?;
                        ensure!(
                            released <= at
                                && released.with_timezone(at.offset()).date_naive() <= start,
                            "Observation precedes release"
                        );
                    }
                }
                ensure!(
                    m["actual_value"].as_f64().is_some_and(f64::is_finite),
                    "Supply actual_value; unknown is not zero"
                );
                ensure!(
                    at.date_naive() >= end,
                    "Measurement precedes the observation window end"
                );
                refs(r, d, "measurement_evidence", &[], true)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub struct Entry {
    pub document: Document,
    pub problem: Option<String>,
    pub next_gate: String,
}
pub struct Snapshot {
    pub entries: Vec<Entry>,
    pub loaded_at: String,
    pub problem: Option<String>,
}
impl Snapshot {
    pub fn load(w: &Workspace) -> Self {
        match Records::load(w) {
            Ok(records) => Self::from_records(&records),
            Err(e) => Self {
                loaded_at: records::timestamp(),
                entries: vec![],
                problem: Some(format!("Delivery records unavailable: {e:#}")),
            },
        }
    }
    pub(crate) fn from_records(r: &Records) -> Self {
        let mut entries = vec![];
        for d in &r.active {
            if !KINDS.contains(&d.kind.as_str()) {
                continue;
            }
            let legacy = d.metadata["workflow_schema"] != PROFILE;
            let problem = if legacy {
                Some("Legacy/unsupported schema: no delivery-v1 outcome check; create a linked new record".into())
            } else {
                check_for(r, d, ProofUse::Recorded)
                    .err()
                    .map(|e| format!("{e:#}"))
            };
            let next_gate = if scope::applies(&d.metadata)
                && d.metadata.get("delivery_scope").is_none()
            {
                "Legacy scope unverified. No frozen approval credit for a new decision.".into()
            } else if !legacy
                && historical(&d.metadata)
                && matches!(d.kind.as_str(), "uat" | "release")
                && scope::applies(&d.metadata)
            {
                let current = applicability(r, d);
                match current {
                    Ok(()) => "Historical decision. Current evidence matches. A new decision requires separate approval.".into(),
                    Err(e) => format!("Historical decision. Current evidence unavailable. {e:#}"),
                }
            } else if legacy || historical(&d.metadata) {
                "Historical or legacy record; open linked evidence and use a new record for a correction".into()
            } else {
                let mut candidate = d.clone();
                let target = match d.kind.as_str() {
                    "change" | "uat" => "accepted",
                    "release" if d.metadata["workflow_status"] == "ready" => "released",
                    "release" => "ready",
                    _ => "measured",
                };
                let basis = if target == "released" {
                    candidate
                        .metadata
                        .as_object_mut()
                        .unwrap()
                        .remove("delivery_scope");
                    ready_basis(r, d)
                } else {
                    Ok(())
                };
                candidate.metadata["workflow_status"] = json!(target);
                match basis.and_then(|_| check(r, &candidate)) {
                    Ok(()) => format!(
                        "{target}: required fields and links present; this is not an approval or an automatic transition"
                    ),
                    Err(e) => format!("{target}: {e:#}"),
                }
            };
            entries.push(Entry {
                document: d.clone(),
                problem,
                next_gate,
            });
        }
        Self {
            loaded_at: records::timestamp(),
            entries,
            problem: None,
        }
    }
    pub fn value(&self) -> Value {
        json!({"loaded_at":self.loaded_at,"problem":self.problem,"trust":"recorded data; structural checks do not attest decisions or outcomes","records":self.entries.iter().map(|e| json!({"path":e.document.path,"id":e.document.id,"type":e.document.kind,"workflow_status":e.document.metadata["workflow_status"],"problem":e.problem,"delivery_scope":e.document.metadata["delivery_scope"],"next_gate":e.next_gate})).collect::<Vec<_>>()})
    }
}

/// A recorded release is a historical observation, independent of today's test winners.
pub(crate) fn history(r: &Records, req: &Document) -> Vec<Value> {
    let mut results = Vec::new();
    for d in &r.active {
        let m = &d.metadata;
        if d.kind != "release"
            || m["workflow_status"] != "released"
            || !traceability::execution::actual_record(d)
        {
            continue;
        }
        let status = if let Some(scope) = m.get("delivery_scope") {
            if req
                .id
                .as_ref()
                .is_none_or(|id| scope["requirements"].get(id).is_none())
            {
                continue;
            }
            if scope::recorded(d).is_ok() {
                "recorded"
            } else {
                "invalid"
            }
        } else {
            let Ok(uats) = r.targets(m.get("uat_records"), &["uat"]) else {
                continue;
            };
            if !uats.iter().any(|u| {
                r.targets(u.metadata.get("requirements"), &["requirement"])
                    .is_ok_and(|docs| docs.iter().any(|q| q.id == req.id))
            }) {
                continue;
            }
            "legacy_unverified"
        };
        results.push(json!({
            "id":d.id,"path":d.path,"released_at":m["released_at"],
            "baseline_id":m["baseline_id"],"test_runs":m["test_runs"],"scope":status
        }));
    }
    results
}

/// Every selected observation must refer to the candidate. Component-qualified
/// identities have one version per deployable and must cover the whole manifest.
fn candidate(m: &Value, runs: &[Document]) -> Result<()> {
    let builds = runs
        .iter()
        .map(|d| records::string(&d.metadata, "build"))
        .collect::<Result<BTreeSet<_>>>()?;
    ensure!(
        builds
            .iter()
            .all(|b| traceability::execution::identified(b)),
        "Expected a known build identity"
    );
    let rows = m["candidate_manifest"].as_array();
    ensure!(
        m["candidate_manifest"].is_null() || rows.is_some(),
        "Expected candidate_manifest list"
    );
    if let Some(rows) = rows.filter(|a| !a.is_empty()) {
        ensure!(
            m["candidate_build"].is_null(),
            "Choose one candidate representation"
        );
        let mut names = BTreeSet::new();
        for row in rows {
            let key = row.as_str().context("Expected component@version")?;
            let (name, v) = key.split_once('@').context("Expected component@version")?;
            records::identifier(name)?;
            ensure!(
                names.insert(name)
                    && !v.trim().is_empty()
                    && v.trim() == v
                    && !v.contains('@')
                    && builds.contains(key),
                "Missing or conflicting candidate component {key}"
            );
        }
        ensure!(names.len() == builds.len(), "Unexpected tested component");
    } else {
        let build = records::string(m, "candidate_build")?;
        ensure!(
            builds.len() == 1 && builds.contains(&build),
            "Every selected test must pass on candidate_build {build}"
        );
    }
    Ok(())
}
