//! Capture is an explicit operator action. Matching reads the saved scope
//! without filling gaps from today's design or editing any historical record.
use super::*;
use anyhow::ensure;

fn case_basis(
    r: &Records,
    case: &Document,
    capture: bool,
    baseline: Option<&BTreeMap<&str, String>>,
) -> Result<Value> {
    let token = |req: &Document| -> Result<String> {
        if let Some(tokens) = baseline {
            return tokens
                .get(req.id.as_deref().context("Missing REQ id")?)
                .cloned()
                .context("Missing baseline requirement");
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
        positive_version(&req.metadata)?;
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

/// Compute the expected identity once per selected case. A frozen event
/// carries its own membership. Only legacy events use the outer case list
/// and token set for membership. Neither path examines the outcome or proof.
pub(super) struct Identity {
    frozen: Option<Value>,
    legacy: BTreeSet<String>,
}

impl Identity {
    pub(super) fn for_case(
        r: &Records,
        tc: &Document,
        usage: ProofUse,
        tokens: &BTreeMap<&str, String>,
    ) -> Result<Self> {
        let scope = scope_for(r, &tc.metadata, usage)?;
        let mut required: BTreeSet<_> = scope
            .requirements
            .iter()
            .filter_map(|req| tokens.get(req.id.as_deref()?).cloned())
            .collect();
        let frozen = case_basis(
            r,
            tc,
            false,
            (usage == ProofUse::Recorded).then_some(tokens),
        )
        .ok()
        .filter(|basis| {
            (scope.requirements.is_empty() || !required.is_empty())
                && required.iter().all(|token| {
                    basis["requirements"]
                        .as_array()
                        .is_some_and(|values| values.contains(&json!(token)))
                })
        });
        if tc.metadata.get("requirements").is_none()
            || usage == ProofUse::Current
                && !tc.metadata["version"].is_null()
                && !scope.criteria.is_empty()
        {
            required.clear();
        }
        Ok(Self {
            frozen,
            legacy: required,
        })
    }
    pub(super) fn matches(&self, id: &str, m: &Value) -> bool {
        if let Some(scope) = m.get("execution_scope") {
            return self
                .frozen
                .as_ref()
                .is_some_and(|basis| scope["cases"][id] == *basis);
        }
        !self.legacy.is_empty()
            && m["requirement_versions"]
                .as_array()
                .is_some_and(|versions| {
                    self.legacy
                        .iter()
                        .all(|token| versions.contains(&json!(token)))
                })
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
        positive_version(case)?;
        ensure!(digest(case).is_some(), "Missing TC hash");
        let criteria = case["criteria"]
            .as_object()
            .context("Missing criterion scope")?;
        let mut mapped = BTreeSet::new();
        for (key, ac) in criteria {
            positive_version(ac)?;
            ensure!(
                key.split_once('#')
                    .is_some_and(|(id, label)| records::identifier(id).is_ok()
                        && label.strip_prefix("AC-").is_some_and(
                            |n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                        ))
                    && digest(ac).is_some()
                    && ac["basis_sha256"]
                        .as_str()
                        .is_some_and(resolver::valid_digest),
                "Invalid captured AC {key}"
            );
            let reqs = ac["requirements"]
                .as_array()
                .context("Missing AC mapping")?;
            ensure!(
                reqs.len() == 1 && ac["issue_sha256"].is_null()
                    || reqs.is_empty()
                        && ac["issue_sha256"]
                            .as_str()
                            .is_some_and(resolver::valid_digest),
                "Invalid captured origin {key}"
            );
            for req in reqs {
                mapped.insert(req.as_str().context("Invalid REQ token")?);
            }
        }
        let reqs = case["requirements"]
            .as_array()
            .context("Missing requirement scope")?;
        ensure!(
            if criteria.is_empty() {
                !reqs.is_empty()
            } else {
                json!(mapped) == case["requirements"]
            },
            "Captured requirements disagree with AC mappings"
        );
        for req in reqs {
            let token = req.as_str().context("Invalid token")?;
            let (id, rest) = token.split_once('@').context("Missing REQ version")?;
            records::identifier(id)?;
            ensure!(
                rest.split_once(':').is_some_and(
                    |(v, h)| v.parse::<u64>().is_ok_and(|n| n > 0) && resolver::valid_digest(h)
                ),
                "Invalid REQ fingerprint"
            );
            versions.insert(token);
        }
    }
    ensure!(
        json!(versions) == m["requirement_versions"],
        "Requirement versions disagree with execution scope"
    );
    Ok(())
}
