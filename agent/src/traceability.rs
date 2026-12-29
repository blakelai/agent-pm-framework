mod resolver;
use crate::{
    records::{self, Records, fingerprint, positive_version, truth},
    workspace::Document,
};
use anyhow::{Context, Result};
use chrono::{DateTime, FixedOffset};
pub use resolver::{LinkError, Pin, Relation, Step, lineage};
pub(crate) use resolver::{View, digest, provenance, recorded_paths, relations, source_paths};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn declared_criteria(body: &str) -> BTreeSet<String> {
    declarations(body).into_iter().map(|(id, _)| id).collect()
}

pub(crate) fn declarations(body: &str) -> Vec<(String, String)> {
    static DECLARATION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?mx)^[\t\x20]*(?: (?:[-*+]|[0-9]+[.)])[\t\x20]+ )?(?:\*\*|__)?(AC-[0-9]+)(?:\*\*|__)?[\t\x20]*[:：]
            | ^[\t\x20]*\|[\t\x20]*(?:\*\*|__)?(AC-[0-9]+)(?:\*\*|__)?[\t\x20]*\|
            | ^[\t\x20]*\#{1,6}[\t\x20]+(?:\*\*|__)?(AC-[0-9]+)(?:\*\*|__)?(?:[\t\x20：:]|$)").unwrap()
    });
    let prose = crate::markdown::Prose::new(body);
    let text = prose.text();
    let mut literals = crate::markdown::literal_ranges(text).peekable();
    DECLARATION
        .captures_iter(text)
        .filter_map(|c| {
            let id = c.iter().skip(1).flatten().next()?;
            while literals.peek().is_some_and(|r| r.end <= id.start()) {
                literals.next();
            }
            (!literals.peek().is_some_and(|r| r.contains(&id.start()))).then(|| {
                (
                    id.as_str().to_owned(),
                    text[c.get(0).unwrap().start()..]
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                )
            })
        })
        .collect()
}

pub(crate) fn supports_case_mapping(d: &Document) -> bool {
    relations(&d.kind, View::Acceptance).next().is_some()
}

/// Explicit TC declarations identify an acceptance criterion by its owning PBI.
pub(crate) fn case_criteria(
    records: &Records,
    case: &Document,
) -> Result<BTreeSet<(String, String)>> {
    metadata_criteria(records, &case.metadata)
}
pub(crate) fn metadata_criteria(
    records: &Records,
    metadata: &Value,
) -> Result<BTreeSet<(String, String)>> {
    let mut links = BTreeSet::new();
    let Some(raw) = metadata.get(Relation::CoversAc.field()) else {
        return Ok(links);
    };
    let requirements = records.targets(metadata.get("requirements"), &["requirement"])?;
    for entry in raw.as_array().context("covers_ac must be a list")? {
        links.insert(case_criterion(records, &requirements, entry)?);
    }
    Ok(links)
}

pub(crate) fn requires_case(work: &str) -> bool {
    matches!(work, "feature" | "migration" | "bug")
}

fn case_criterion(
    records: &Records,
    requirements: &[Document],
    entry: &Value,
) -> Result<(String, String)> {
    let (pbi, ac) = resolver::criterion(records, entry.as_str(), false)?;
    check_overlap(records, requirements, pbi)?;
    Ok((pbi.id.clone().unwrap(), ac.to_owned()))
}

fn check_overlap(records: &Records, requirements: &[Document], pbi: &Document) -> Result<()> {
    let id = pbi.id.as_deref().unwrap();
    let satisfies = Relation::Satisfies.targets(records, pbi)?;
    anyhow::ensure!(
        requirements
            .iter()
            .any(|r| satisfies.iter().any(|s| s.path == r.path)),
        "Test case and PBI must share a requirement: TC.requirements must overlap {id}.satisfies. origins alone do not qualify. For an origin-only enabler record inspectable acceptance and DoD evidence at completion; do not invent a requirement."
    );
    Ok(())
}

type Designs = BTreeMap<String, BTreeSet<String>>;

#[derive(serde::Serialize)]
struct MappingError {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    entry: Option<Value>,
    message: String,
}

#[derive(Default)]
struct AcceptanceFacts {
    designs: BTreeMap<String, Designs>,
    explicit: BTreeMap<String, Designs>,
    diagnostics: Vec<MappingError>,
}

impl AcceptanceFacts {
    fn invalid(&mut self, d: &Document, entry: Option<&Value>, message: impl ToString) {
        self.diagnostics.push(MappingError {
            path: d.path.clone(),
            entry: entry.cloned(),
            message: message.to_string(),
        });
    }

    // A malformed sibling invalidates the case for completion, but its valid
    // links remain visible in coverage. Unrelated cases cannot block an item.
    fn collect(records: &Records, target: Option<&Document>) -> Self {
        let mut facts = Self::default();
        for case in records.active.iter().filter(|d| supports_case_mapping(d)) {
            let Some(raw) = case.metadata.get(Relation::CoversAc.field()) else {
                continue;
            };
            if let Some(item) = target
                && !raw.as_array().is_some_and(|entries| {
                    entries.iter().any(|v| {
                        v.as_str()
                            .and_then(|s| s.split_once('#'))
                            .is_some_and(|(id, _)| Some(id) == item.id.as_deref())
                    })
                })
            {
                continue;
            }
            let result = (|| -> Result<()> {
                let requirements = Relation::Requirements.targets(records, case)?;
                let id = case.id.as_ref().context("Missing TC ID")?;
                records.by_id(id)?;
                for entry in raw.as_array().context("covers_ac must be a list")? {
                    match case_criterion(records, &requirements, entry) {
                        Ok((pbi, ac)) => {
                            facts
                                .designs
                                .entry(pbi)
                                .or_default()
                                .entry(ac)
                                .or_default()
                                .insert(id.clone());
                        }
                        Err(e) => facts.invalid(case, Some(entry), e),
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                facts.invalid(case, None, e);
            }
        }
        for pbi in target.into_iter().chain(
            records
                .active
                .iter()
                .filter(|d| target.is_none() && d.kind == "pbi"),
        ) {
            let Some(id) = &pbi.id else { continue };
            let Some(raw) = pbi.metadata.get("ac_coverage").filter(|v| !v.is_null()) else {
                continue;
            };
            let Some(entries) = raw.as_array() else {
                facts.invalid(pbi, Some(raw), "ac_coverage must be a list");
                continue;
            };
            for entry in entries {
                let Some((ac, tc)) = entry.as_str().and_then(|s| s.split_once('=')) else {
                    facts.invalid(
                        pbi,
                        Some(entry),
                        if target.is_some() {
                            "Use AC mapping format AC-01=TC-001"
                        } else {
                            "Use AC-01=TC-001 in ac_coverage"
                        },
                    );
                    continue;
                };
                // Even an invalid selection is an execution obligation, never a valid design.
                facts
                    .explicit
                    .entry(id.clone())
                    .or_default()
                    .entry(ac.into())
                    .or_default()
                    .insert(tc.into());
                if !declared_criteria(&pbi.body).contains(ac) {
                    facts.invalid(
                        pbi,
                        Some(entry),
                        if target.is_some() {
                            "Use AC mapping format AC-01=TC-001".into()
                        } else {
                            format!("Unknown legacy acceptance criterion {ac}")
                        },
                    );
                    continue;
                }
                match check_legacy_case(records, pbi, ac, tc) {
                    Ok(()) => {
                        facts
                            .designs
                            .entry(id.clone())
                            .or_default()
                            .entry(ac.into())
                            .or_default()
                            .insert(tc.into());
                    }
                    Err(e) => facts.invalid(pbi, Some(entry), e),
                }
            }
        }
        facts
    }
}

pub(crate) struct Acceptance {
    pub designs: Designs,
    // Legacy PBI selections require every selected case to pass. Other
    // designs for the same criterion are alternatives.
    pub explicit: Designs,
    pub errors: Vec<String>,
}

pub(crate) fn acceptance(records: &Records, pbi: &Document) -> Result<Designs> {
    let facts = item_facts(records, pbi)?;
    if let Some(error) = facts.errors.first() {
        anyhow::bail!("{}", error);
    }
    Ok(facts.designs)
}

pub(crate) fn item_facts(records: &Records, pbi: &Document) -> Result<Acceptance> {
    let id = pbi.id.as_ref().context("Missing PBI ID")?;
    let mut facts = AcceptanceFacts::collect(records, Some(pbi));

    Ok(Acceptance {
        errors: facts.diagnostics.into_iter().map(|e| e.message).collect(),
        designs: facts.designs.remove(id).unwrap_or_default(),
        explicit: facts.explicit.remove(id).unwrap_or_default(),
    })
}

fn check_legacy_case(records: &Records, pbi: &Document, ac: &str, tc: &str) -> Result<()> {
    let case = records.by_id(tc)?;
    anyhow::ensure!(case.kind == "testcase", "AC must map to a test case");
    if case.metadata.get(Relation::CoversAc.field()).is_some() {
        anyhow::ensure!(
            case_criteria(records, case)?
                .contains(&(pbi.id.clone().context("Missing PBI ID")?, ac.to_owned())),
            "Legacy mapping conflicts with TC covers_ac"
        );
    }
    let reqs = Relation::Satisfies.targets(records, pbi)?;
    let tested = Relation::Requirements.targets(records, case)?;
    anyhow::ensure!(
        reqs.is_empty() || reqs.iter().any(|r| tested.iter().any(|t| t.path == r.path)),
        "Legacy case tests a different requirement"
    );
    Ok(())
}

pub fn latest_results(
    records: &Records,
    cases: &[Document],
    requirements: &[Document],
) -> Result<BTreeMap<String, Document>> {
    latest_results_from(records, cases, requirements, &records.active)
}
pub fn latest_results_from(
    records: &Records,
    cases: &[Document],
    requirements: &[Document],
    runs: &[Document],
) -> Result<BTreeMap<String, Document>> {
    let mut tokens = BTreeMap::new();
    for req in requirements {
        positive_version(&req.metadata)?;
        tokens.insert(req.id.as_deref().unwrap(), fingerprint(req)?);
    }
    let mut needed = BTreeMap::new();
    for case in cases {
        let covered = Relation::Requirements.targets(records, case)?;
        needed.insert(
            case.id.as_deref().unwrap(),
            covered
                .iter()
                .filter_map(|d| tokens.get(d.id.as_deref().unwrap()).cloned())
                .collect::<BTreeSet<_>>(),
        );
    }
    let mut latest: BTreeMap<String, ((DateTime<FixedOffset>, bool), Document)> = BTreeMap::new();
    for d in runs {
        let m = &d.metadata;
        if d.kind != "test_run"
            || truth(&m["simulation"])
            || ![
                "executed_at",
                "executed_by",
                "environment",
                "build",
                "evidence",
                "requirement_versions",
            ]
            .iter()
            .all(|k| truth(&m[k]))
        {
            continue;
        }
        let Some(when) = m["executed_at"].as_str().and_then(|s| {
            DateTime::parse_from_rfc3339(s)
                .or_else(|_| DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f%:z"))
                .ok()
        }) else {
            continue;
        };
        if !matches!(records.targets(m.get("evidence"), &[]), Ok(v) if !v.is_empty()) {
            continue;
        }
        let versions: BTreeSet<_> = m["requirement_versions"]
            .as_array()
            .context("requirement_versions must be a list")?
            .iter()
            .map(|v| {
                v.as_str()
                    .context("Requirement version token must be a string")
            })
            .collect::<Result<_>>()?;
        for case in Relation::Cases.targets(records, d)? {
            let id = case.id.as_deref().unwrap();
            let Some(required) = needed.get(id).filter(|s| !s.is_empty()) else {
                continue;
            };
            if !required
                .iter()
                .all(|token| versions.contains(token.as_str()))
            {
                continue;
            }
            let rank = (when, m["result"] != "passed");
            if latest.get(id).is_none_or(|(previous, _)| rank >= *previous) {
                latest.insert(id.into(), (rank, d.clone()));
            }
        }
    }
    Ok(latest.into_iter().map(|(id, (_, d))| (id, d)).collect())
}
pub struct Coverage {
    pub pbis: Vec<Document>,
    pub cases: Vec<Document>,
    pub runs: Vec<Document>,
    pub releases: Vec<Document>,
    pub missing: BTreeSet<String>,
}
pub fn evidence_for(records: &Records, req: &Document) -> Result<Coverage> {
    let id = req.id.as_deref().context("Requirement needs an id")?;
    let (mut pbis, mut cases) = (vec![], vec![]);
    for d in &records.active {
        let Some(relation) = relations(&d.kind, View::RequirementCoverage).next() else {
            continue;
        };
        if relation
            .targets(records, d)?
            .iter()
            .any(|target| target.id.as_deref() == Some(id))
        {
            if d.kind == "pbi" {
                pbis.push(d.clone());
            } else {
                cases.push(d.clone());
            }
        }
    }
    let latest = latest_results(records, &cases, std::slice::from_ref(req))?;
    let missing = cases
        .iter()
        .filter(|case| {
            latest
                .get(case.id.as_deref().unwrap())
                .is_none_or(|r| r.metadata["result"] != "passed")
        })
        .map(|d| d.id.clone().unwrap())
        .collect::<BTreeSet<_>>();
    let mut run_ids = BTreeSet::new();
    let runs: Vec<_> = latest
        .values()
        .filter(|d| d.metadata["result"] == "passed" && run_ids.insert(d.id.clone().unwrap()))
        .cloned()
        .collect();
    let mut releases = vec![];
    for d in &records.active {
        let m = &d.metadata;
        if d.kind != "release" || m["workflow_status"] != "released" || truth(&m["simulation"]) {
            continue;
        }
        if crate::delivery::check(records, d).is_err() {
            continue;
        }
        let release_items = records.targets(m.get("items"), &["pbi"])?;
        let release_runs = records.targets(m.get("test_runs"), &["test_run"])?;
        if !pbis.is_empty()
            && pbis.iter().all(|p| {
                p.metadata["delivery_status"] == "done"
                    && release_items.iter().any(|r| r.id == p.id)
            })
            && !runs.is_empty()
            && missing.is_empty()
            && runs
                .iter()
                .all(|r| release_runs.iter().any(|d| d.id == r.id))
        {
            releases.push(d.clone());
        }
    }
    Ok(Coverage {
        pbis,
        cases,
        runs,
        releases,
        missing,
    })
}
pub fn report(records: &Records) -> Result<Value> {
    let mut body = "# Atomic requirement coverage\n\nCoverage refers to current requirement versions; historical releases pin their baselines. A passing record must match version and hash and provide execution evidence. Evidence sufficiency still needs review. Simulations do not qualify.\n\n| Requirement | PBI | Test cases | Matching passed runs | Release | Gaps |\n|---|---|---|---|---|---|\n".to_owned();
    let mut rows = vec![];
    let mut has_gaps = false;
    let index = crate::freshness::Inventory::scan(records);
    let AcceptanceFacts {
        mut designs,
        diagnostics,
        ..
    } = AcceptanceFacts::collect(records, None);
    let mut policy = BTreeMap::new();
    for pbi in records.active.iter().filter(|d| d.kind == "pbi") {
        let Some(id) = &pbi.id else { continue };
        let work = pbi.metadata["work_type"].as_str().unwrap_or("");
        let required = requires_case(work);
        let linked = Relation::Satisfies.targets(records, pbi);
        let mode = if required {
            "required"
        } else if !matches!(work, "enabler" | "spike") || linked.is_err() {
            "review_required"
        } else if linked.as_ref().is_ok_and(|r| r.is_empty()) {
            "not_applicable"
        } else {
            "optional"
        };
        policy.insert(id.clone(),json!({"work_type":work,"case_policy":mode,"satisfies":linked.ok().map(|items|items.into_iter().filter_map(|d|d.id).collect::<Vec<_>>()),"done_evidence":["acceptance_evidence","dod_evidence"]}));
        let map = designs.entry(id.clone()).or_default();
        for ac in declared_criteria(&pbi.body) {
            map.entry(ac).or_default();
        }
    }
    for req in records.active.iter().filter(|d| d.kind == "requirement") {
        let coverage = evidence_for(records, req)?;
        let mut gaps: Vec<String> = vec![];
        if coverage.pbis.is_empty() {
            gaps.push("No PBI assigned".into());
        }
        if coverage
            .pbis
            .iter()
            .any(|d| d.metadata["delivery_status"] != "done")
        {
            gaps.push("Work incomplete".into());
        }
        if coverage.cases.is_empty() {
            gaps.push("Missing test cases".into());
        }
        if coverage.runs.is_empty() || !coverage.missing.is_empty() {
            gaps.push("Missing current-version test results".into());
        }
        if coverage.releases.is_empty() {
            gaps.push("Not released".into());
        }
        let names = |docs: &[Document]| {
            if docs.is_empty() {
                "—".into()
            } else {
                docs.iter()
                    .map(records::link)
                    .collect::<Vec<_>>()
                    .join("、")
            }
        };
        let mut freshness = BTreeMap::new();
        let mut current_runs = BTreeSet::new();
        for run in &coverage.runs {
            if Relation::Cases
                .targets(records, run)?
                .iter()
                .all(|tc| tc.metadata.get("sources").is_some() && index.upstream(tc).is_empty())
            {
                current_runs.insert(run.id.clone());
            }
        }
        for case in &coverage.cases {
            let issues = index.upstream(case);
            let state = if !issues.is_empty() {
                "review_required"
            } else if case.metadata.get("sources").is_none() {
                "legacy_unpinned"
            } else {
                "current"
            };
            if !issues.is_empty() {
                gaps.push(format!(
                    "Review source pins for {}",
                    case.id.as_deref().unwrap_or(&case.path)
                ));
            }
            freshness.insert(
                case.id.as_deref().unwrap_or(&case.path),
                json!({"status":state,"issues":issues}),
            );
        }
        let mut by_item = BTreeMap::new();
        for pbi in &coverage.pbis {
            let id = pbi.id.as_ref().context("Missing PBI ID")?;
            if let Some(map) = designs.get(id) {
                for (ac, cases) in map {
                    if cases.is_empty() && policy[id]["case_policy"] == "required" {
                        gaps.push(format!("Missing test design for {id}#{ac}"));
                    }
                }
                by_item.insert(id, map);
            }
        }
        body.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            records::link(req),
            names(&coverage.pbis),
            names(&coverage.cases),
            names(&coverage.runs),
            names(&coverage.releases),
            if gaps.is_empty() {
                "Coverage complete".into()
            } else {
                gaps.join("；")
            }
        ));
        let ids = |docs: &[Document]| {
            docs.iter()
                .map(|d| d.id.clone().unwrap())
                .collect::<Vec<_>>()
        };
        has_gaps |= !gaps.is_empty();
        rows.push(json!({"requirement":req.id,"pbis":ids(&coverage.pbis),"cases":ids(&coverage.cases),"passed_runs":ids(&coverage.runs),"current_pinned_passed_runs":current_runs,"design_freshness":freshness,"releases":ids(&coverage.releases),"acceptance_criteria":by_item,"missing_cases":coverage.missing,"gaps":gaps}));
    }
    if designs.values().any(|ac| !ac.is_empty()) || !diagnostics.is_empty() {
        body.push_str("\n## Acceptance criterion design coverage\n");
        body.push_str("\nAC mappings show structural links only. Review each flow against its REQ, including unchanged values and prohibited side effects. Product cases link TC.requirements to PBI.satisfies. Origins alone do not qualify. All work needs acceptance and DoD evidence at completion.\n");
        for (id, map) in &designs {
            let mode = policy[id]["case_policy"]
                .as_str()
                .unwrap_or("review_required");
            body.push_str(&format!("\n- {id}: product TC policy = {mode}"));
            for (ac, cases) in map {
                if cases.is_empty() && mode != "required" {
                    body.push_str(&format!("\n- {id}#{ac}: {mode} (no product case)"));
                } else if cases.is_empty() {
                    body.push_str(&format!("\n- Missing test design for {id}#{ac}"));
                } else {
                    body.push_str(&format!(
                        "\n- {id}#{ac} → {}",
                        cases.iter().cloned().collect::<Vec<_>>().join(", ")
                    ));
                }
            }
        }
        body.push('\n');
    }
    body.push_str("\n## Design source freshness\n\nAC links describe design. Matching runs retain their recorded baseline. Neither establishes current verification for stale or unpinned cases.\n");
    for case in records.active.iter().filter(|d| supports_case_mapping(d)) {
        let issues = index.upstream(case);
        if issues.is_empty() {
            body.push_str(&format!(
                "\n- {}: {}",
                case.path,
                if case.metadata.get("sources").is_some() {
                    "current pins"
                } else {
                    "legacy, no pins"
                }
            ));
        }
        for issue in issues {
            body.push_str(&format!("\n- {}: {}", case.path, issue.message()));
        }
    }
    body.push('\n');
    for diagnostic in &diagnostics {
        body.push_str(&format!(
            "\n- Invalid AC mapping in {}: {}\n",
            json!(diagnostic.path),
            json!(diagnostic.message)
        ));
    }
    for (id, map) in &designs {
        if policy[id]["case_policy"] == "required" && map.values().any(BTreeSet::is_empty) {
            has_gaps = true;
        }
        policy.get_mut(id).unwrap()["acceptance_criteria"] = json!(map);
    }
    has_gaps |= !diagnostics.is_empty();
    let summary = if rows.is_empty() {
        "No atomic requirements. No traceability to assess."
    } else if has_gaps {
        "Requirements have traceability gaps."
    } else {
        "All assessed requirements have complete recorded traceability."
    };
    if rows.is_empty() {
        body.push_str("\nNo atomic requirements.\n");
    }
    let review = index.review(records, None);
    body.push_str(&review.summary());
    Ok(
        json!({"source_review":review,"report":records::write_report(&records.workspace,"90_Agent/Reports/Traceability-Report.md","REPORT-TRACE",&body)?,"coverage":rows,"pbi_design":policy,"design_review":{"semantic_completeness":"not_assessed","check":"Compare each mapped flow with its requirement, actions, expected changes, invariants and forbidden side effects."},"mapping_diagnostics":diagnostics,"summary":summary}),
    )
}
