//! Capture is an explicit operator action. Matching reads the saved scope
//! without filling gaps from today's design or editing any historical record.
use super::*;
use anyhow::ensure;

fn case_basis(
    r: &Records,
    case: &Document,
    capture: bool,
    baseline: Option<&str>,
) -> Result<Value> {
    let token = |req: &Document| -> Result<String> {
        if let Some(id) = baseline {
            // The selected item's REQs are only a projection. Every sibling
            // of this shared case must come from the same approved manifest.
            return fingerprint(&crate::baselines::pinned_document(
                r,
                id,
                req.id.as_deref().context("Missing REQ id")?,
            )?);
        }
        fingerprint(req)
    };
    positive_version(&case.metadata)?;
    let scope = case_scope(r, &case.metadata)?;
    ensure!(
        !scope.criteria.is_empty() || !scope.requirements.is_empty(),
        "Missing test scope"
    );
    let mut criteria = BTreeMap::new();
    for (id, ac) in scope.criteria {
        let p = r.by_id(&id)?;
        let version = positive_version(&p.metadata)?;
        let pin = resolver::pin(case, p)?;
        ensure!(
            pin == Pin::Current || (!capture && matches!(pin, Pin::Stale(_))),
            "Review the owning PBI pin for {id}#{ac}"
        );
        if baseline.is_none() {
            verify_basis(r, p, &ac)?;
        }
        let requirements = criterion_requirements(r, p, &ac)?;
        let origin = if requirements.is_empty() {
            Some(Relation::Origins.targets(r, p)?[0].hash.clone())
        } else {
            None
        };
        let mapped = requirements.iter().map(token).collect::<Result<Vec<_>>>()?;
        let basis = records::content_hash(&crate::freshness::basis(p), &p.body)?;
        let raw = if let Pin::Stale(sha) = pin {
            sha
        } else {
            &p.hash
        };
        criteria.insert(format!("{id}#{ac}"),json!({"version":version,"sha256":raw,"basis_sha256":basis,"requirements":mapped,"issue_sha256":origin}));
    }
    let mut requirements = BTreeSet::new();
    for req in scope.requirements {
        if baseline.is_none() {
            positive_version(&req.metadata)?;
        }
        requirements.insert(token(&req)?);
    }
    Ok(
        json!({"version":case.metadata["version"],"sha256":case.hash,"criteria":criteria,"requirements":requirements}),
    )
}

fn proof(docs: Vec<Document>) -> Result<BTreeMap<String, String>> {
    let mut pins = BTreeMap::new();
    for d in docs {
        ensure!(
            !matches!(
                d.kind.as_str(),
                "test_run" | "testcase" | "pbi" | "requirement"
            ) && pins.insert(d.path, d.hash).is_none(),
            "Provide distinct execution evidence"
        );
    }
    ensure!(!pins.is_empty(), "Missing test proof");
    Ok(pins)
}

pub(crate) fn capture(
    r: &Records,
    cases: &[String],
    build: &str,
    evidence: &[String],
) -> Result<Value> {
    ensure!(
        !build.trim().is_empty() && !cases.is_empty(),
        "Need a build and cases"
    );
    let mut tests = BTreeMap::new();
    let mut versions = BTreeSet::new();
    let inventory = crate::freshness::Inventory::scan(r);
    for id in cases {
        let tc = r.by_id(id)?;
        ensure!(
            tc.kind == "testcase" && inventory.upstream(tc).is_empty(),
            "Review {id} and its upstream pins"
        );
        lineage(r, id)?;
        let basis = case_basis(r, tc, true, None)?;
        for req in basis["requirements"].as_array().unwrap() {
            versions.insert(req.as_str().unwrap().to_owned());
        }
        ensure!(tests.insert(id, basis).is_none(), "Duplicate case {id}");
    }
    let pins = proof(r.targets(Some(&json!(evidence)), &[])?)?;
    Ok(
        json!({"cases":cases,"build":build,"evidence":evidence,"requirement_versions":versions,
        "execution_scope":{"schema":1,"build":build,"evidence":pins,"cases":tests}}),
    )
}

mod frozen;
use frozen::FrozenCase;

/// Compute the expected identity once per selected case. A frozen event
/// carries its own membership. Only legacy events use the outer case list
/// and token set for membership. Neither path examines the outcome or proof.
pub(super) struct Identity {
    frozen: Option<FrozenCase>,
    legacy: BTreeSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Relevance {
    Exact,
    Uncertain,
    Disjoint,
}

impl Identity {
    pub(super) fn for_case(
        r: &Records,
        tc: &Document,
        usage: ProofUse,
        tokens: &BTreeMap<&str, String>,
        baseline: Option<&str>,
    ) -> Result<Self> {
        let scope = scope_for(r, &tc.metadata, usage)?;
        if let Some(id) = baseline {
            for (owner, _) in &scope.criteria {
                let p = r.by_id(owner)?;
                if matches!(
                    p.metadata["work_type"].as_str(),
                    Some("feature" | "migration")
                ) {
                    ensure!(
                        p.metadata["baseline_id"] == id,
                        "Shared case owner {owner} has a different execution baseline"
                    );
                }
            }
        }
        let mut required: BTreeSet<_> = scope
            .requirements
            .iter()
            .filter_map(|req| tokens.get(req.id.as_deref()?).cloned())
            .collect();
        let frozen = case_basis(
            r,
            tc,
            false,
            if usage == ProofUse::Recorded {
                Some(baseline.context("Missing execution baseline")?)
            } else {
                None
            },
        )
        .and_then(|v| FrozenCase::parse(&v))
        .ok()
        .filter(|basis| {
            (scope.requirements.is_empty() || !required.is_empty())
                && required.is_subset(&basis.requirements)
        });
        if tc.metadata.get("requirements").is_none()
            || usage == ProofUse::Current && !scope.criteria.is_empty()
        {
            required.clear();
        }
        Ok(Self {
            frozen,
            legacy: required,
        })
    }
    pub(super) fn relevance(&self, r: &Records, tc: &Document, m: &Value) -> Relevance {
        if let Some(scope) = m.get("execution_scope") {
            let Some(expected) = &self.frozen else {
                return Relevance::Disjoint;
            };
            let id = tc.id.as_deref().unwrap();
            if let Some(saved) = scope["cases"].get(id) {
                return FrozenCase::parse(saved)
                    .map_or(Relevance::Uncertain, |actual| expected.compare(&actual));
            }
            // A damaged inner roster cannot erase an explicit membership.
            if m["cases"].as_array().is_some_and(|rows| {
                rows.iter()
                    .filter_map(Value::as_str)
                    .any(|raw| raw == id || r.resolve_path(raw).is_ok_and(|path| path == tc.path))
            }) {
                return Relevance::Uncertain;
            }
        } else if !self.legacy.is_empty()
            && m["requirement_versions"]
                .as_array()
                .is_some_and(|versions| {
                    self.legacy
                        .iter()
                        .all(|token| versions.contains(&json!(token)))
                })
        {
            return Relevance::Exact;
        }
        Relevance::Disjoint
    }
}

pub(super) fn valid_proof(r: &Records, run: &Document) -> bool {
    let m = &run.metadata;
    let Ok(docs) = r.targets(m.get("evidence"), &[]) else {
        return false;
    };
    match m.get("execution_scope") {
        None => !docs.is_empty(),
        Some(scope) => {
            validate(m).is_ok() && proof(docs).is_ok_and(|pins| json!(pins) == scope["evidence"])
        }
    }
}

/// Validate the historical envelope without reading any current TC, PBI
/// or REQ. A remap must never make an old execution structurally invalid.
pub(crate) fn validate(m: &Value) -> Result<()> {
    let scope = &m["execution_scope"];
    ensure!(
        scope["schema"] == 1
            && scope["build"] == m["build"]
            && scope["build"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
        "Missing execution schema or build mismatch"
    );
    let pins = scope["evidence"]
        .as_object()
        .context("Missing proof pins")?;
    ensure!(
        !pins.is_empty()
            && pins
                .values()
                .all(|h| h.as_str().is_some_and(resolver::valid_digest)),
        "Missing or malformed proof hash"
    );
    let cases = scope["cases"]
        .as_object()
        .context("Missing captured tests")?;
    ensure!(
        !cases.is_empty()
            && m["cases"]
                .as_array()
                .is_some_and(|rows| rows.len() == cases.len()
                    && cases.keys().all(|id| rows.contains(&json!(id)))),
        "Case list differs from captured scope"
    );
    let mut versions = BTreeSet::new();
    for case in cases.values() {
        versions.extend(FrozenCase::parse(case)?.requirements);
    }
    let outer = frozen::unique_tokens(&m["requirement_versions"])?;
    ensure!(
        versions == outer,
        "Requirement versions disagree with execution scope"
    );
    Ok(())
}
