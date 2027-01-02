//! A frozen roster is a set of exact record IDs. Only legacy rosters
//! contain Vault references. Unusable entries cannot establish exclusion.
use super::*;

pub(crate) fn by_id<'a>(
    id: &str,
    lookup: impl FnOnce(&str) -> Result<&'a Document>,
) -> Result<&'a Document> {
    records::identifier(id)?;
    let case = lookup(id)?;
    ensure!(
        case.kind == "testcase" && case.id.as_deref() == Some(id),
        "Expected a unique test case ID: {id}"
    );
    Ok(case)
}

pub(crate) fn case<'a>(r: &'a Records, id: &str) -> Result<&'a Document> {
    by_id(id, |key| r.by_id(key))
}

/// Validate ID syntax and roster agreement without consulting the live Vault.
pub(super) fn frozen_cases(m: &Value) -> Result<&serde_json::Map<String, Value>> {
    let inner = m["execution_scope"]["cases"]
        .as_object()
        .context("Missing captured cases")?;
    let outer = m["cases"].as_array().context("Missing case IDs")?;
    ensure!(
        !outer.is_empty()
            && outer.len() == inner.len()
            && inner
                .keys()
                .all(|id| records::identifier(id).is_ok() && outer.contains(&json!(id))),
        "Case list differs from captured scope"
    );
    Ok(inner)
}

pub(crate) fn targets(r: &Records, run: &Document) -> Result<Vec<Document>> {
    let m = &run.metadata;
    if m.get("execution_scope").is_some() {
        return frozen_cases(m)?
            .keys()
            .map(|id| case(r, id).cloned())
            .collect();
    }
    let cases = r.targets(m.get("cases"), &["testcase"])?;
    let mut seen = BTreeSet::new();
    ensure!(
        !cases.is_empty()
            && cases
                .iter()
                .all(|d| d.id.as_deref().is_some_and(
                    |id| seen.insert(id) && case(r, id).is_ok_and(|c| c.path == d.path)
                )),
        "Expected distinct, resolvable test cases"
    );
    Ok(cases)
}

pub(in crate::traceability) struct Roster {
    named: BTreeSet<String>,
    complete: bool,
}

impl Roster {
    pub(in crate::traceability) fn read(r: &Records, run: &Document) -> Self {
        let m = &run.metadata;
        let frozen = m.get("execution_scope").is_some();
        let mut named = BTreeSet::new();
        let mut complete = match targets(r, run) {
            Ok(cases) if frozen => {
                return Self {
                    named: cases.into_iter().filter_map(|d| d.id).collect(),
                    complete: true,
                };
            }
            Ok(_) => true,
            Err(_) => false,
        };
        if let Some(inner) = m["execution_scope"]["cases"].as_object() {
            named.extend(inner.keys().cloned());
            // Without an outer roster, an independently verified set of
            // frozen TC revisions can exclude a sibling sharing the REQ.
            // Positive proof still requires both rosters via targets().
            if m.get("cases").is_none() && !inner.is_empty() {
                complete = inner.iter().all(|(id, saved)| {
                    FrozenCase::parse(saved).is_ok()
                        && case(r, id).is_ok_and(|tc| {
                            saved["sha256"] == tc.hash && saved["version"] == tc.metadata["version"]
                        })
                });
            }
        }
        let rows = m["cases"]
            .as_array()
            .map_or_else(|| std::slice::from_ref(&m["cases"]), Vec::as_slice);
        for raw in rows.iter().filter_map(Value::as_str) {
            // A deleted scope can leave a bare ID behind. In a collision
            // preserve both possible identities without granting proof.
            let id = case(r, raw).ok();
            if let Some(tc) = id {
                named.insert(tc.id.clone().unwrap());
            }
            if !frozen
                && let Ok(target) = r.resolve(raw)
                && target.kind == "testcase"
                && let Some(key) = target.id
            {
                if id.is_some_and(|tc| tc.path != target.path) {
                    complete = false;
                }
                named.insert(key);
            }
        }
        Self { named, complete }
    }

    pub(in crate::traceability) fn relevance(
        &self,
        identity: &Identity,
        id: &str,
        m: &Value,
    ) -> Result<Relevance> {
        if !self.named.contains(id) {
            let overlap = m["requirement_versions"].as_array().is_some_and(|rows| {
                rows.iter().filter_map(Value::as_str).any(|token| {
                    identity.legacy.contains(token)
                        || identity
                            .frozen
                            .as_ref()
                            .is_some_and(|c| c.requirements.contains(token))
                })
            });
            return Ok(if !self.complete && overlap {
                Relevance::Uncertain
            } else {
                Relevance::Disjoint
            });
        }
        if !self.complete {
            return Ok(Relevance::Uncertain);
        }
        if let Some(saved) = m["execution_scope"]["cases"].get(id) {
            return Ok(match &identity.frozen {
                Some(expected) => FrozenCase::parse(saved)
                    .map_or(Relevance::Uncertain, |actual| expected.compare(&actual)),
                None => Relevance::Uncertain,
            });
        }
        identity.legacy_relevance(m)
    }
}
