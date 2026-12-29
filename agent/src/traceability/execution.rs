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

pub(crate) fn actual_record(d: &Document) -> bool {
    crate::source_navigation::visible(&d.path)
        && matches!(
            d.metadata.get("simulation"),
            None | Some(Value::Bool(false))
        )
}

fn proof(docs: Vec<Document>) -> Result<BTreeMap<String, String>> {
    let mut pins = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for d in docs {
        ensure!(
            actual_record(&d)
                && !d.kind.trim().is_empty()
                && d.id
                    .as_deref()
                    .is_some_and(|id| records::identifier(id).is_ok())
                && ids.insert(d.id.clone()),
            "Provide actual, visible execution evidence with distinct IDs"
        );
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
/// carries its own membership. Outer membership survives lost or damaged
/// scope, independently of whether legacy proof can authorize a pass.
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
    pub(super) fn relevance(&self, r: &Records, tc: &Document, m: &Value) -> Result<Relevance> {
        let id = tc.id.as_deref().unwrap();
        if let Some(saved) = m["execution_scope"]["cases"].get(id) {
            return Ok(match &self.frozen {
                Some(expected) => FrozenCase::parse(saved)
                    .map_or(Relevance::Uncertain, |actual| expected.compare(&actual)),
                None => Relevance::Uncertain,
            });
        }
        let named = |raw: &str| raw == id || r.resolve_path(raw).is_ok_and(|path| path == tc.path);
        // With neither roster intact, surviving REQ tokens can still
        // implicate this case. They cannot establish positive membership.
        let inner_empty = m["execution_scope"]["cases"]
            .as_object()
            .is_none_or(|map| map.is_empty());
        let rows = m["cases"].as_array();
        if inner_empty
            && rows.is_none_or(|items| !items.iter().any(Value::is_string))
            && m["requirement_versions"].as_array().is_some_and(|tokens| {
                tokens.iter().filter_map(Value::as_str).any(|token| {
                    self.legacy.contains(token)
                        || self
                            .frozen
                            .as_ref()
                            .is_some_and(|case| case.requirements.contains(token))
                })
            })
        {
            return Ok(Relevance::Uncertain);
        }
        let Some(rows) = rows else {
            return Ok(if m["cases"].as_str().is_some_and(named) {
                Relevance::Uncertain
            } else {
                Relevance::Disjoint
            });
        };
        if !rows.iter().filter_map(Value::as_str).any(named) {
            return Ok(Relevance::Disjoint);
        }
        if m.get("execution_scope").is_some() || self.legacy.is_empty() {
            return Ok(Relevance::Uncertain);
        }
        let Some(versions) = m["requirement_versions"].as_array() else {
            return Ok(Relevance::Uncertain);
        };
        ensure!(
            versions.iter().all(Value::is_string),
            "Requirement version token must be a string"
        );
        if self
            .legacy
            .iter()
            .all(|token| versions.contains(&json!(token)))
        {
            return Ok(Relevance::Exact);
        }
        Ok(
            if frozen::unique_tokens(&m["requirement_versions"])
                .is_ok_and(|tokens| !tokens.is_empty())
            {
                Relevance::Disjoint
            } else {
                Relevance::Uncertain
            },
        )
    }
}

pub(super) fn time(m: &Value) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(m["executed_at"].as_str()?).ok()
}

pub(crate) fn actual_metadata(m: &Value) -> bool {
    time(m).is_some()
        && matches!(m["result"].as_str(), Some("passed" | "failed" | "blocked"))
        && ["executed_by", "environment", "build"]
            .iter()
            .all(|key| m[key].as_str().is_some_and(|s| !s.trim().is_empty()))
}

pub(crate) fn valid_proof(r: &Records, run: &Document, usage: ProofUse) -> bool {
    let m = &run.metadata;
    let Ok(docs) = r.targets(m.get("evidence"), &[]) else {
        return false;
    };
    if usage == ProofUse::Recorded && m.get("execution_scope").is_none() {
        return !docs.is_empty()
            && ["executed_by", "environment", "build"]
                .iter()
                .all(|k| truth(&m[k]));
    }
    if !actual_record(run)
        || !actual_metadata(m)
        || run
            .id
            .as_deref()
            .is_none_or(|id| records::identifier(id).is_err())
    {
        return false;
    }
    let Ok(pins) = proof(docs) else {
        return false;
    };
    match m.get("execution_scope") {
        None => {
            Relation::Cases
                .targets(r, run)
                .is_ok_and(|cases| !cases.is_empty())
                && frozen::unique_tokens(&m["requirement_versions"]).is_ok_and(|v| !v.is_empty())
        }
        Some(scope) => validate(m).is_ok() && json!(pins) == scope["evidence"],
    }
}

/// Validate the historical envelope without reading any current TC, PBI
/// or REQ. A remap must never make an old execution structurally invalid.
pub(crate) fn validate(m: &Value) -> Result<()> {
    let scope = &m["execution_scope"];
    ensure!(
        scope.as_object().is_some_and(|fields| fields.len() == 4)
            && scope["schema"] == 1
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
