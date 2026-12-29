//! Read-only structural trace. No edge grants adoption, approval or pass credit.
use crate::{
    records::{self, Records},
    workspace::Document,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Parents,
    Satisfies,
    Origins,
    DependsOn,
    Requirements,
    CoversAc,
    Evidence,
    Source,
    Repository,
    Cases,
    RequirementVersion,
    ExecutionEvidence,
    AcceptanceEvidence,
    DoneEvidence,
    ReadinessEvidence,
    DecisionEvidence,
    Items,
    Runs,
    Uats,
    Releases,
    DataSources,
    MeasurementEvidence,
    ReleaseEvidence,
    Cutover,
    Rollback,
    Handover,
    Affected,
    ImpactEvidence,
    Basis,
}

impl Relation {
    pub(crate) fn targets(self, r: &Records, d: &Document) -> Result<Vec<Document>> {
        if self == Self::Cases && d.kind == "test_run" {
            return super::execution::membership::targets(r, d);
        }
        if self == Self::Requirements && d.kind == "testcase" {
            return Ok(super::case_scope(r, &d.metadata)?.requirements);
        }
        r.targets(d.metadata.get(self.field()), self.expected(d))
    }
    pub(crate) fn path(self, r: &Records, d: &Document, raw: &str) -> Result<String> {
        if self == Self::Cases && d.metadata.get("execution_scope").is_some() {
            return Ok(super::execution::membership::case(r, raw)?.path.clone());
        }
        r.dependency_path(raw)
    }

    pub(crate) fn field(self) -> &'static str {
        match self {
            Self::Parents => "parents",
            Self::Satisfies => "satisfies",
            Self::Origins => "origins",
            Self::DependsOn => "depends_on",
            Self::Requirements => "requirements",
            Self::CoversAc => "covers_ac",
            Self::Evidence | Self::ExecutionEvidence => "evidence",
            Self::Source => "source_id",
            Self::Repository => "repo_id",
            Self::Cases => "cases",
            Self::RequirementVersion => "requirement_versions",
            Self::DecisionEvidence => "decision_evidence",
            Self::AcceptanceEvidence => "acceptance_evidence",
            Self::DoneEvidence => "dod_evidence",
            Self::ReadinessEvidence => "readiness_evidence",
            Self::Items => "items",
            Self::Runs => "test_runs",
            Self::Uats => "uat_records",
            Self::Releases => "releases",
            Self::DataSources => "data_sources",
            Self::MeasurementEvidence => "measurement_evidence",
            Self::ReleaseEvidence => "release_evidence",
            Self::Cutover => "cutover_plan",
            Self::Rollback => "rollback_plan",
            Self::Handover => "handover",
            Self::Affected => "affected_records",
            Self::ImpactEvidence => "impact_evidence",
            Self::Basis => "basis",
        }
    }

    pub(crate) fn expected(self, d: &Document) -> &'static [&'static str] {
        match self {
            Self::Parents => match d.kind.as_str() {
                "plan" | "delivery_plan" => &["brd", "pbi"],
                "prd" => &["brd"],
                "requirement" => &["prd"],
                "pbi"
                    if matches!(
                        d.metadata["work_type"].as_str(),
                        Some("feature" | "migration")
                    ) =>
                {
                    &["prd"]
                }
                _ => &[],
            },
            Self::Origins => match d.metadata["work_type"].as_str() {
                Some("bug") => &["issue", "requirement"],
                Some("enabler") => crate::validation::ENABLER_ORIGINS,
                Some("spike") => &["question"],
                _ => &[],
            },
            Self::Satisfies | Self::Requirements | Self::RequirementVersion => &["requirement"],
            Self::DependsOn | Self::CoversAc => &["pbi"],
            Self::Cases => &["testcase"],
            Self::Evidence => &["evidence"],
            Self::Source => &["source"],
            Self::Repository => &["repository"],
            Self::Items => &["pbi"],
            Self::Runs => &["test_run"],
            Self::Uats => &["uat"],
            Self::Releases => &["release"],
            Self::Basis => &[
                "glossary",
                "system_analysis",
                "design",
                "contract",
                "decision",
                "change",
                "issue",
            ],
            Self::AcceptanceEvidence
            | Self::DoneEvidence
            | Self::ReadinessEvidence
            | Self::ExecutionEvidence
            | Self::DecisionEvidence
            | Self::MeasurementEvidence
            | Self::ReleaseEvidence
            | Self::DataSources
            | Self::Cutover
            | Self::Rollback
            | Self::Handover
            | Self::Affected
            | Self::ImpactEvidence => &[],
        }
    }
}

/// Inspection and edit scope also read explicit paths and provenance.
/// CaseScope handles AC links separately from path-shaped references.
#[derive(Clone, Copy)]
pub(crate) enum View {
    Lineage,
    InspectionAndEditPaths,
    Provenance,
    RequirementCoverage,
    // Coverage, validation and freshness share the exact criterion mapping.
    Acceptance,
}

pub(crate) fn relations(kind: &str, view: View) -> impl Iterator<Item = Relation> {
    use Relation::*;
    let ordered: &[Relation] = match kind {
        "brd" | "prd" | "requirement" => &[Parents, Evidence, Basis],
        "plan" | "delivery_plan" => &[Parents, Items, DependsOn, Evidence, Basis],
        "system_analysis" | "glossary" | "design" | "contract" => &[Evidence, Basis],
        "change" => &[Affected, ImpactEvidence, DecisionEvidence],
        "uat" => &[Items, Requirements, Cases, Runs, DecisionEvidence],
        "release" => &[
            Items,
            Runs,
            Uats,
            Cutover,
            Rollback,
            Handover,
            DecisionEvidence,
            ReleaseEvidence,
        ],
        "benefit" => &[Releases, DataSources, MeasurementEvidence],
        "pbi" => &[
            Parents,
            Satisfies,
            Origins,
            DependsOn,
            Evidence,
            Basis,
            AcceptanceEvidence,
            DoneEvidence,
            ReadinessEvidence,
        ],
        "testcase" => &[Requirements, CoversAc, Basis],
        "test_run" => &[Cases, ExecutionEvidence, RequirementVersion],
        "decision" => &[Affected, DecisionEvidence],
        "evidence" => &[Source, Repository],
        _ => &[],
    };
    ordered.iter().copied().filter(move |rel| match view {
        // Completion is downstream of design. Never derive the design
        // from a run that executes it.
        View::Lineage => !matches!(rel, AcceptanceEvidence | DoneEvidence | ReadinessEvidence),
        View::InspectionAndEditPaths => matches!(
            rel,
            Parents
                | Satisfies
                | Origins
                | DependsOn
                | Requirements
                | Cases
                | Evidence
                | Basis
                | Items
                | Runs
                | Uats
                | Releases
                | DataSources
                | MeasurementEvidence
                | ReleaseEvidence
                | DecisionEvidence
                | AcceptanceEvidence
                | DoneEvidence
                | ReadinessEvidence
                | ExecutionEvidence
                | ImpactEvidence
                | Cutover
                | Rollback
                | Handover
                | Affected
        ),
        View::Provenance => matches!(rel, Source | Repository),
        View::RequirementCoverage => {
            matches!(kind, "pbi" | "testcase") && matches!(rel, Satisfies | Requirements)
        }
        View::Acceptance => *rel == CoversAc,
    })
}

pub(crate) fn provenance<'a>(
    r: &'a Records,
    d: &Document,
    relation: Relation,
) -> Result<&'a Document> {
    let field = relation.field();
    let id = d.metadata[field]
        .as_str()
        .context("Evidence dependency must be a string")?;
    let target = if relation == Relation::Repository {
        r.by_id(&format!("REPO-{id}"))?
    } else {
        r.by_id(id)?
    };
    ensure!(
        relation.expected(d).contains(&target.kind.as_str()),
        "Invalid evidence dependency: {field}"
    );
    Ok(target)
}

pub(crate) fn recorded_paths(meta: &Value) -> impl Iterator<Item = &str> {
    meta["evidence_paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .chain(source_paths(meta))
}

pub(crate) fn source_paths(meta: &Value) -> impl Iterator<Item = &str> {
    meta["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["resource"].as_str())
}

pub(super) fn valid_digest(h: &str) -> bool {
    h.len() == 64
        && h.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub(crate) fn digest(row: &Value) -> Option<&str> {
    row["sha256"].as_str().filter(|h| valid_digest(h))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Pin<'a> {
    Absent,
    Current,
    Stale(&'a str),
}

#[derive(Debug)]
pub struct Step<'a> {
    pub consumer: &'a Document,
    pub relation: Relation,
    pub target: &'a Document,
    pub locator: Option<&'a str>,
    pub derived: bool,
    pub retired: bool,
    /// File digest, original material or snapshot pin, or historical REQ fingerprint.
    pub pin: Pin<'a>,
    /// Only a claim can have an EVD review. This never authorizes a transition.
    pub claim_verified: Option<bool>,
}

pub(super) fn pin<'a>(d: &'a Document, target: &Document) -> Result<Pin<'a>> {
    let Some(rows) = d.metadata.get("sources") else {
        return Ok(Pin::Absent);
    };
    let mut matching = rows
        .as_array()
        .context("sources must be a list")?
        .iter()
        .filter(|s| s["resource"] == target.path);
    let Some(row) = matching.next() else {
        return Ok(Pin::Absent);
    };
    ensure!(
        matching.next().is_none(),
        "Duplicate pin for {}",
        target.path
    );
    let sha = digest(row).context("Malformed source digest")?;
    Ok(if sha == target.hash {
        Pin::Current
    } else {
        Pin::Stale(sha)
    })
}

pub(super) fn criterion<'a, 'b>(
    r: &'a Records,
    entry: Option<&'b str>,
    unique: bool,
) -> Result<(&'a Document, &'b str)> {
    let (id, ac) = entry
        .and_then(|s| s.split_once('#'))
        .context("Use PBI-ID#AC-01 in covers_ac")?;
    let pbi = r.by_id(id)?;
    let count = super::declarations(&pbi.body)
        .iter()
        .filter(|(label, _)| label == ac)
        .count();
    ensure!(
        pbi.kind == "pbi" && count > 0,
        "Unknown acceptance criterion {id}#{ac}"
    );
    ensure!(
        !unique || count == 1,
        "Ambiguous acceptance criterion {id}#{ac}"
    );
    Ok((pbi, ac))
}

pub(super) fn resolve<'a>(
    r: &'a Records,
    d: &'a Document,
    relation: Relation,
    raw: &'a str,
) -> Result<(&'a Document, Option<&'a str>)> {
    if relation == Relation::Cases && d.metadata.get("execution_scope").is_some() {
        return Ok((super::execution::membership::case(r, raw)?, None));
    }
    if relation == Relation::CoversAc {
        let (pbi, ac) = criterion(r, Some(raw), true)?;
        super::case_scope(r, &d.metadata)?;
        return Ok((pbi, Some(ac)));
    }
    if relation == Relation::RequirementVersion {
        let (id, rest) = raw
            .split_once('@')
            .context("Expected a requirement version token")?;
        let (version, sha) = rest.split_once(':').context("Missing requirement hash")?;
        ensure!(
            version.parse::<u64>().is_ok_and(|n| n > 0) && valid_digest(sha),
            "Invalid requirement token"
        );
        let req = r.by_id(id)?;
        ensure!(req.kind == "requirement", "Expected a requirement");
        records::positive_version(&req.metadata)?;
        return Ok((req, None));
    }
    let (target, locator) = reference(r, raw)?;
    let id = target.id.as_deref().context("Missing target ID")?;
    let expected = relation.expected(d);
    ensure!(
        !expected.is_empty() || relation != Relation::Origins,
        "Unexpected work origin"
    );
    ensure!(
        expected.is_empty() || expected.contains(&target.kind.as_str()),
        "Expected {expected:?}, found {} {id}",
        target.kind
    );
    Ok((target, locator))
}

/// Typed scope uses a unique canonical record and an optional exact block.
/// File and wiki syntax are resolved as paths. Navigation remains separate.
pub(crate) fn reference<'a, 'b>(
    r: &'a Records,
    raw: &'b str,
) -> Result<(&'a Document, Option<&'b str>)> {
    let target = canonical(r, raw)?;
    Ok((target, validate_locator(target, raw)?))
}
pub(super) fn canonical<'a>(r: &'a Records, raw: &str) -> Result<&'a Document> {
    let path = r.dependency_path(raw)?;
    r.require_usable(&path)?;
    let target = r
        .active
        .iter()
        .find(|t| t.path == path)
        .context("Unmanaged dependency")?;
    let id = target.id.as_deref().context("Missing target ID")?;
    ensure!(r.by_id(id)?.path == path, "Identity mismatch: {id}");
    Ok(target)
}

pub(super) fn locator(raw: &str) -> Option<&str> {
    let reference = raw
        .strip_prefix("[[")
        .and_then(|s| s.strip_suffix("]]"))
        .unwrap_or(raw);
    records::split_wiki_alias(reference)
        .0
        .split_once('#')
        .map(|(_, anchor)| anchor)
}
pub(crate) fn validate_locator<'a>(target: &Document, raw: &'a str) -> Result<Option<&'a str>> {
    let locator = locator(raw);
    if let Some(anchor) = locator {
        let block = anchor
            .strip_prefix('^')
            .context("Expected a stable block anchor")?;
        ensure!(
            crate::markdown::Prose::new(&target.body)
                .block_anchors()
                .filter(|(_, id)| *id == block)
                .count()
                == 1,
            "Unknown or ambiguous block: {anchor}"
        );
    }
    Ok(locator)
}

fn claim_pin<'a>(
    r: &Records,
    d: &'a Document,
    target: &Document,
    locator: &str,
) -> Result<Pin<'a>> {
    use crate::sources;
    let m = &d.metadata;
    if target.kind == "source" {
        crate::source_navigation::evidence_originals(r, d, &[])?;
        return Ok(Pin::Current);
    }
    let capture = crate::source_navigation::repository_capture(r, d)?;
    let text = capture.primary_text;
    let (lo, hi) = locator
        .strip_prefix('L')
        .and_then(|s| s.split_once("-L"))
        .context("Expected a captured line range")?;
    let (lo, hi) = (lo.parse::<usize>()?, hi.parse::<usize>()?);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    ensure!(
        lo > 0 && lo <= hi && hi <= sources::capture_lines(&normalized).count(),
        "Invalid captured line range {locator}"
    );
    if capture.stale {
        return Ok(Pin::Stale(
            m["snapshot_id"].as_str().context("Missing snapshot ID")?,
        ));
    }
    Ok(Pin::Current)
}

/// Structured context for a failed declared link. The underlying cause remains
/// available through the error chain, including path ambiguity and invalid pins.
#[derive(Debug)]
pub struct LinkError {
    pub consumer: String,
    pub relation: Relation,
    pub reference: String,
    pub expected: &'static [&'static str],
}
impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {}: {} (expected {:?})",
            self.consumer,
            self.relation.field(),
            self.reference,
            self.expected
        )
    }
}

fn event_pin<'a>(
    r: &Records,
    d: &'a Document,
    rel: Relation,
    t: &Document,
    locator: Option<&str>,
) -> Result<Pin<'a>> {
    let id = t.id.as_deref().context("Missing event target ID")?;
    let m = &d.metadata;
    let matches = |value: &'a Value, ok: bool| -> Result<Pin<'a>> {
        let Some(sha) = value.as_str() else {
            return Ok(Pin::Absent);
        };
        Ok(if ok { Pin::Current } else { Pin::Stale(sha) })
    };
    if d.kind == "test_run"
        && let Some(scope) = m.get("execution_scope")
    {
        if rel == Relation::Cases {
            let row = &scope["cases"][id];
            return matches(&row["sha256"], super::execution::matches_case(r, t, row));
        }
        if rel == Relation::ExecutionEvidence {
            let value = &scope["evidence"][super::execution::proof_key(t, locator)];
            return matches(value, *value == t.hash);
        }
    }
    if let Some(scope) = m.get("delivery_scope")
        && matches!(d.kind.as_str(), "release" | "uat" | "benefit")
    {
        if rel == Relation::Requirements {
            let token = &scope["requirements"][id];
            return matches(token, *token == records::fingerprint(t)?);
        }
        let row = &scope["records"][rel.field()][id];
        return matches(
            &row["sha256"],
            row["path"] == t.path
                && row["type"] == t.kind
                && (row["sha256"] == t.hash
                    || rel == Relation::Items
                        && row["acceptance_sha256"] == crate::delivery::acceptance_digest(t)?),
        );
    }
    super::adoption::input_pin(r, d, rel, t)
}
pub(super) fn resolved_edge<'a>(
    r: &'a Records,
    d: &'a Document,
    relation: Relation,
    raw: &'a str,
    recorded: bool,
) -> Result<(&'a Document, Option<&'a str>, bool)> {
    match resolve(r, d, relation, raw) {
        Ok((t, block)) => {
            let superseded = super::retired::superseded(r, d, relation, t, block)?;
            ensure!(
                recorded || !superseded,
                "Reassess the changed decision scope at {}",
                t.path
            );
            Ok((t, block, superseded && block.is_some()))
        }
        Err(e)
            if recorded
                && !matches!(relation, Relation::CoversAc | Relation::RequirementVersion) =>
        {
            let (t, block) = super::retired::prior(r, d, relation, raw).ok_or(e)?;
            Ok((t, Some(block), true))
        }
        Err(e) => Err(e),
    }
}
fn step<'a>(
    r: &'a Records,
    d: &'a Document,
    relation: Relation,
    raw: &'a str,
    derived: bool,
    recorded: bool,
) -> Result<Step<'a>> {
    let mut retired = false;
    let (target, locator, pin, claim_verified) =
        if matches!(relation, Relation::Source | Relation::Repository) {
            let target = provenance(r, d, relation)?;
            let locator = d.metadata["locator"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .context("Missing claim locator")?;
            let pin = claim_pin(r, d, target, locator)?;
            (
                target,
                Some(locator),
                pin,
                Some(crate::reviews::summary(r, d).verified),
            )
        } else {
            let result = resolved_edge(r, d, relation, raw, recorded)?;
            retired = result.2;
            let (target, locator, _) = result;
            let pin = if relation == Relation::RequirementVersion {
                if records::fingerprint(target)? == raw {
                    Pin::Current
                } else {
                    Pin::Stale(raw)
                }
            } else {
                event_pin(r, d, relation, target, locator)?
            };
            (target, locator, pin, None)
        };
    ensure!(target.path != d.path, "Self link");
    if relation == Relation::Affected && d.kind == "decision" {
        ensure!(
            super::execution::actual_record(target),
            "Expected an actual affected record"
        );
    }
    Ok(Step {
        consumer: d,
        relation,
        target,
        locator,
        derived,
        retired,
        pin,
        claim_verified,
    })
}

/// Resolve declared links in this Records snapshot. Derived steps describe
/// upstream records, never additional claims or requirements of the root.
/// Execution and approval links stop at their recorded references. Following
/// today's case to infer yesterday's tested requirements would change history.
pub fn lineage<'a>(r: &'a Records, id: &str) -> Result<Vec<Step<'a>>> {
    lineage_from(r, r.by_id(id)?)
}

pub(crate) fn lineage_from<'a>(r: &'a Records, root: &'a Document) -> Result<Vec<Step<'a>>> {
    walk(r, root, false, None)
}
pub(super) fn recorded_lineage<'a>(r: &'a Records, root: &'a Document) -> Result<Vec<Step<'a>>> {
    walk(r, root, true, None)
}
pub(crate) fn inspect_edges(r: &Records, root: &Document) -> Vec<anyhow::Error> {
    let mut errors = vec![];
    if let Err(e) = walk(r, root, true, Some(&mut errors)) {
        errors.push(e)
    }
    errors
}
fn walk<'a>(
    r: &'a Records,
    root: &'a Document,
    recorded: bool,
    mut diagnostics: Option<&mut Vec<anyhow::Error>>,
) -> Result<Vec<Step<'a>>> {
    let inspection = diagnostics.is_some();
    macro_rules! checked {
        ($result:expr) => {
            match $result {
                Ok(v) => v,
                Err(e) => {
                    if let Some(errors) = diagnostics.as_deref_mut() {
                        errors.push(e);
                        continue;
                    } else {
                        return Err(e);
                    }
                }
            }
        };
    }
    use Relation::*;
    let mut steps = Vec::new();
    let mut visiting = BTreeSet::new();
    let mut done = BTreeSet::new();
    let mut stack = vec![(root, false)];
    while let Some((d, leaving)) = stack.pop() {
        if leaving {
            visiting.remove(&d.path);
            done.insert(&d.path);
            continue;
        }
        if done.contains(&d.path) {
            continue;
        }
        if !visiting.insert(&d.path) {
            checked!(Err(anyhow::anyhow!("Dependency cycle at {}", d.path)));
        }
        stack.push((d, true));
        if d.kind == "evidence" {
            if inspection {
                continue;
            }
            ensure!(
                d.metadata["source_id"].is_null() != d.metadata["repo_id"].is_null(),
                "Expected a unique evidence origin: {}",
                d.path
            );
        }
        for relation in relations(&d.kind, View::Lineage) {
            if relation == Cases && d.metadata.get("execution_scope").is_some() {
                checked!(relation.targets(r, d));
            }
            let field = relation.field();
            let Some(value) = d.metadata.get(field).filter(|v| !v.is_null()) else {
                continue;
            };
            let provenance_link = matches!(relation, Source | Repository);
            if inspection && relation == Parents && !value.is_array() {
                // property_types reports malformed parents on the declaring document.
                continue;
            }
            let values = if provenance_link {
                std::slice::from_ref(value)
            } else {
                checked!(
                    value
                        .as_array()
                        .with_context(|| format!("{}: {field} must be a list", d.path))
                )
            };
            let mut seen = BTreeSet::new();
            for entry in values {
                let raw = checked!(entry.as_str().context("Reference must be a string"));
                let resolved = checked!(
                    step(r, d, relation, raw, d.path != root.path, recorded).with_context(|| {
                        LinkError {
                            consumer: d.path.clone(),
                            relation,
                            reference: raw.to_owned(),
                            expected: relation.expected(d),
                        }
                    })
                );
                let target = resolved.target;
                if root.kind == "testcase" && relation == Satisfies {
                    let scope = super::case_scope(r, &root.metadata)?;
                    let mut relevant = !scope
                        .criteria
                        .iter()
                        .any(|(owner, _)| Some(owner) == d.id.as_ref());
                    for (owner, ac) in scope.criteria {
                        if Some(&owner) == d.id.as_ref()
                            && super::criterion_requirements(r, d, &ac)?
                                .iter()
                                .any(|req| req.path == target.path)
                        {
                            relevant = true;
                        }
                    }
                    if !relevant {
                        continue;
                    }
                }
                if !seen.insert((&target.path, resolved.locator)) {
                    checked!(Err(anyhow::anyhow!(
                        "Duplicate {field} target at {}",
                        target.path
                    )));
                }
                if relation == Basis && matches!(target.kind.as_str(), "decision" | "change") {
                    checked!(crate::delivery::proof::check_basis(r, d, target, recorded));
                }
                let terminal = resolved.retired
                    || (relation == Affected && d.kind == "decision" && target.kind != "decision");
                steps.push(resolved);
                if terminal {
                    continue;
                }
                if !crate::delivery::historical(&d.metadata)
                    && !matches!(
                        relation,
                        Cases | RequirementVersion | ExecutionEvidence | DecisionEvidence
                    )
                {
                    stack.push((target, false));
                }
            }
        }
    }
    Ok(steps)
}
