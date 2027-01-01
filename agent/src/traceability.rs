pub(crate) mod adoption;
pub(crate) mod execution;
mod resolver;
pub(crate) mod retired;
use crate::{
    records::{self, Records, fingerprint, positive_version, truth},
    workspace::Document,
};
use anyhow::{Context, Result};
use chrono::{DateTime, FixedOffset};
pub use resolver::{LinkError, Pin, Relation, Step, lineage};
pub(crate) use resolver::{
    View, digest, inspect_edges, lineage_from, provenance, recorded_paths, reference, relations,
    source_paths, validate_locator,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn declared_criteria(body: &str) -> BTreeSet<String> {
    declarations(body).into_iter().map(|(id, _)| id).collect()
}

pub(crate) fn declarations(body: &str) -> Vec<(String, String)> {
    located_declarations(body)
        .into_iter()
        .map(|d| (d.id, d.text))
        .collect()
}

pub(crate) struct Declaration {
    pub id: String,
    pub text: String,
    /// One-based, before Markdown comments and literal examples are skipped.
    pub body_line: usize,
}

pub(crate) fn located_declarations(body: &str) -> Vec<Declaration> {
    static DECLARATION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?mx)^[\t\x20]*(?: (?:[-*+]|[0-9]+[.)])[\t\x20]+ )?(?:\*\*|__)?(AC-[0-9]+)(?:\*\*|__)?[\t\x20]*[:：]
            | ^[\t\x20]*\|[\t\x20]*(?:\*\*|__)?(AC-[0-9]+)(?:\*\*|__)?[\t\x20]*\|
            | ^[\t\x20]*\#{1,6}[\t\x20]+(?:\*\*|__)?(AC-[0-9]+)(?:\*\*|__)?(?:[\t\x20：:]|$)").unwrap()
    });
    let prose = crate::markdown::Prose::new(body);
    let text = prose.text();
    let mut literals = crate::markdown::literal_ranges(text).peekable();
    let newlines = body.match_indices('\n').map(|(i, _)| i).collect::<Vec<_>>();
    DECLARATION
        .captures_iter(text)
        .filter_map(|c| {
            let id = c.iter().skip(1).flatten().next()?;
            while literals.peek().is_some_and(|r| r.end <= id.start()) {
                literals.next();
            }
            let offset = prose.source_range(id.start()..id.start() + 1)?.start;
            (!literals.peek().is_some_and(|r| r.contains(&id.start()))).then(|| Declaration {
                id: id.as_str().to_owned(),
                body_line: newlines.partition_point(|n| *n < offset) + 1,
                text: text[c.get(0).unwrap().start()..]
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned(),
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
/// One mapping per AC, stored by the owner. No fallback to a multi-REQ union.
pub(crate) fn criterion_requirements(r: &Records, p: &Document, ac: &str) -> Result<Vec<Document>> {
    let id = p.id.as_deref().context("Missing PBI id")?;
    let satisfied = Relation::Satisfies.targets(r, p)?;
    let mut unique = BTreeSet::new();
    for raw in p.metadata["satisfies"].as_array().into_iter().flatten() {
        let (req, _) = resolver::resolve(
            r,
            p,
            Relation::Satisfies,
            raw.as_str().context("Invalid satisfied requirement")?,
        )?;
        anyhow::ensure!(
            unique.insert(&req.path),
            "Ambiguous or duplicate satisfies target {}",
            req.path
        );
    }
    let mut map = BTreeMap::new();
    if let Some(raw) = p.metadata.get("ac_requirements") {
        for row in raw.as_array().context("ac_requirements must be a list")? {
            let (label, req) = row
                .as_str()
                .and_then(|s| s.split_once('='))
                .context("Use AC-01=REQ-ID in ac_requirements")?;
            resolver::criterion(r, Some(&format!("{id}#{label}")), true)?;
            let target = r.by_id(req)?;
            anyhow::ensure!(
                satisfied.iter().any(|s| s.path == target.path)
                    && map.insert(label, target).is_none(),
                "Duplicate or unsatisfied ac_requirements entry {id}#{label}={req}"
            );
        }
    }
    if let Some(req) = map.get(ac) {
        return Ok(vec![(*req).clone()]);
    }
    if satisfied.len() == 1 {
        return Ok(satisfied);
    }
    if satisfied.is_empty()
        && p.metadata["work_type"] == "bug"
        && matches!(Relation::Origins.targets(r,p)?.as_slice(),[issue] if issue.kind=="issue")
    {
        resolver::resolve(
            r,
            p,
            Relation::Origins,
            p.metadata["origins"][0]
                .as_str()
                .context("Invalid issue origin")?,
        )?;
        return Ok(vec![]);
    }
    anyhow::bail!(
        "Unresolved {id}#{ac}: supply ac_requirements for multiple requirements; origins alone only qualify for issue-only bugs"
    )
}

/// An author or executor must be able to verify the immediate basis
/// recorded by the owner. Reading the target today cannot supply its pin.
pub(crate) fn verify_basis(r: &Records, p: &Document, ac: &str) -> Result<()> {
    let mut targets = criterion_requirements(r, p, ac)?;
    if targets.is_empty() {
        targets = Relation::Origins.targets(r, p)?;
    }
    for target in targets {
        anyhow::ensure!(
            resolver::pin(p, &target)? == Pin::Current,
            "Review {}#{ac}: missing or stale {} pin",
            p.path,
            target.path
        );
    }
    Ok(())
}

pub(crate) struct CaseScope {
    pub criteria: BTreeSet<(String, String)>,
    pub requirements: Vec<Document>,
}
pub(crate) fn case_scope(r: &Records, m: &Value) -> Result<CaseScope> {
    scope_for(r, m, ProofUse::Current)
}

pub(crate) fn scope_for(r: &Records, m: &Value, usage: ProofUse) -> Result<CaseScope> {
    let mut criteria = BTreeSet::new();
    let explicit = r.targets(m.get("requirements"), &["requirement"])?;
    let mut provided = BTreeSet::new();
    let mut required = BTreeSet::new();
    for (target, reference) in explicit
        .iter()
        .zip(m["requirements"].as_array().into_iter().flatten())
    {
        let locator =
            resolver::validate_locator(target, reference.as_str().context("Invalid requirement")?)?;
        provided.insert((target.path.clone(), locator));
    }
    let mut selected = BTreeMap::new();
    let mut historical = BTreeSet::new();
    if let Some(raw) = m.get("covers_ac") {
        for entry in raw.as_array().context("covers_ac must be a list")? {
            let (p, ac) = resolver::criterion(r, entry.as_str(), true)?;
            anyhow::ensure!(
                criteria.insert((p.id.clone().unwrap(), ac.into())),
                "Duplicate covers_ac {entry}"
            );
            // Before criterion mappings existed, accepted cases recorded two
            // independent facts: the label tested and the explicit REQ list.
            // Never attribute a particular REQ to that label.
            if usage == ProofUse::Recorded
                && p.metadata["delivery_status"] == "done"
                && p.metadata.get("ac_requirements").is_none()
                && p.metadata["satisfies"]
                    .as_array()
                    .is_some_and(|v| v.len() > 1)
                && !explicit.is_empty()
            {
                let satisfied = scoped_refs(r, p, Relation::Satisfies)?;
                anyhow::ensure!(
                    satisfied.iter().any(|key| provided.contains(key)),
                    "Legacy test scope outside owner"
                );
                historical.extend(satisfied);
                continue;
            }
            for req in criterion_requirements(r, p, ac)? {
                for raw in p.metadata["satisfies"].as_array().into_iter().flatten() {
                    let (target, locator) = resolver::resolve(
                        r,
                        p,
                        Relation::Satisfies,
                        raw.as_str().context("Invalid requirement")?,
                    )?;
                    if target.path == req.path {
                        required.insert((target.path.clone(), locator));
                    }
                }
                selected.insert(req.path.clone(), req);
            }
        }
    }
    if criteria.is_empty() {
        return Ok(CaseScope {
            criteria,
            requirements: explicit,
        });
    }
    if !historical.is_empty() {
        anyhow::ensure!(
            provided.len() == explicit.len()
                && required.is_subset(&provided)
                && provided
                    .iter()
                    .all(|k| historical.contains(k) || required.contains(k)),
            "Inconsistent historical explicit test scope"
        );
        return Ok(CaseScope {
            criteria,
            requirements: explicit,
        });
    }
    if m.get("requirements").is_some() {
        anyhow::ensure!(
            explicit.len() == provided.len() && provided == required,
            "TC.requirements conflicts with covers_ac mapping {criteria:?}. Review the case against the mapped requirement before migration."
        );
    }
    Ok(CaseScope {
        criteria,
        requirements: selected.into_values().collect(),
    })
}

/// Only a positively identified sibling of an exact mapped AC can be
/// excluded from owner expansion. Direct citations always stay in scope.
pub(crate) fn sibling_requirements(r: &Records, d: &Document) -> Result<BTreeSet<String>> {
    if d.kind != "testcase" {
        return Ok(BTreeSet::new());
    }
    let scope = case_scope(r, &d.metadata)?;
    let mut siblings = BTreeSet::new();
    for (id, _) in scope.criteria {
        let p = r.by_id(&id)?;
        for req in Relation::Satisfies.targets(r, p)? {
            if !scope.requirements.iter().any(|s| s.path == req.path)
                && !recorded_paths(&d.metadata).any(|path| path == req.path)
            {
                siblings.insert(req.path);
            }
        }
    }
    Ok(siblings)
}

/// Only an unselected owner → requirement edge can be pruned. A separate
/// design, decision or direct citation remains an independent impact path.
pub(crate) fn excluded_edges(
    r: &Records,
    d: &Document,
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let mut edges = BTreeMap::new();
    if d.kind == "testcase" {
        let siblings = sibling_requirements(r, d)?;
        if !siblings.is_empty() {
            for (owner, _) in case_criteria(r, d)? {
                let p = r.by_id(&owner)?;
                let excluded = Relation::Satisfies
                    .targets(r, p)?
                    .into_iter()
                    .map(|req| req.path)
                    .filter(|path| siblings.contains(path))
                    .collect();
                edges.insert(p.path.clone(), excluded);
            }
        }
    }
    Ok(edges)
}
pub(crate) fn skip_impact(r: &Records, root: &str, via: &str, to: &str) -> bool {
    let (Ok(source), Ok(owner), Ok(consumer)) = (r.by_id(root), r.by_id(via), r.by_id(to)) else {
        return false;
    };
    adoption::adopted(r, consumer, owner)
        || excluded_edges(r, consumer).is_ok_and(|edges| {
            edges
                .get(&owner.path)
                .is_some_and(|paths| paths.contains(&source.path))
        })
}

pub(crate) fn metadata_criteria(r: &Records, m: &Value) -> Result<BTreeSet<(String, String)>> {
    Ok(case_scope(r, m)?.criteria)
}
pub(crate) fn requires_case(work: &str) -> bool {
    matches!(work, "feature" | "migration" | "bug")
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
    fn collect(records: &Records, target: Option<&Document>, usage: ProofUse) -> Self {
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
                let mut visible = case.metadata.clone();
                if let Some(entries) = visible["covers_ac"].as_array_mut() {
                    entries
                        .retain(|entry| resolver::criterion(records, entry.as_str(), true).is_ok());
                }
                let scope = scope_for(records, &visible, usage);
                let id = case.id.as_ref().context("Missing TC ID")?;
                records.by_id(id)?;
                for entry in raw.as_array().context("covers_ac must be a list")? {
                    match resolver::criterion(records, entry.as_str(), true).and_then(|(p, ac)| {
                        if let Err(e) = &scope {
                            anyhow::bail!("{e}");
                        }
                        Ok((p.id.clone().unwrap(), ac.to_owned()))
                    }) {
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
                match check_legacy_case(records, pbi, ac, tc, usage) {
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
    facts_for(records, pbi, ProofUse::Current)
}
pub(crate) fn facts_for(records: &Records, pbi: &Document, usage: ProofUse) -> Result<Acceptance> {
    let id = pbi.id.as_ref().context("Missing PBI ID")?;
    let mut facts = AcceptanceFacts::collect(records, Some(pbi), usage);

    Ok(Acceptance {
        errors: facts.diagnostics.into_iter().map(|e| e.message).collect(),
        designs: facts.designs.remove(id).unwrap_or_default(),
        explicit: facts.explicit.remove(id).unwrap_or_default(),
    })
}

/// Bind a newly accepted scoped decision to the version the operator saw.
/// Existing draft pins must still match. Never refresh them implicitly.
pub(crate) fn freeze_decision(r: &Records, d: &mut Document) -> Result<bool> {
    if d.metadata["workflow_status"] != "accepted" {
        return Ok(false);
    }
    let mut pins = BTreeMap::new();
    for rel in [Relation::Affected, Relation::DecisionEvidence] {
        for raw in d.metadata[rel.field()].as_array().into_iter().flatten() {
            let (target, _) = resolver::resolve(r, d, rel, raw.as_str().context("Invalid scope")?)?;
            match resolver::pin(d, target)? {
                Pin::Current => (),
                Pin::Stale(_) => {
                    anyhow::bail!("Reassess the changed decision source at {}", target.path)
                }
                Pin::Absent => {
                    pins.insert(target.path.clone(), target.hash.clone());
                }
            }
        }
    }
    if pins.is_empty() {
        return Ok(false);
    }
    {
        let rows = d
            .metadata
            .as_object_mut()
            .context("Expected decision")?
            .entry("sources")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .context("Expected source pins")?;
        rows.extend(
            pins.into_iter()
                .map(|(path, sha)| json!({"resource":path,"sha256":sha})),
        );
    }
    Ok(true)
}

pub(crate) fn scoped_refs<'a>(
    r: &'a Records,
    d: &'a Document,
    relation: Relation,
) -> Result<BTreeSet<(String, Option<&'a str>)>> {
    scope_links(r, d, relation, false)
}
pub(crate) fn scope_links<'a>(
    r: &'a Records,
    d: &'a Document,
    relation: Relation,
    recorded: bool,
) -> Result<BTreeSet<(String, Option<&'a str>)>> {
    let mut seen = BTreeSet::new();
    d.metadata[relation.field()]
        .as_array()
        .context("Missing references")?
        .iter()
        .map(|v| {
            let raw = v.as_str().context("Invalid reference")?;
            let (target, anchor, _) = resolver::resolved_edge(r, d, relation, raw, recorded)?;
            // Historical navigation can describe an unverified decision. Only
            // an exact acceptance-time match can support a new action.
            if !recorded
                && d.kind == "decision"
                && matches!(relation, Relation::Affected | Relation::DecisionEvidence)
            {
                anyhow::ensure!(
                    adoption::input_pin(r, d, relation, target)? == Pin::Current,
                    "Reassess {}. Missing or changed decision input at {}",
                    d.path,
                    target.path
                );
            }
            if relation == Relation::Affected {
                anyhow::ensure!(
                    target.id != d.id
                        && seen.insert((&target.path, anchor))
                        && execution::actual_record(target),
                    "Expected distinct actual affected records"
                );
            }
            Ok((target.path.clone(), anchor))
        })
        .collect()
}
fn check_legacy_case(
    records: &Records,
    pbi: &Document,
    ac: &str,
    tc: &str,
    usage: ProofUse,
) -> Result<()> {
    let case = records.by_id(tc)?;
    anyhow::ensure!(case.kind == "testcase", "AC must map to a test case");
    if case.metadata.get(Relation::CoversAc.field()).is_some() {
        anyhow::ensure!(
            scope_for(records, &case.metadata, usage)?
                .criteria
                .contains(&(pbi.id.clone().context("Missing PBI ID")?, ac.to_owned())),
            "Legacy mapping conflicts with TC covers_ac"
        );
    }
    if !scope_for(records, &case.metadata, usage)?
        .criteria
        .is_empty()
    {
        return Ok(());
    }
    let reqs = if pbi.metadata.get("ac_requirements").is_some() {
        criterion_requirements(records, pbi, ac)?
    } else {
        Relation::Satisfies.targets(records, pbi)?
    };
    if !reqs.is_empty() && usage != ProofUse::Recorded {
        let tested = scoped_refs(records, case, Relation::Requirements)?;
        anyhow::ensure!(
            scoped_refs(records, pbi, Relation::Satisfies)?
                .intersection(&tested)
                .any(|(path, _)| reqs.iter().any(|r| r.path == *path)),
            "Legacy case tests a different requirement or anchor"
        );
        return Ok(());
    }
    let tested = Relation::Requirements.targets(records, case)?;
    anyhow::ensure!(
        reqs.is_empty() || reqs.iter().any(|r| tested.iter().any(|t| t.path == r.path)),
        "Legacy case tests a different requirement"
    );
    Ok(())
}

/// Recorded validation can read historical explicit requirement proof.
/// Only current checks can authorize a new outcome or award coverage.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProofUse<'a> {
    Recorded,
    Candidate(&'a Value, Option<DateTime<FixedOffset>>),
    Current,
}

pub fn latest_results(
    records: &Records,
    cases: &[Document],
    requirements: &[Document],
) -> Result<BTreeMap<String, Document>> {
    results_for(
        records,
        cases,
        requirements,
        records.execution_inventory(),
        ProofUse::Current,
        None,
    )
}
pub fn latest_results_from(
    records: &Records,
    cases: &[Document],
    requirements: &[Document],
    runs: &[Document],
) -> Result<BTreeMap<String, Document>> {
    results_for(
        records,
        cases,
        requirements,
        records.execution_claims_from(runs),
        ProofUse::Current,
        None,
    )
}

pub(crate) fn results_for<'a>(
    records: &Records,
    cases: &[Document],
    requirements: &[Document],
    runs: impl IntoIterator<Item = &'a Document>,
    usage: ProofUse,
    baseline: Option<&str>,
) -> Result<BTreeMap<String, Document>> {
    let mut tokens = BTreeMap::new();
    for req in requirements {
        positive_version(&req.metadata)?;
        tokens.insert(req.id.as_deref().unwrap(), fingerprint(req)?);
    }
    let mut needed = BTreeMap::new();
    for case in cases {
        needed.insert(
            case.id.as_deref().unwrap(),
            execution::Identity::for_case(records, case, usage, &tokens, baseline)?,
        );
    }
    // Missing timestamps cannot safely be ordered before a pass. For
    // equal times a failure or unusable envelope wins regardless of order.
    let mut undated = BTreeSet::new();
    type Rank = (DateTime<FixedOffset>, bool, bool);
    let mut latest: BTreeMap<String, (Rank, Document)> = BTreeMap::new();
    for d in runs {
        let m = &d.metadata;
        if !records::execution_claim(m) || m["simulation"] == true {
            continue;
        }
        if let ProofUse::Candidate(candidate, cutoff) = usage {
            if cutoff.is_some_and(|limit| execution::time(m).is_some_and(|t| t > limit)) {
                continue;
            }
            // Only a valid, frozen observation can establish disjoint builds.
            // Keep missing, contradictory and malformed claims in the ranking.
            if let Some(build) = m["execution_scope"]["build"].as_str()
                && candidate["candidate_build"] != build
                && !candidate["candidate_manifest"]
                    .as_array()
                    .is_some_and(|rows| rows.contains(&json!(build)))
                && execution::valid_proof(records, d, usage)
            {
                continue;
            }
        }
        let roster = execution::membership::Roster::read(records, d);
        let mut proof = None;
        for case in cases {
            let id = case.id.as_deref().unwrap();
            let uncertain = match roster.relevance(&needed[id], id, m)? {
                execution::Relevance::Disjoint => continue,
                execution::Relevance::Exact => false,
                execution::Relevance::Uncertain => true,
            };
            let Some(when) = execution::time(m) else {
                undated.insert(id.to_owned());
                continue;
            };
            let unusable = uncertain
                || !*proof.get_or_insert_with(|| execution::valid_proof(records, d, usage));
            let rank = (when, unusable, m["result"] != "passed");
            if latest.get(id).is_none_or(|(previous, _)| rank >= *previous) {
                latest.insert(id.into(), (rank, d.clone()));
            }
        }
    }
    latest.retain(|id, ((_, unusable, _), _)| !*unusable && !undated.contains(id));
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
        let targets = match relation.targets(records, d) {
            Err(_) if d.kind == "testcase" && d.metadata.get("covers_ac").is_some() => continue,
            other => other?,
        };
        if targets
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
        mut diagnostics,
        ..
    } = AcceptanceFacts::collect(records, None, ProofUse::Current);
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
        let mut scope = BTreeMap::new();
        for ac in declared_criteria(&pbi.body) {
            map.entry(ac.clone()).or_default();
            match criterion_requirements(records, pbi, &ac) {
                Ok(reqs) => {
                    scope.insert(
                        ac,
                        reqs.into_iter().filter_map(|d| d.id).collect::<Vec<_>>(),
                    );
                }
                Err(e)
                    if required
                        || pbi.metadata["ac_requirements"]
                            .as_array()
                            .is_some_and(|v| !v.is_empty()) =>
                {
                    diagnostics.push(MappingError {
                        path: pbi.path.clone(),
                        entry: Some(json!(ac)),
                        message: e.to_string(),
                    });
                }
                _ => {}
            }
        }
        policy.get_mut(id).unwrap()["ac_requirements"] = json!(scope);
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
        let history = crate::delivery::history(records, req);
        if coverage.releases.is_empty() && history.is_empty() {
            gaps.push("Not released".into());
        } else if coverage.releases.is_empty() {
            gaps.push(
                "No release matches current results. See pm delivery for recorded history.".into(),
            );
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
            if run.metadata.get("execution_scope").is_some()
                && Relation::Cases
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
                let map: BTreeMap<_, _> = map
                    .iter()
                    .filter(|(ac, _)| {
                        criterion_requirements(records, pbi, ac)
                            .is_ok_and(|reqs| reqs.iter().any(|r| r.id == req.id))
                    })
                    .collect();
                for (ac, cases) in &map {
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
        rows.push(json!({"requirement":req.id,"pbis":ids(&coverage.pbis),"cases":ids(&coverage.cases),"passed_runs":ids(&coverage.runs),"current_pinned_passed_runs":current_runs,"design_freshness":freshness,"releases":ids(&coverage.releases),"historical_releases":history,"acceptance_criteria":by_item,"missing_cases":coverage.missing,"gaps":gaps}));
    }
    if designs.values().any(|ac| !ac.is_empty()) || !diagnostics.is_empty() {
        body.push_str("\n## Acceptance criterion design coverage\n");
        body.push_str("\nAC mappings show structural links only. Review each flow against its REQ, including unchanged values and prohibited side effects. Product cases derive requirements from covers_ac and ac_requirements. Issue-only bugs confer no REQ coverage. All work needs acceptance and DoD evidence at completion.\n");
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

/// Structural diagnostics never grant approval, adoption or execution credit.
pub fn trace(r: &Records, id: &str) -> Result<Value> {
    let root = r.by_id(id)?;
    let index = crate::freshness::Inventory::scan(r);
    let issues = index.upstream(root);
    let applicability = match root.kind.as_str() {
        "test_run" if !execution::valid_proof(r, root, ProofUse::Current) => {
            Some("Invalid current execution proof".to_owned())
        }
        "uat" | "release" | "benefit" => crate::delivery::applicability(r, root)
            .err()
            .map(|e| format!("{e:#}")),
        _ => required_edges(r, root).err().map(|e| format!("{e:#}")),
    };
    let mut pending = !issues.is_empty() || applicability.is_some();
    let mut direct = vec![];
    let mut derived = vec![];
    let mut retired = vec![];
    for edge in resolver::recorded_lineage(r, root)? {
        if edge.retired {
            pending = true;
            retired.push(format!(
                "{}: {} {}#{}",
                edge.consumer.path,
                edge.relation.field(),
                edge.target.path,
                edge.locator.unwrap_or_default()
            ));
        }
        let state = match edge.pin {
            Pin::Absent => "unpinned",
            Pin::Current => "current",
            Pin::Stale(_) => "stale",
        };
        pending |= edge.pin != Pin::Current || edge.claim_verified == Some(false);
        let t = edge.target;
        let mut row = json!({"retired":edge.retired,"consumer":edge.consumer.id,"relation":edge.relation.field(),"id":t.id,"type":t.kind,"path":t.path,"locator":edge.locator,"version":t.metadata["version"],"current_sha256":t.hash,"pin":state,"recorded":if let Pin::Stale(h)=edge.pin{Some(h)}else{None},"claim_verified":edge.claim_verified});
        if edge.relation == Relation::Affected
            && edge.pin == Pin::Current
            && let Pin::Stale(approved) = resolver::pin(edge.consumer, t)?
        {
            row["approved_predecessor_sha256"] = json!(approved);
        }
        if edge.derived {
            derived.push(row)
        } else {
            direct.push(row)
        }
    }
    let decisions = &root.metadata["pending_decisions"];
    let blockers = crate::clarification::blockers_in(
        r,
        &root.path,
        Some(&r.workspace.read(&root.path)?),
        &[],
    )?;
    pending |= truth(decisions) || !blockers.is_empty();
    let mut out = json!({"id":id,"direct":direct,"derived":derived,"pending_decisions":decisions,"applicability_issue":applicability,"blockers":blockers,"issues":issues,"delivery_scope":root.metadata["delivery_scope"],"execution_scope":root.metadata["execution_scope"],"status":if pending{"review_required"}else{"structural_only"}});
    let claims = crate::claims::report(&r.workspace, &root.path, &root.hash, 1, usize::MAX);
    if matches!(
        claims["state"].as_str(),
        Some("review_required" | "unavailable")
    ) {
        out["status"] = json!("review_required");
    }
    out["claim_store"] = claims;
    if !retired.is_empty() {
        out["unresolved_locator"] = json!(retired.join(", "));
    }
    Ok(out)
}

// Direct evidence is a range in the consumer's own current source inventory.
// This is a structural check. Only reviewed units can pass support downstream.
fn direct_original(r: &Records, d: &Document) -> Result<bool> {
    let m = &d.metadata;
    let pinned = |path: &str, sha: &str| {
        m["sources"].as_array().is_some_and(|a| {
            a.iter()
                .any(|s| s["resource"] == path && s["sha256"] == sha)
        })
    };
    let mut found = false;
    for row in m["evidence_ranges"].as_array().into_iter().flatten() {
        let path = row["path"].as_str().context("Missing evidence path")?;
        if !crate::claims::primary(path) && !path.starts_with("01_Sources/Extracted/")
            || path.starts_with("07_Decisions/")
            || path.starts_with("01_Sources/Assets/CLARIFICATION-")
        {
            continue;
        }
        let sha = row["sha256"].as_str().context("Missing evidence digest")?;
        let text = r.workspace.read(path)?;
        anyhow::ensure!(
            path != d.path && pinned(path, sha) && crate::workspace::hash(text.as_bytes()) == sha,
            "Missing or stale original {path}"
        );
        if let Some(origin) = crate::source_navigation::passages(&r.workspace, path, sha)? {
            anyhow::ensure!(
                pinned(&origin.asset, &origin.digest),
                "Missing archived original {}",
                origin.asset
            );
            crate::source_navigation::require_passage(&origin.lines, row)?;
        }
        // A draft review checks the interpretation. Formal promotion of
        // imported material also needs current source review.
        if m["doc_status"] == "approved" && path.starts_with("01_Sources/") {
            let source = if let Some(id) = path
                .strip_prefix("01_Sources/Extracted/")
                .and_then(|v| v.strip_suffix(".md"))
            {
                r.by_id(id)?
            } else {
                let mut sources = r.active.iter().filter(|d| {
                    d.kind == "source" && d.metadata["asset"] == path && d.metadata["sha256"] == sha
                });
                let src = sources.next().context("Unregistered original")?;
                anyhow::ensure!(sources.next().is_none(), "Ambiguous original {path}");
                src
            };
            anyhow::ensure!(
                crate::reviews::summary(r, source).verified,
                "Source review required at {}",
                source.path
            );
        }
        let a = row["start_line"].as_u64().context("Missing start")? as usize;
        let b = row["end_line"].as_u64().context("Missing end")? as usize;
        anyhow::ensure!(
            a > 0
                && a <= b
                && b <= text.lines().count()
                && text
                    .lines()
                    .skip(a - 1)
                    .take(b - a + 1)
                    .any(|l| !l.trim().is_empty()),
            "Invalid evidence range {path}"
        );
        found = true;
    }
    Ok(found)
}

/// A derived product statement may rely on a pinned, fully reviewed branch.
/// Empty or unreviewed branches never acquire authority from a sibling.
pub(crate) fn evidence_links<'a>(r: &Records, d: &'a Document) -> Result<&'a [Value]> {
    let links = records::evidence_links(&d.metadata)?;
    if !matches!(d.kind.as_str(), "brd" | "prd" | "requirement")
        || !links.is_empty()
        || direct_original(r, d)?
    {
        return Ok(links);
    }
    let mut claims = 0;
    let edges = lineage_from(r, d)?;
    for node in std::iter::once(d).chain(edges.iter().map(|e| e.target)) {
        match node.kind.as_str() {
            "requirement" | "prd" => anyhow::ensure!(
                truth(&node.metadata["parents"]),
                "Missing upstream parent for {}",
                node.path
            ),
            "brd" if !truth(&node.metadata["evidence"]) => {
                anyhow::ensure!(
                    node.path != d.path
                        && direct_original(r, node)?
                        && crate::claims::reviewed_original(&r.workspace, node),
                    "Missing verified original evidence at {}",
                    node.path
                );
                claims += 1;
            }
            _ => {}
        }
    }
    for e in edges {
        anyhow::ensure!(
            e.pin == Pin::Current && e.target.path != d.path,
            "Review {}.{} → {} at {}",
            e.consumer.path,
            e.relation.field(),
            e.target.path,
            e.target.hash
        );
        if e.relation == Relation::Parents {
            positive_version(&e.target.metadata)?;
        }
        if let Some(verified) = e.claim_verified {
            anyhow::ensure!(verified, "Unverified claim {}", e.consumer.path);
            claims += 1;
        }
    }
    anyhow::ensure!(claims > 0, "Missing verified original evidence");
    Ok(&[])
}

/// Derive only a unique product parent. Keep it out of stored PBI citations.
pub(crate) fn product_parents(r: &Records, d: &Document) -> Result<Vec<Document>> {
    let explicit = Relation::Parents.targets(r, d)?;
    if d.kind != "pbi"
        || !matches!(
            d.metadata["work_type"].as_str(),
            Some("feature" | "migration")
        )
    {
        return Ok(explicit);
    }
    let mut parents = BTreeMap::new();
    for req in Relation::Satisfies.targets(r, d)? {
        let linked = Relation::Parents.targets(r, &req)?;
        if linked.is_empty() {
            continue;
        }
        for parent in linked {
            parents.insert(parent.path.clone(), parent);
        }
    }
    if !explicit.is_empty() {
        anyhow::ensure!(
            parents.is_empty()
                || parents.keys().collect::<BTreeSet<_>>()
                    == explicit.iter().map(|p| &p.path).collect(),
            "PBI parents disagree with satisfied requirements"
        );
        return Ok(explicit);
    }
    anyhow::ensure!(
        parents.len() <= 1,
        "Ambiguous product parent. Specify exact parents."
    );
    Ok(parents.into_values().collect())
}

/// Required product scope must be present before a review can grant support.
fn required_edges(r: &Records, d: &Document) -> Result<()> {
    match d.kind.as_str() {
        "prd" | "requirement" => {
            anyhow::ensure!(
                !Relation::Parents.targets(r, d)?.is_empty(),
                "Missing upstream {} parent",
                Relation::Parents.expected(d)[0]
            );
            evidence_links(r, d).context(
                "EVIDENCE_REQUIRED: cite an original range or an exact verified parent chain",
            )?;
        }
        "pbi" => {
            product_parents(r, d)?;
            let relation = match d.metadata["work_type"].as_str() {
                Some("feature" | "migration") => Relation::Satisfies,
                Some("bug" | "enabler" | "spike") => Relation::Origins,
                _ => anyhow::bail!("Expected a PBI work_type"),
            };
            anyhow::ensure!(
                !relation.targets(r, d)?.is_empty(),
                "Missing PBI {}",
                relation.field()
            );
        }
        _ => (),
    }
    Ok(())
}

/// Check the proposed consumer only. A replacement upstream must still publish
/// when it changes the meaning of already-pinned downstream work.
pub(crate) fn check_draft(
    r: &Records,
    d: &Document,
    output: &str,
    citations: &[Value],
) -> Result<()> {
    use Relation::*;
    if !matches!(
        d.kind.as_str(),
        "prd"
            | "decision"
            | "requirement"
            | "pbi"
            | "testcase"
            | "plan"
            | "delivery_plan"
            | "brd"
            | "design"
            | "system_analysis"
            | "contract"
            | "glossary"
    ) {
        return Ok(());
    }
    required_edges(r, d)?;
    // A declared EVD is always a direct pin. Only original bytes may
    // already be pinned through another reviewed source in this packet.
    let indirect = std::cell::LazyCell::new(|| {
        crate::grounding::Packet::from_candidate(
            &r.workspace,
            &json!({"path":d.path,"citations":citations}),
            output.into(),
        )
    });
    let index = crate::freshness::Inventory::for_submission(r, d);
    for step in lineage_from(r, d)
        .map_err(|err| anyhow::anyhow!("Recheck the original sources for {}: {err:#}", d.path))?
    {
        let t = step.target;
        if step.derived
            && step.relation == Affected
            && t.path == d.path
            && adoption::adopted(r, step.consumer, t)
        {
            continue;
        }
        anyhow::ensure!(
            t.path != d.path && !matches!(step.pin, Pin::Stale(_)),
            "Source hash mismatch. Recheck the original sources for {}.{} → {} at {}",
            step.consumer.path,
            step.relation.field(),
            t.path,
            t.hash
        );
        if step.derived {
            continue;
        }
        if step.relation == Evidence {
            anyhow::ensure!(
                step.pin == Pin::Current,
                "Pin the current EVD at {}",
                t.path
            );
            for (path, sha) in crate::source_navigation::evidence_originals(r, t, citations)? {
                if !citations
                    .iter()
                    .any(|c| c["path"] == path && c["sha256"] == sha)
                {
                    let packet = indirect.as_ref().map_err(|e| anyhow::anyhow!("{e:#}"))?;
                    anyhow::ensure!(
                        packet.pins().any(|(p, h)| p == &path && h == &sha),
                        "Pin the original evidence for {} at {path} ({sha})",
                        t.path
                    );
                }
            }
        }
        if matches!(
            step.relation,
            Satisfies | Origins | DependsOn | Basis | CoversAc | Items | Evidence
        ) || step.relation == Parents
            && matches!(
                d.kind.as_str(),
                "prd" | "requirement" | "plan" | "delivery_plan"
            )
        {
            anyhow::ensure!(
                step.pin == Pin::Current,
                "Pin {}.{} → {} {} at {}",
                d.path,
                step.relation.field(),
                t.kind,
                t.path,
                t.hash
            );
            anyhow::ensure!(
                index
                    .upstream(if step.relation == CoversAc { d } else { t })
                    .is_empty(),
                "Source changed. Recheck the original sources and review stale dependencies of {} before {}",
                t.path,
                d.path
            );
        }
    }
    Ok(())
}

/// Preserve conservative discovery for legacy records without typed scope.
pub(crate) fn declares_scope(d: &Document) -> bool {
    relations(&d.kind, View::Lineage).any(|rel| d.metadata.get(rel.field()).is_some())
}

/// Read-only input to case design. The runtime derives both pins from the
/// current unique ID, never from a model-supplied hash or a test case.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct CoverageTarget {
    pub id: String,
    pub path: String,
    sha256: String,
}

impl CoverageTarget {
    pub(crate) fn bind(records: &Records, id: String) -> Result<Self> {
        let d = records.by_id(&id)?;
        anyhow::ensure!(d.kind == "pbi", "Expected a PBI coverage target: {id}");
        let work = d.metadata["work_type"].as_str().unwrap_or("");
        anyhow::ensure!(
            matches!(work, "enabler" | "spike")
                || (requires_case(work) && !declared_criteria(&d.body).is_empty()),
            "Cannot establish acceptance criteria for {id}"
        );
        Ok(Self {
            id,
            path: d.path.clone(),
            sha256: d.hash.clone(),
        })
    }

    fn current(&self, records: &Records) -> bool {
        records
            .by_id(&self.id)
            .is_ok_and(|d| d.kind == "pbi" && d.path == self.path && d.hash == self.sha256)
    }
}

#[derive(Default, serde::Serialize)]
pub(crate) struct CaseCoverage {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub coverage_pbis: Vec<CoverageTarget>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stale_pbis: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unbound_pbis: Vec<String>,
    pub uncovered: Vec<String>,
}

impl CaseCoverage {
    pub fn incomplete(&self) -> bool {
        !self.uncovered.is_empty() || !self.stale_pbis.is_empty() || !self.unbound_pbis.is_empty()
    }
}

// Only current task cases supply coverage. Count a pinned PBI even when
// it has no cases. Keep diagnostics for older sessions without pins.
pub(crate) fn case_coverage(
    records: &Records,
    scope: &[&Document],
    targets: &[CoverageTarget],
) -> CaseCoverage {
    let covered = scope
        .iter()
        .filter(|d| d.kind == "testcase")
        .filter_map(|case| case_criteria(records, case).ok())
        .flatten()
        .collect::<BTreeSet<_>>();
    let mut owners = scope
        .iter()
        .filter(|d| d.kind == "pbi")
        .filter_map(|d| d.id.as_ref())
        .collect::<BTreeSet<_>>();
    let mut result = CaseCoverage {
        coverage_pbis: targets.to_vec(),
        ..Default::default()
    };
    for target in targets {
        if !target.current(records) {
            result.stale_pbis.push(target.id.clone());
        }
        owners.insert(&target.id);
    }
    for (id, _) in &covered {
        if owners.insert(id) {
            result.unbound_pbis.push(id.clone());
        }
    }
    for id in owners {
        if let Ok(d) = records.by_id(id)
            && requires_case(d.metadata["work_type"].as_str().unwrap_or(""))
        {
            for ac in declared_criteria(&d.body) {
                if !covered.contains(&(id.clone(), ac.clone())) {
                    result.uncovered.push(format!("{id}#{ac}"));
                }
            }
        }
    }
    result
}

#[test]
fn coverage_pins_require_unique_owners_and_respect_enablers() {
    let temp = tempfile::tempdir().unwrap();
    let w = crate::workspace::Workspace::at(temp.path().to_owned());
    let mut r = Records::for_edit(&w).unwrap();
    let id = "PBI-BASE";
    let owner = records::document(
        "05_Backlog/PBI-BASE.md",
        "original",
        json!({"id":id,"type":"pbi","work_type":"enabler"}),
        "AC-01: Infrastructure".into(),
    );
    r.active.push(owner.clone());
    let pin = CoverageTarget::bind(&r, id.into()).unwrap();
    let proof = case_coverage(&r, &[], std::slice::from_ref(&pin));
    assert!(!proof.incomplete());
    assert!(CoverageTarget::bind(&r, "PBI-UNKNOWN".into()).is_err());
    let mut duplicate = owner;
    duplicate.path = "05_Backlog/Duplicate.md".into();
    r.active.push(duplicate);
    assert!(CoverageTarget::bind(&r, id.into()).is_err());
    assert_eq!(case_coverage(&r, &[], &[pin]).stale_pbis, [id]);
}
