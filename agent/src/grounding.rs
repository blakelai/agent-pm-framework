//! Source-to-claim review packets. Model judgment is recorded, never human approval.
mod allocation;
pub(crate) mod calculations;
pub(crate) use allocation::grant::AllocationPremise;
mod document;
mod eligibility;
mod findings;
pub mod package_forecast;
mod protocol;
mod retention;
pub use document::Contract;
pub(crate) use document::{STANDARD, STANDARD_VERSION, reusable_policy};
mod test_design;
mod wire;
use crate::{
    provider::{Completion, ToolSpec},
    tools,
    workspace::{Workspace, hash, parse_note},
};
use anyhow::{Context, Result, ensure};
pub(crate) use protocol::{ReviewRecovery, ReviewStep, mechanical_repair, repairable};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
pub(crate) use wire::WireFormat;

pub(crate) fn risk_heading(language: &str) -> &'static str {
    if language == "zh-TW" {
        "估算風險更新"
    } else {
        "Estimate risk update"
    }
}

pub const POLICY: &str = include_str!("../resources/prompts/reviewer/grounding.md");

mod historical;

// Both the system message and packet instructions participate in the digest.
struct PolicyText {
    lineage: &'static str,
    grounding: &'static str,
    pending: &'static str,
    independent: &'static str,
    product: &'static str,
    testcase: &'static str,
    first_discussion: &'static str,
    capacity: &'static str,
    windows: &'static str,
    risk: &'static str,
    advisory: &'static str,
    design: &'static str,
    packages: &'static str,
    question: &'static str,
    delivery: &'static str,
    delivery_focused: &'static str,
    decision_citation: &'static str,
    capacity_review: &'static str,
}

const CURRENT: PolicyText = PolicyText {
    lineage: include_str!("../resources/prompts/reviewer/lineage.md"),
    grounding: POLICY,
    pending: include_str!("../resources/prompts/reviewer/pending.md"),
    independent: include_str!("../resources/prompts/reviewer/independent.md"),
    testcase: include_str!("../resources/prompts/reviewer/testcase.md"),
    product: include_str!("../resources/prompts/reviewer/product.md"),
    first_discussion: include_str!("../resources/prompts/reviewer/first-discussion.md"),
    capacity: include_str!("../resources/prompts/reviewer/capacity.md"),
    windows: include_str!("../resources/prompts/reviewer/windows.md"),
    risk: include_str!("../resources/prompts/reviewer/risk.md"),
    advisory: include_str!("../resources/prompts/reviewer/advisory.md"),
    design: include_str!("../resources/prompts/reviewer/design.md"),
    packages: include_str!("../resources/prompts/reviewer/packages.md"),
    question: include_str!("../resources/prompts/reviewer/question.md"),
    delivery: crate::clarification::DELIVERY_POLICY,
    delivery_focused: include_str!("../resources/prompts/reviewer/delivery-focused.md"),
    decision_citation: include_str!("../resources/prompts/reviewer/decision-citation.md"),
    capacity_review: include_str!("../resources/prompts/reviewer/capacity-review.md"),
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub path: String,
    pub sha256: String,
    pub content: String,
}
impl Source {
    // A Question (including a resolved one) and its conclusion need a
    // verified locator or decision span. A whole-file pin alone cannot
    // establish independent evidence from either.
    pub(crate) fn requires_decision_span(&self) -> bool {
        self.question_context() || self.path.starts_with("01_Sources/Assets/CLARIFICATION-")
    }

    // Classify the pinned document, not just the filename used by Chat.
    // A manual Question may be nested and has no publication authority.
    fn question_context(&self) -> bool {
        self.path.starts_with("07_Decisions/QUESTION-")
            || (self.path.starts_with("07_Decisions/")
                && parse_note(&self.content).is_ok_and(|(m, _)| {
                    m["type"] == "question" || m.get("clarification_schema").is_some()
                }))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanHold {
    id: String,
    pub(crate) path: String,
    scope: String,
    linked_scope_units: Vec<usize>,
    required_classification: Classification,
    // The historical contract required one witness per Question. Keep
    // those packets byte-identical for completed receipt replay.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    require_empty_evidence_per_unit: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Packet {
    #[serde(default, skip_serializing_if = "Contract::original")]
    pub contract: Contract,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authoring_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authoring_version: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plan_holds: Vec<PlanHold>,
    // Private review context only. Neither input is a numbered source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_request: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub impact_only: BTreeMap<String, Value>,
    /// Populated only after checking the answer against the live Question and session.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resolved_answers: BTreeMap<String, ResolvedAnswer>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delivery_focused: bool,
    pub document_language: String,
    pub path: String,
    pub candidate_sha256: String,
    pub candidate: String,
    pub sources: Vec<Source>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherited: Vec<crate::claims::Inherited>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reviewed_ac_lines: BTreeMap<String, BTreeSet<usize>>,
    /// Integrity-only originals. Only the verified extracted text has line IDs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub archive_pins: BTreeMap<String, String>,
    /// A ceiling on applying decisions, never evidence for a calculation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planning_revision: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extraction_ranges: BTreeMap<String, Vec<[usize; 2]>>,
    /// Missing only in historical audit records; new reviews require the complete inventory.
    #[serde(default)]
    pub units: Vec<Unit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retained: Vec<Assessment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial_line: Option<(String, usize, String)>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResolvedAnswer {
    question_sha256: String,
    answer_path: String,
    answer_sha256: String,
    question_id: String,
    locator: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    advisory_basis: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    discussion_basis: bool,
}

#[derive(Debug, Serialize)]
struct DecisionBody {
    source_id: usize,
    question_id: String,
    start_line: usize,
    end_line: usize,
    advisory_basis: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Unit {
    pub id: usize,
    pub text: String,
}
/// Keep every nonempty body line, including headings, tables and code. No semantic filtering.
pub(crate) fn unit_lines(body: &str) -> impl Iterator<Item = (usize, &str)> {
    body.lines()
        .enumerate()
        .filter_map(|(i, line)| (!line.trim().is_empty()).then_some((i + 1, line)))
}

pub fn review_units(candidate: &str) -> Result<Vec<Unit>> {
    let (meta, body) = parse_note(candidate)?;
    let mut units: Vec<_> = unit_lines(&body)
        .enumerate()
        .map(|(index, (_, line))| Unit {
            id: index + 1,
            text: line.into(),
        })
        .collect();
    if let Some(packages) = scoped_packages(&meta) {
        for (i, package) in packages.iter().enumerate() {
            for field in PACKAGE_FIELDS {
                units.push(Unit { id: units.len()+1, text: format!("Work package {}: validate {field} at {} line {} in the context of this whole package, its qualifications and all open decisions.", i+1, package["source"], package[field]) });
            }
        }
    }
    ensure!(
        !units.is_empty() && units.len() <= 256,
        "Grounding requires 1 through 256 nonempty body lines; narrow the draft. Nothing was truncated"
    );
    Ok(units)
}
fn local_link(parent: &std::path::Path, dest: &str, wiki: bool) -> Option<(String, String, bool)> {
    use std::path::Path;
    let raw = crate::okf::decode(dest.split('#').next().unwrap_or_default());
    if raw.is_empty() || raw.starts_with("//") || reqwest::Url::parse(&raw).is_ok() {
        return None;
    }
    let path = Path::new(raw.trim_start_matches('/'));
    let rooted = raw.starts_with('/') || path.starts_with("07_Decisions");
    let search_by_suffix = wiki && !rooted && !raw.starts_with("./") && !raw.starts_with("../");
    let local = if rooted || search_by_suffix {
        path.to_owned()
    } else {
        parent.join(path)
    };
    let Ok(lookup) = crate::okf::normalized(&local) else {
        return None;
    };
    Some((raw, lookup.to_str()?.to_owned(), search_by_suffix))
}

/// A claim is one physical review unit. Labels contribute to what the
/// reviewer sees, but a witness must fit entirely in one outside run.
#[derive(Default)]
struct ClaimLine {
    rendered: String,
    outside: Vec<String>,
    links: Vec<String>,
    malformed: bool,
}

impl ClaimLine {
    fn boundary(&mut self) {
        self.outside.push(String::new());
    }

    fn mentions(&self, scope: &str) -> bool {
        crate::markdown::heading_label(&self.rendered)
            .contains(&crate::markdown::heading_label(scope))
    }

    fn witnesses(&self, scope: &str) -> bool {
        !self.malformed
            && self
                .outside
                .iter()
                .map(|run| run.matches(scope).count())
                .sum::<usize>()
                == 1
            && crate::markdown::heading_label(&self.rendered)
                .matches(&crate::markdown::heading_label(scope))
                .count()
                == 1
    }
}

#[derive(Default)]
struct QuestionText {
    lines: BTreeMap<usize, ClaimLine>,
    targets: BTreeSet<String>,
}

/// Resolve each live destination by the same Vault rules used for citation
/// enforcement. Recorded first-discussion review has no live namespace.
struct LinkResolver<'a> {
    workspace: Option<&'a Workspace>,
    parent: &'a std::path::Path,
    wiki_paths: Option<Vec<String>>,
}

impl LinkResolver<'_> {
    fn resolve(&mut self, dest: &str, wiki: bool) -> Result<Option<String>> {
        // A query is a URL suffix on a Markdown file link, not part of
        // the Vault filename. Preserve the recorded lexical interpretation.
        let dest = if self.workspace.is_some() && !wiki {
            dest.split_once('?').map_or(dest, |(file, _)| file)
        } else {
            dest
        };
        let Some((raw, lookup, suffix)) = local_link(self.parent, dest, wiki) else {
            return Ok(None);
        };
        let Some(w) = self.workspace else {
            return Ok((!suffix).then(|| {
                if wiki && !lookup.ends_with(".md") {
                    format!("{lookup}.md")
                } else {
                    lookup
                }
            }));
        };
        if !wiki && (!lookup.ends_with(".md") || !w.path(&lookup)?.is_file()) {
            return Ok(None);
        }
        if suffix && self.wiki_paths.is_none() {
            let mut paths = vec![];
            w.visit_documents(&[], |path, _| {
                paths.push(path);
                Ok(())
            })?;
            self.wiki_paths = Some(paths);
        }
        let candidates = if suffix {
            self.wiki_paths.as_deref().unwrap_or_default()
        } else {
            &[]
        };
        Ok(
            crate::records::resolve_file(w, &lookup, &raw, candidates.iter().map(String::as_str))
                .ok(),
        )
    }
}

impl QuestionText {
    fn parse(workspace: Option<&Workspace>, path: &str, body: &str) -> Result<Self> {
        use pulldown_cmark::{Event, LinkType, Tag, TagEnd};
        let mut resolver = LinkResolver {
            workspace,
            parent: std::path::Path::new(path)
                .parent()
                .context("Draft has no parent directory")?,
            wiki_paths: None,
        };
        let prose = crate::markdown::Prose::new(body);
        let mut offset = 0;
        let mut starts = Vec::new();
        for line in body.split_inclusive('\n') {
            if !line.trim().is_empty() {
                starts.push(offset);
            }
            offset += line.len();
        }
        let mut result = Self::default();
        let mut image_depth = 0usize;
        let mut link = None;
        let mut label_visible = false;
        for (event, range) in prose.parser().into_offset_iter() {
            // Obsidian comments can make a visible token discontinuous in
            // source. Count it for conflicts, but never splice it into proof.
            let span = prose.source_range(range.clone());
            let discontinuous = workspace.is_some() && span.is_none() && !range.is_empty();
            let span = if discontinuous {
                prose.source_range(range.start..range.start + 1)
            } else {
                span
            };
            let unit = span
                .as_ref()
                .map(|s| starts.partition_point(|p| *p <= s.start));
            if discontinuous
                && matches!(
                    event,
                    Event::Text(_) | Event::Code(_) | Event::Start(Tag::Link { .. })
                )
                && let Some(id) = unit
            {
                result.lines.entry(id).or_default().malformed = true;
            }
            let target = match &event {
                Event::Start(Tag::Link {
                    dest_url,
                    link_type,
                    ..
                }) => resolver.resolve(dest_url, matches!(link_type, LinkType::WikiLink { .. }))?,
                Event::Start(Tag::Image {
                    dest_url,
                    link_type: LinkType::WikiLink { .. },
                    ..
                }) => resolver.resolve(dest_url, true)?,
                _ => None,
            };
            if let Some(path) = &target {
                result.targets.insert(path.clone());
            }
            if workspace.is_some() {
                match event {
                    Event::Start(Tag::Image { .. }) => {
                        if let Some(id) = unit {
                            result.lines.entry(id).or_default().boundary();
                        }
                        image_depth += 1;
                    }
                    Event::End(TagEnd::Image) => {
                        image_depth -= 1;
                        continue;
                    }
                    _ => {}
                }
                if image_depth > 0 {
                    continue;
                }
            }
            match event {
                Event::Start(Tag::Link { .. }) => {
                    label_visible = false;
                    link = Some((unit, target));
                    if let Some(id) = unit {
                        let line = result.lines.entry(id).or_default();
                        line.boundary();
                        if span.is_some_and(|s| body[s].contains('\n')) {
                            line.malformed = true;
                            if workspace.is_none() {
                                link = Some((None, None));
                            }
                        }
                    }
                }
                Event::End(TagEnd::Link) => {
                    if let Some((Some(id), Some(path))) = link.take() {
                        let line = result.lines.entry(id).or_default();
                        line.malformed |= !label_visible || line.links.contains(&path);
                        line.links.push(path);
                    }
                }
                Event::Text(text) | Event::Code(text) => {
                    if let Some(id) = unit {
                        let line = result.lines.entry(id).or_default();
                        line.rendered.push_str(&text);
                        if link.is_some() {
                            label_visible |= text.chars().any(|c| {
                                c.is_alphanumeric()
                                    && unicode_width::UnicodeWidthChar::width(c)
                                        .is_some_and(|w| w > 0)
                            });
                        } else {
                            if line.outside.is_empty() {
                                line.boundary();
                            }
                            line.outside.last_mut().unwrap().push_str(&text);
                        }
                    }
                }
                Event::Html(_) | Event::InlineHtml(_) => {
                    if let (Some(id), Some(s)) = (unit, span) {
                        for n in id..=starts.partition_point(|p| *p < s.end) {
                            result.lines.entry(n).or_default().malformed = true;
                        }
                    }
                }
                Event::Start(Tag::TableCell)
                | Event::InlineMath(_)
                | Event::DisplayMath(_)
                | Event::FootnoteReference(_) => {
                    if let Some(id) = unit {
                        result.lines.entry(id).or_default().boundary();
                    }
                }
                _ => {}
            }
        }
        Ok(result)
    }
}

/// Links identify local records but do not pin their bytes for the evidence reviewer.
fn check_question_links(
    w: &Workspace,
    candidate_path: &str,
    body: &str,
    sources: &BTreeMap<String, Source>,
) -> Result<QuestionText> {
    use crate::records;
    use std::path::Path;
    let text = QuestionText::parse(Some(w), candidate_path, body)?;
    for target in &text.targets {
        let path = Path::new(target);
        if path.parent() == Some(Path::new("07_Decisions"))
            && target.ends_with(".md")
            && !sources.contains_key(target)
            && records::read(w, target)?.kind == "question"
        {
            anyhow::bail!(
                "Existing local Question linked without a pinned citation: {target}. Read this path and cite the current Question alongside the original sources. An open Question is not an answer. For a published decision, include its verified conclusion within scope."
            );
        }
    }
    Ok(text)
}

fn requirement_evidence<'a>(
    r: &crate::records::Records,
    d: &'a crate::workspace::Document,
) -> Result<&'a [Value]> {
    crate::traceability::evidence_links(r,d).with_context(||format!("EVIDENCE_REQUIRED: {} needs verified product lineage or supporting evidence. Cite original lines or a verified parent claim. Include any selected EVD records and their originals in citations. Repair the affected requirement before dependent work.",d.path))
}

fn check_upstream_pins(
    w: &Workspace,
    meta: &Value,
    packet: &Packet,
    citations: &[Value],
) -> Result<()> {
    let Some((field, kind)) = meta["type"].as_str().and_then(design_parent) else {
        return Ok(());
    };
    let records = crate::records::Records::for_edit(w)?;
    let targets = if meta["type"] == "testcase" {
        let scope = crate::traceability::case_scope(&records, meta)?;
        for (id, ac) in &scope.criteria {
            let p = records.by_id(id)?;
            ensure!(
                citations
                    .iter()
                    .any(|c| c["path"] == p.path && c["sha256"] == p.hash),
                "Pin the current acceptance item {}",
                p.path
            );
            crate::records::positive_version(&p.metadata)?;
            crate::traceability::verify_basis(&records, p, ac)?;
        }
        if !scope.criteria.is_empty() {
            let case = crate::records::parse_document(&packet.path, &packet.candidate)?;
            for edge in crate::traceability::lineage_from(&records, &case)? {
                ensure!(
                    edge.target.path != packet.path
                        && !matches!(edge.pin, crate::traceability::Pin::Stale(_)),
                    "Stale or circular acceptance lineage at {}",
                    edge.target.path
                );
            }
        }
        scope.requirements
    } else {
        records.targets(meta.get(field), &[kind])?
    };
    for target in targets {
        ensure!(
            packet
                .sources
                .iter()
                .any(|s| s.path == target.path && s.sha256 == target.hash),
            "Read and cite the current upstream {kind} at {} (SHA256 {}).",
            target.path,
            target.hash
        );
        if kind == "requirement" {
            for reference in requirement_evidence(&records, &target)? {
                let link = reference
                    .as_str()
                    .context("Evidence must link to an EVD record")?;
                let (claim, _) = crate::traceability::reference(&records, link)?;
                let path = &claim.path;
                let evd = crate::source_navigation::active_evidence(&records, path)
                    .with_context(|| format!("Link an active EVD record in {}", target.path))?;
                let originals =
                    crate::source_navigation::evidence_originals(&records, evd, citations)
                        .with_context(|| {
                            format!(
                                "Recheck the original sources for {} supporting {}",
                                evd.path, target.path
                            )
                        })?;
                for (path, sha) in
                    std::iter::once((evd.path.clone(), evd.hash.clone())).chain(originals)
                {
                    ensure!(
                        packet.pins().any(|(p, h)| p == &path && h == &sha),
                        "Pin the current evidence and original sources for {} in citations. Missing {path} at {sha}.",
                        target.path
                    );
                }
            }
        }
    }
    if meta["type"] == "testcase" && meta["covers_ac"].as_array().is_none_or(Vec::is_empty) {
        ensure!(
            w.path(&packet.path)?.exists()
                && !records
                    .targets(meta.get("requirements"), &["requirement"])?
                    .is_empty()
                && crate::traceability::case_criteria(
                    &records,
                    &crate::records::read(w, &packet.path)?
                )?
                .is_empty(),
            "A new test design needs covers_ac with the exact PBI-ID#AC-01"
        );
    }
    Ok(())
}

/// Every design edge must follow the declared parent type.
pub(crate) fn design_parent(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind {
        "prd" => Some(("parents", "brd")),
        "requirement" => Some(("parents", "prd")),
        "pbi" => Some(("satisfies", "requirement")),
        "testcase" => Some(("requirements", "requirement")),
        _ => None,
    }
}

const PACKAGE_FIELDS: [&str; 5] = ["scope", "estimate", "dependency", "periods", "capacity"];

fn scoped_packages(meta: &Value) -> Option<&Vec<Value>> {
    (meta["type"] == "plan"
        && meta["forecast_version"] == 1
        && meta.get("pending_decisions").is_some())
    .then(|| meta["work_packages"].as_array())
    .flatten()
}

fn package_quote(packet: &Packet, package: &Value, field: &str, e: &Support) -> bool {
    let Some(line) = package[field].as_u64().and_then(|n| n.checked_sub(1)) else {
        return false;
    };
    package["source"] == e.path
        && e.start_line == Some(line as usize + 1)
        && e.end_line == e.start_line
        && !e.quote.trim().is_empty()
        && packet
            .sources
            .iter()
            .find(|s| s.path == e.path)
            .and_then(|s| s.content.lines().nth(line as usize))
            .is_some_and(|l| l.trim() == e.quote.trim())
}

/// Each locator is a one-based line in a pinned, content-addressed participant asset.
/// Numeric locators keep unchecked free text out of the plan's structured metadata.
fn package_lines(w: &Workspace, meta: &Value, citations: &[Value]) -> Result<()> {
    let packages = meta["work_packages"]
        .as_array()
        .context("Declare work_packages")?;
    ensure!(
        !packages.is_empty(),
        "Declare the estimate scope of every work package"
    );
    for package in packages {
        let fields = package.as_object().context("Invalid work package")?;
        ensure!(
            fields.len() == 6,
            "Expected source, scope, estimate, dependency, periods and capacity"
        );
        let path = tools::string(package, "source")?;
        let bytes = w.read(path)?;
        let digest = hash(bytes.as_bytes());
        ensure!(
            path == format!("01_Sources/Assets/{digest}.md")
                && citations
                    .iter()
                    .any(|c| c["path"] == path && c["sha256"] == digest),
            "Pin the original estimate asset at its content address"
        );
        let lines: Vec<_> = bytes.lines().collect();
        for key in PACKAGE_FIELDS {
            let index = package[key]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .and_then(|n| n.checked_sub(1))
                .context("Use positive one-based source line numbers")?;
            ensure!(
                lines.get(index).is_some_and(|l| !l.trim().is_empty()),
                "Missing work package {key} source line"
            );
        }
    }
    Ok(())
}

/// Compatibility for untyped legacy cases identified by a body label.
pub(crate) fn legacy_acceptance_parent(
    records: &crate::records::Records,
    candidate: &crate::workspace::Document,
    citations: &[Value],
    lineage: &[crate::workspace::Document],
) -> Result<Option<crate::workspace::Document>> {
    let mut paths = crate::validation::scope_dependencies(records, candidate)?;
    paths.extend(
        citations
            .iter()
            .filter_map(|c| c["path"].as_str().map(str::to_owned)),
    );
    let mut pbis = records
        .active
        .iter()
        .filter(|d| d.kind == "pbi" && paths.contains(&d.path));
    let Some(pbi) = pbis.next() else {
        return Ok(None);
    };
    ensure!(
        pbis.next().is_none(),
        "Scoped test design requires an unambiguous acceptance item"
    );
    ensure!(
        citations
            .iter()
            .any(|c| c["path"] == pbi.path && c["sha256"] == pbi.hash),
        "Read and pin the current acceptance item {}",
        pbi.path
    );
    let m = &pbi.metadata;
    if !m["version"].is_null() {
        crate::records::positive_version(m)?;
    }
    ensure!(
        m["doc_status"] == "draft"
            && m["delivery_status"] == "proposed"
            && m["work_type"] == "feature",
        "Only proposed feature acceptance criteria can enter scoped test design"
    );
    for (field, parent) in [("satisfies", &lineage[0]), ("parents", &lineage[1])] {
        if field == "parents" && m["parents"].as_array().is_none_or(Vec::is_empty) {
            let parents = crate::traceability::product_parents(records, pbi)?;
            ensure!(
                parents.len() == 1 && parents[0].path == parent.path,
                "Ambiguous PRD parent"
            );
            continue;
        }
        let targets = records.targets(m.get(field), &[&parent.kind])?;
        ensure!(
            (field == "satisfies" || targets.len() == 1)
                && targets.iter().any(|t| t.path == parent.path)
                && m["sources"].as_array().is_some_and(|pins| pins
                    .iter()
                    .any(|pin| pin["resource"] == parent.path && pin["sha256"] == parent.hash)),
            "Acceptance item must retain the same current requirement and PRD"
        );
    }
    // Legacy cases identified their acceptance criteria in the body.
    let ids = regex::Regex::new(r"\bAC-[0-9]+\b")?;
    let available = crate::traceability::declared_criteria(&pbi.body);
    let used: BTreeSet<_> = ids.find_iter(&candidate.body).map(|m| m.as_str()).collect();
    ensure!(
        !used.is_empty() && used.iter().all(|ac| available.contains(*ac)),
        "Identify the acceptance criteria defined by the pinned PBI"
    );
    Ok(Some(pbi.clone()))
}

pub(crate) fn provisional_target(meta: &Value, path: &str) -> bool {
    matches!(meta["type"].as_str(), Some("plan" | "prd"))
        || standalone_discussion(meta, path)
        || (meta["type"] == "brd"
            && meta["doc_status"] == "draft"
            && path.starts_with("04_Requirements/"))
}

pub(crate) fn standalone_discussion(meta: &Value, path: &str) -> bool {
    meta["type"] == "delivery_plan"
        && meta["advisory_only"] == true
        && meta["parents"].as_array().is_some_and(|p| p.len() == 1)
        && path.starts_with("09_Operations/")
}

pub(crate) fn discussion_pair(meta: &Value, path: &str) -> bool {
    meta["type"] == "plan"
        && meta.get("forecast_version").is_none()
        && meta["parents"].as_array().is_some_and(|a| a.len() == 1)
        && (path.starts_with("04_Requirements/") || path.starts_with("09_Operations/"))
}

impl Packet {
    /// Version checks cover both the numbered sources and any archived
    /// originals. Only numbered sources are eligible for reviewer quotes.
    pub(crate) fn pins(&self) -> impl Iterator<Item = (&String, &String)> + Clone {
        self.sources
            .iter()
            .map(|s| (&s.path, &s.sha256))
            .chain(&self.archive_pins)
    }

    fn require_context_pins(
        records: &crate::records::Records,
        meta: &Value,
        citations: &[Value],
    ) -> Result<()> {
        for name in meta["contexts"].as_array().into_iter().flatten() {
            let doc = crate::validation::glossary_for(
                records,
                name.as_str().context("Invalid glossary context")?,
            )?
            .context("Unrecognized glossary context")?;
            ensure!(
                crate::validation::glossary_pinned(doc, citations)?,
                "Pin the applicable glossary record {}",
                doc.path
            );
        }
        Ok(())
    }

    pub fn prepare(w: &Workspace, args: &Value) -> Result<Self> {
        let (meta, _) = parse_note(tools::string(args, "content")?)?;
        ensure!(
            meta["type"] != "plan" || meta.get("forecast_version").is_none(),
            "Use the scoped package forecast only for an affected BRD; otherwise submit an ordinary draft plan"
        );

        let path = tools::string(args, "path")?;
        let candidate = w.prepare_draft(
            path,
            tools::string(args, "content")?,
            args["expected_hash"].as_str(),
            args["citations"].as_array().context("Missing citations")?,
        )?;
        Self::ordinary_candidate(w, args, candidate)
    }

    fn ordinary_candidate(w: &Workspace, args: &Value, candidate: String) -> Result<Self> {
        let (meta, _) = parse_note(&candidate)?;
        ensure!(
            meta.get("forecast_version").is_none() || meta["type"] != "plan",
            "A package forecast requires an affected BRD"
        );
        // Also recheck when applying previews created before this contract.
        // A byte-identical retry cannot commit and keeps its recorded basis.
        if matches!(
            meta["type"].as_str(),
            Some("brd" | "prd" | "requirement" | "pbi")
        ) && meta["contexts"].as_array().is_some_and(|a| !a.is_empty())
            && args["expected_hash"] != hash(candidate.as_bytes())
        {
            Self::require_context_pins(
                &crate::records::Records::for_edit(w)?,
                &meta,
                args["citations"].as_array().context("Missing citations")?,
            )?;
        }
        Self::from_candidate(w, args, candidate)
    }

    pub(crate) fn provisional(
        w: &Workspace,
        args: &Value,
        identity: &(String, String),
        first: Option<&crate::runtime::FirstDiscussion>,
        questions: &dyn crate::clarification::PlanQuestions,
    ) -> Result<Self> {
        let path = tools::string(args, "path")?;
        let citations = args["citations"].as_array().context("Missing citations")?;
        let candidate = w.prepare_review_candidate(
            path,
            tools::string(args, "content")?,
            args["expected_hash"].as_str(),
            citations,
        )?;
        Self::provisional_candidate(w, args, candidate, identity, first, questions)
    }

    // Structural preparation is final. An error here is never a reason
    // to try a different authority or a less restrictive review contract.
    pub(crate) fn document(
        w: &Workspace,
        args: &Value,
        session: &crate::runtime::Session,
    ) -> Result<(Self, bool)> {
        let path = tools::string(args, "path")?;
        let citations = args["citations"].as_array().context("Missing citations")?;
        let candidate = w.prepare_review_candidate(
            path,
            tools::string(args, "content")?,
            args["expected_hash"].as_str(),
            citations,
        )?;
        crate::draft_lifecycle::check_plan(w, path, &parse_note(&candidate)?.0)?;
        let blockers = crate::clarification::blockers(w, path, Some(&candidate), citations)?;
        if blockers.is_empty() {
            return Ok((Self::ordinary_candidate(w, args, candidate)?, false));
        }
        let (m, _) = parse_note(&candidate)?;
        let identity = (
            tools::string(&m, "id")?.to_owned(),
            tools::string(&m, "type")?.to_owned(),
        );
        ensure!(
            provisional_target(&m, path) || design_parent(&identity.1).is_some(),
            "Unresolved clarification blocks this draft: {}",
            blockers[0].path
        );
        let packet = Self::provisional_candidate(w, args, candidate, &identity, None, session)?;
        Ok((packet, true))
    }

    fn provisional_candidate(
        w: &Workspace,
        args: &Value,
        candidate: String,
        identity: &(String, String),
        first: Option<&crate::runtime::FirstDiscussion>,
        questions: &dyn crate::clarification::PlanQuestions,
    ) -> Result<Self> {
        let path = tools::string(args, "path")?;
        let citations = args["citations"].as_array().context("Missing citations")?;
        let (mut meta, mut body) = parse_note(&candidate)?;
        use crate::draft_lifecycle::{ConditionalPlan, conditional_plan};
        let purpose = conditional_plan(&meta, path);
        let standalone = if questions.ordinary_chat() {
            purpose == Some(ConditionalPlan::Discussion)
        } else {
            standalone_discussion(&meta, path)
        };
        let advisory = purpose == Some(ConditionalPlan::Proposal);
        if identity.1 == "plan"
            && (meta["advisory_only"] == true || meta.get("forecast_version").is_some())
        {
            ensure!(purpose.is_some(), "Expected an unassigned scoped plan");
        }
        if advisory || standalone {
            ensure!(
                path.starts_with("09_Operations/")
                    && (!w.path(path)?.exists() || (standalone && questions.ordinary_chat()))
                    && meta["doc_status"] == "draft"
                    && meta["workflow_status"].is_null()
                    && meta.get("forecast_version").is_none()
                    && meta["work_packages"].is_null()
                    && meta["owner"].is_null(),
                "Only a new unassigned advisory plan is eligible"
            );
            crate::records::positive_version(&meta)?;
        }
        let discussion = !questions.ordinary_chat()
            && ((discussion_pair(&meta, path) && w.path(path)?.exists())
                || (identity.1 == "brd"
                    && citations.iter().any(|c| {
                        c["path"].as_str().is_some_and(|p| {
                            p.starts_with("07_Decisions/QUESTION-")
                                && crate::records::read(w, p).is_ok_and(|q| {
                                    q.metadata["workflow_status"] == "open"
                                        && q.metadata["affected_ids"].as_array().is_some_and(
                                            |ids| ids.len() == 2 && ids.contains(&meta["id"]),
                                        )
                                })
                        })
                    })));
        ensure!(
            meta["id"] == identity.0
                && meta["type"] == identity.1
                && (standalone
                    || (identity.1 == "brd" && path.starts_with("04_Requirements/"))
                    || (design_parent(&identity.1).is_some()
                        && path.starts_with(match identity.1.as_str() {
                            "pbi" => "05_Backlog/",
                            "testcase" => "08_Verification/Cases/",
                            _ => "04_Requirements/",
                        })
                        && (questions.ordinary_chat() || !w.path(path)?.exists()))
                    || (identity.1 == "plan"
                        && (path.starts_with("09_Operations/")
                            || discussion && path.starts_with("04_Requirements/")))),
            "Provisional review requires the same BRD or planning draft identity"
        );
        if w.path(path)?.exists() {
            let (old, _) = parse_note(&w.read(path)?)?;
            ensure!(
                old["type"] == meta["type"],
                "Preserve the original provisional record type"
            );
        }
        // The IDs and record digests are application-owned. Readiness or routing
        // fields cannot be smuggled through front matter outside the unit review.
        let mut records = crate::records::Records::for_edit(w)?;
        // Preserve real document version and typed provenance. Valid inputs
        // do not have to remove their links to enter provisional review.
        if !meta["version"].is_null() {
            ensure!(
                meta["version"].as_u64().is_some_and(|v| v > 0),
                "Document version must be a positive integer"
            );
        }
        let pinned = |p: &str| citations.iter().any(|c| c["path"] == p);
        let package_plan = purpose == Some(ConditionalPlan::Packages);
        let mut pair = None;
        if let Some(pair) = first {
            let expected_kind = if path == pair.brd {
                "brd"
            } else {
                "delivery_plan"
            };
            ensure!(
                meta["type"] == expected_kind
                    && (expected_kind == "brd" || standalone)
                    && meta["id"].as_str()
                        == std::path::Path::new(path)
                            .file_stem()
                            .and_then(|s| s.to_str())
                    && meta["version"] == 1
                    && meta["workflow_status"].is_null()
                    && !discussion
                    && !w.path(path)?.exists(),
                "Use the exact first BRD or advisory delivery plan ID and version 1 without operational metadata"
            );
        }
        let lineage = if standalone {
            let parents = records.targets(meta.get("parents"), &["brd"])?;
            ensure!(
                parents.len() == 1
                    && first.is_none_or(|pair| parents[0].path == pair.brd)
                    && parents[0].path.starts_with("04_Requirements/")
                    && parents[0].metadata["doc_status"] == "draft"
                    && parents[0].metadata["baseline_id"].is_null()
                    && citations
                        .iter()
                        .any(|c| c["path"] == parents[0].path && c["sha256"] == parents[0].hash),
                "Pin one current unbaselined BRD draft"
            );
            crate::records::positive_version(&parents[0].metadata)?;
            parents
        } else if discussion {
            let prior = crate::records::read(w, path)?;
            ensure!(
                prior.kind == identity.1
                    && meta["doc_status"] == "draft"
                    && meta["workflow_status"].is_null(),
                "Preserve existing versioned discussion draft"
            );
            crate::records::positive_version(&meta)?;
            let (brd, plan) = if identity.1 == "plan" {
                let parents = records.targets(meta.get("parents"), &["brd"])?;
                ensure!(
                    parents.len() == 1
                        && pinned(&parents[0].path)
                        && (prior.metadata["parents"].is_null()
                            || prior.metadata["parents"] == meta["parents"]),
                    "Pin exactly one original BRD parent"
                );
                (parents[0].path.clone(), path.to_owned())
            } else {
                let linked = records
                    .active
                    .iter()
                    .filter(|r| {
                        r.kind == "plan"
                            && r.metadata["doc_status"] == "draft"
                            && records
                                .targets(r.metadata.get("parents"), &["brd"])
                                .is_ok_and(|ps| ps.len() == 1 && ps[0].path == path)
                    })
                    .collect::<Vec<_>>();
                ensure!(linked.len() == 1, "Expected one linked discussion plan");
                (path.to_owned(), linked[0].path.clone())
            };
            for p in [&brd, &plan] {
                let d = crate::records::read(w, p)?;
                ensure!(
                    d.metadata["doc_status"] == "draft" && d.metadata["baseline_id"].is_null(),
                    "Expected unbaselined drafts"
                );
                crate::records::positive_version(&d.metadata)?;
            }
            pair = Some((brd, plan));
            vec![]
        } else if package_plan {
            ensure!(
                !w.path(path)?.exists(),
                "Scoped package plan must be a new draft"
            );
            package_lines(w, &meta, citations)?;
            ensure!(
                body.trim() == package_forecast::REQUEST
                    && meta["title"] == package_forecast::TITLE,
                "Submit only the fixed conditional forecast heading; application renders all claims"
            );
            let parents = records.targets(meta.get("parents"), &["brd"])?;
            ensure!(
                parents.len() == 1
                    && citations
                        .iter()
                        .any(|c| c["path"] == parents[0].path && c["sha256"] == parents[0].hash),
                "Pin one versioned BRD parent for a package plan"
            );
            crate::records::positive_version(&parents[0].metadata)?;
            parents
        } else {
            // Resolve AC declarations against this revision just as the native
            // change audit does. A new label need not exist in the base.
            let proposed = crate::records::parse_document(path, &candidate)?;
            records.overlay(&proposed);
            crate::claims::lineage::design(&records, &proposed, citations)?
        };
        if !lineage.is_empty() {
            ensure!(
                meta["doc_status"] == "draft"
                    && (meta["workflow_status"].is_null() || meta["workflow_status"] == "draft"),
                "Only new design drafts can enter scoped review"
            );
        }
        let affected = lineage.last().map(|d| d.path.clone());
        let affected_path = affected.as_deref().unwrap_or(path);
        let crate::clarification::ProvisionalScope {
            roots,
            questions: pending,
            impact_only,
            advisory_pins,
        } = crate::clarification::provisional_questions(
            w,
            path,
            affected_path,
            &lineage,
            first
                .map(crate::clarification::Discussion::First)
                .or_else(|| {
                    pair.as_ref()
                        .map(|(b, p)| crate::clarification::Discussion::Existing(b, p))
                })
                .unwrap_or(crate::clarification::Discussion::Independent(questions)),
            &candidate,
            citations,
        )?;
        if pending.is_empty() && !impact_only.is_empty() {
            let mut packet = Self::ordinary_candidate(w, args, candidate)?;
            packet.impact_only = impact_only;
            return Ok(packet);
        }
        ensure!(
            !pending.is_empty(),
            "Pending scope changed; resubmit through ordinary review"
        );
        if package_plan {
            body = package_forecast::render(w, &meta, affected_path, &pending)?;
        }
        // Ordinary Chat has already verified the precise upstream segment per Question.
        for parent in lineage.iter().filter(|_| !questions.ordinary_chat()) {
            for (id, _, digest) in &pending {
                ensure!(
                    (identity.1 == "testcase"
                        && lineage.first().is_some_and(|p| p.kind == "pbi"
                            && p.metadata["sources"].as_array().is_some_and(|rows| rows
                                .iter()
                                .any(|v| v["resource"] == format!("07_Decisions/{id}.md")
                                    && v["sha256"] == *digest))))
                        || citations
                            .iter()
                            .any(|c| c["path"] == format!("07_Decisions/{id}.md")
                                && c["sha256"] == *digest),
                    "Pin the affected Question alongside its BRD"
                );
                ensure!(
                    parent.metadata["pending_decisions"]
                        .as_array()
                        .is_some_and(|entries| entries.iter().any(|entry| entry["id"] == *id
                            && entry["question_sha256"] == *digest
                            && entry["affected_path"] == affected_path)),
                    "Each upstream design record must already record this exact pending decision"
                );
            }
        }
        for doc in records.targets(meta.get("evidence").filter(|v| !v.is_null()), &["evidence"])? {
            ensure!(
                pinned(&doc.path),
                "Pin the actual EVD record {} alongside the original sources",
                doc.path
            );
        }
        Self::require_context_pins(&records, &meta, citations)?;
        for (key, value) in meta.as_object().context("Invalid metadata")? {
            if (standalone
                && matches!(
                    key.as_str(),
                    "advisory_only" | "parents" | "capacity_source"
                ))
                || (standalone
                    && matches!(key.as_str(), "capacity_question" | "capacity_observation")
                    && meta["capacity_source"].is_string())
                || (advisory && key == "advisory_only")
                || (discussion && identity.1 == "plan" && key == "parents")
                || (package_plan
                    && matches!(
                        key.as_str(),
                        "parents" | "work_packages" | "forecast_version" | "forecast_input"
                    ))
                || (identity.1 == "testcase" && key == "covers_ac")
                || (identity.1 == "pbi" && key == "ac_requirements")
            {
                continue;
            }
            if design_parent(&identity.1).is_some_and(|(field, _)| key == field)
                || identity.1 == "pbi" && key == "parents"
                || identity.1 == "requirement"
                    && key == "requirement_kind"
                    && matches!(value.as_str(), Some("FR" | "NFR"))
                || identity.1 == "pbi" && matches!(key.as_str(), "work_type" | "delivery_status")
            {
                continue;
            }
            if !matches!(
                key.as_str(),
                "id" | "type"
                    | "contexts"
                    | "evidence"
                    | "version"
                    | "title"
                    | "doc_status"
                    | "language"
                    | "sources"
                    | "basis"
                    | "evidence_paths"
                    | "evidence_ranges"
                    | "calculations"
                    | "calculation_proofs"
                    | "planning_refs"
                    | "pending_decisions"
                    | "workflow_status"
            ) {
                ensure!(
                    value.is_null() || value.as_array().is_some_and(Vec::is_empty),
                    "Leave {key} unset in provisional metadata; cite and review any supported facts in the body"
                );
            }
        }
        let entries: Vec<_> = pending
            .iter()
            .map(|(id, title, digest)| {
                let mut row = json!({"id":id,"question":title,"question_sha256":digest});
                match roots.get(id) {
                    Some(paths) if paths.len() > 1 => row["affected_paths"] = json!(paths),
                    paths => {
                        row["affected_path"] = json!(
                            paths
                                .and_then(|p| p.first())
                                .map_or(affected_path, String::as_str)
                        )
                    }
                }
                row
            })
            .collect();
        meta["pending_decisions"] = json!(entries);
        let (mut packet, text) = Self::candidate_with_links(
            w,
            args,
            crate::draft_lifecycle::prepare(
                w,
                path,
                args["expected_hash"].as_str(),
                crate::workspace::note(meta, &body)?,
            )?,
        )?;
        if advisory || standalone || first.is_some() {
            for (path, digest) in advisory_pins {
                let answer = packet
                    .resolved_answers
                    .get_mut(&path)
                    .filter(|a| a.question_sha256 == digest)
                    .context("Matching advisory decision changed or missing")?;
                answer.advisory_basis = advisory || standalone;
                answer.discussion_basis = first.is_some();
            }
        }
        if first.is_some() || discussion || advisory {
            ensure!(
                !packet.resolved_answers.is_empty(),
                "A verified conclusion section is required"
            );
        }
        packet.impact_only = impact_only;
        packet.plan_holds = plan_holds(&packet, &text, |path| questions.held_remainder(path))?;
        Ok(packet)
    }

    pub(crate) fn from_candidate(w: &Workspace, args: &Value, candidate: String) -> Result<Self> {
        Ok(Self::candidate_with_links(w, args, candidate)?.0)
    }

    fn candidate_with_links(
        w: &Workspace,
        args: &Value,
        candidate: String,
    ) -> Result<(Self, QuestionText)> {
        let path = tools::string(args, "path")?;
        let citations = args["citations"].as_array().context("Missing citations")?;
        let mut pending: VecDeque<(usize, String, String)> = citations
            .iter()
            .enumerate()
            .map(|(index, c)| {
                Ok((
                    index,
                    tools::string(c, "path")?.into(),
                    tools::string(c, "sha256")?.into(),
                ))
            })
            .collect::<Result<_>>()?;
        let mut sources: BTreeMap<String, Source> = BTreeMap::new();
        let mut resolved_answers = BTreeMap::new();
        let mut archive_pins = BTreeMap::new();
        let mut extractions = Vec::new();
        let mut extraction_ranges = BTreeMap::new();
        let records = std::cell::LazyCell::new(|| crate::records::Records::for_edit(w));
        // A retained repository claim already identifies immutable source
        // bytes. Follow that exact capture, never the live repository. A
        // revision still pins the EVD itself and reviews its original text.
        let retained = std::cell::LazyCell::new(|| -> Option<Value> {
            let prior = w.read(path).ok()?;
            let (before, _) = parse_note(&prior).ok()?;
            let (after, _) = parse_note(&candidate).ok()?;
            (before["id"] == after["id"]
                && before["type"] == after["type"]
                && before["evidence"] == after["evidence"])
                .then(|| before["evidence"].clone())
        });
        let mut bytes = candidate.len();
        while let Some((index, source_path, expected)) = pending.pop_front() {
            ensure!(
                !crate::claims::reserved(&source_path),
                "Claim snapshots are not evidence"
            );
            ensure!(
                !w.same_document(path, &source_path)?,
                "citations[{index}] leads back to the target {path}. A draft cannot establish its own source support. Use the target hash only in expected_hash and cite independent evidence, avoiding direct or transitive references back to {path}."
            );
            if let Some(previous) = sources.get(&source_path) {
                ensure!(
                    previous.sha256 == expected,
                    "Conflicting source versions: {source_path}.{}",
                    crate::freshness::hint(w, args)
                );
                continue;
            }
            crate::clarification::correction::ensure_current_source(w, &source_path)?;
            if crate::sources::document_archive(&source_path) {
                if let Some(previous) = archive_pins.get(&source_path) {
                    ensure!(previous == &expected, "Conflicting archive versions");
                    continue;
                }
                ensure!(
                    sources.len() + archive_pins.len() < 64,
                    "Too many grounding sources"
                );
                extractions.push(crate::source_navigation::archive_extraction(
                    w,
                    &source_path,
                    &expected,
                )?);
                archive_pins.insert(source_path, expected);
                continue;
            }
            if let Some(origin) = crate::source_navigation::passages(w, &source_path, &expected)? {
                extraction_ranges.insert(source_path.clone(), origin.lines);
                extractions.push((origin.asset, origin.digest));
            }
            let text = w.read(&source_path)?;
            let digest = hash(text.as_bytes());
            ensure!(
                digest == expected,
                "Source changed: {source_path}; review current evidence.{}",
                crate::freshness::hint(w, args)
            );
            bytes += text.len();
            ensure!(
                sources.len() + archive_pins.len() < 64 && bytes <= 256 * 1024,
                "Grounding packet exceeds 64 sources or 256 KiB; narrow the draft and evidence scope. Nothing was truncated"
            );
            // Follow versioned provenance rather than trusting a generated intermediary.
            if !crate::clarification::is_captured_input(&source_path)
                && let Ok((meta, _)) = parse_note(&text)
            {
                // Immutable snapshot bytes can still match after a newer sync.
                // Recheck managed evidence on every rebuild, including transitive
                // citations, without adding the latest snapshot to the fingerprint.
                if meta["type"] == "evidence"
                    && !meta["repo_id"].is_null()
                    && crate::records::MANAGED
                        .iter()
                        .any(|root| std::path::Path::new(&source_path).starts_with(root))
                {
                    let origin_index = index;
                    let index = records
                        .as_ref()
                        .map_err(|_| anyhow::anyhow!("Cannot verify repository evidence scope"))?;
                    let claim = index.by_id(tools::string(&meta, "id")?)?;
                    ensure!(
                        claim.path == source_path && claim.hash == digest,
                        "Repository evidence changed"
                    );
                    let origins =
                        crate::source_navigation::evidence_originals(index, claim, citations)?;
                    if citations
                        .iter()
                        .any(|c| c["path"] == claim.path && c["sha256"] == claim.hash)
                        && retained
                            .as_ref()
                            .and_then(Value::as_array)
                            .is_some_and(|links| {
                                links.iter().filter_map(Value::as_str).any(|raw| {
                                    crate::traceability::reference(index, raw)
                                        .is_ok_and(|(t, _)| t.path == claim.path)
                                })
                            })
                    {
                        for (path, sha) in origins {
                            pending.push_back((origin_index, path, sha));
                        }
                    }
                }
                if meta.get("clarification_schema").is_some() && meta.get("answer_path").is_some() {
                    let document = crate::records::read(w, &source_path)?;
                    crate::clarification::answer(w, &document)?;
                    let answer_path = tools::string(&meta, "answer_path")?;
                    let id = tools::string(&meta, "id")?;
                    let locator = format!("{answer_path}#{id}");
                    if source_path == format!("07_Decisions/{id}.md")
                        && document.kind == "question"
                        && meta["clarification_schema"] == crate::clarification::PROFILE
                        && meta["workflow_status"] == "resolved"
                        && meta["resolution"] == locator
                        && answer_path.starts_with("01_Sources/Assets/CLARIFICATION-")
                    {
                        resolved_answers.insert(
                            source_path.clone(),
                            ResolvedAnswer {
                                advisory_basis: false,
                                discussion_basis: false,
                                question_sha256: digest.clone(),
                                answer_path: answer_path.into(),
                                answer_sha256: tools::string(&meta, "answer_sha256")?.into(),
                                question_id: id.into(),
                                locator,
                            },
                        );
                    }
                    pending.push_back((
                        index,
                        tools::string(&meta, "answer_path")?.into(),
                        tools::string(&meta, "answer_sha256")?.into(),
                    ));
                }
                for link in meta
                    .get("sources")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let (Some(p), Some(h)) = (link["resource"].as_str(), link["sha256"].as_str())
                    {
                        // The approved draft is scope, not independent evidence.
                        // Only terminate a verified direct adoption back-edge.
                        // Downstream packets still inspect the adopted document.
                        if meta["type"] == "decision"
                            && meta["workflow_status"] == "accepted"
                            && let Ok(r) = records.as_ref()
                            && let Some(decision) = r
                                .active
                                .iter()
                                .find(|d| d.path == source_path && d.hash == digest)
                            && let Some(target) = r.active.iter().find(|d| d.path == p)
                        {
                            if p == path {
                                let proposed = crate::records::parse_document(path, &candidate)?;
                                if (target.hash == h || target.hash == proposed.hash)
                                    && crate::traceability::adoption::adopted(
                                        r, decision, &proposed,
                                    )
                                {
                                    continue;
                                }
                            } else if crate::traceability::adoption::adopted(r, decision, target) {
                                pending.push_back((index, p.into(), target.hash.clone()));
                                continue;
                            }
                        }
                        pending.push_back((index, p.into(), h.into()));
                    }
                }
            }
            sources.insert(
                source_path.clone(),
                Source {
                    path: source_path,
                    sha256: digest,
                    content: text,
                },
            );
        }
        for (text, sha) in extractions {
            ensure!(
                sources.get(&text).is_some_and(|s| s.sha256 == sha)
                    || archive_pins.get(&text) == Some(&sha),
                "Pin the current extraction {text} alongside its archive"
            );
        }
        ensure!(!sources.is_empty(), "Grounding needs source evidence");
        let (meta, body) = parse_note(&candidate)?;
        for pin in meta["evidence_ranges"].as_array().into_iter().flatten() {
            if let Some(spans) = pin["path"]
                .as_str()
                .and_then(|key| extraction_ranges.get(key))
            {
                crate::source_navigation::require_passage(spans, pin)?;
            }
        }
        if meta["type"] == "requirement" {
            requirement_evidence(
                &crate::records::Records::for_edit(w)?,
                &crate::records::parse_document(path, &candidate)?,
            )?;
        }
        let text = check_question_links(w, path, &body, &sources)?;
        let packet = Self {
            contract: Contract::Original,
            authoring_sha256: None,
            authoring_version: None,
            plan_holds: vec![],
            task_request: None,
            impact_only: BTreeMap::new(),
            resolved_answers,
            delivery_focused: w.delivery_focused()?,
            document_language: w.language()?,
            path: path.into(),
            candidate_sha256: hash(candidate.as_bytes()),
            units: review_units(&candidate)?,
            retained: Vec::new(),
            partial_line: None,
            candidate,
            sources: sources.into_values().collect(),
            inherited: Vec::new(),
            reviewed_ac_lines: BTreeMap::new(),
            archive_pins,
            planning_revision: None,
            extraction_ranges,
        };
        check_upstream_pins(w, &meta, &packet, citations)?;
        Ok((packet, text))
    }
    // Use the same canonical, pinned question/asset pair as independent_quote.
    // The two HTML delimiters are navigation, never part of a decision.
    pub(crate) fn claim_decision(&self, e: &Support) -> Option<Value> {
        let i = self
            .sources
            .iter()
            .position(|s| s.path == e.path && Some(&s.sha256) == e.sha256.as_ref())?;
        let b = self.decision_bodies().into_iter().find(|b| {
            b.source_id == i + 1
                && b.start_line <= e.start_line.unwrap_or(0)
                && e.end_line.unwrap_or(usize::MAX) <= b.end_line
        })?;
        let (q, a) = self
            .resolved_answers
            .iter()
            .find(|(_, a)| a.question_id == b.question_id)?;
        Some(
            json!({"id":b.question_id,"path":q,"sha256":a.question_sha256,"start_line":b.start_line,"end_line":b.end_line}),
        )
    }
    pub(crate) fn covers_decision(&self, e: &Value) -> bool {
        let Ok(edge) = serde_json::from_value::<Support>(
            json!({"path":e["path"],"quote":"","sha256":e["sha256"],"start_line":e["start_line"],"end_line":e["end_line"]}),
        ) else {
            return false;
        };
        self.claim_decision(&edge)
            .is_some_and(|decision| e["decision"] == decision)
    }
    fn decision_bodies(&self) -> Vec<DecisionBody> {
        self.resolved_answers
            .iter()
            .filter_map(|(path, a)| {
                self.sources
                    .iter()
                    .find(|s| s.path == *path && s.sha256 == a.question_sha256)?;
                let (i, source) = self
                    .sources
                    .iter()
                    .enumerate()
                    .find(|(_, s)| s.path == a.answer_path && s.sha256 == a.answer_sha256)?;
                let lines =
                    crate::clarification::conclusion_lines(&source.content, &a.question_id).ok()?;
                let start_line = lines.start;
                let end_line = lines.end - 1;
                Some(DecisionBody {
                    source_id: i + 1,
                    question_id: a.question_id.clone(),
                    start_line,
                    end_line,
                    advisory_basis: a.advisory_basis,
                })
            })
            .collect()
    }

    // The reviewer judges meaning. We verify that the named unit actually
    // has support inside this Question's decision, even on shared assets.
    pub(crate) fn applied_unit(
        &self,
        review: &Review,
        question: &crate::workspace::Document,
    ) -> Option<usize> {
        let answer = self.resolved_answers.get(&question.path)?;
        if answer.question_sha256 != question.hash
            || !matches!(review.decision, Decision::Supported)
        {
            return None;
        }
        let body = self
            .decision_bodies()
            .into_iter()
            .find(|b| b.question_id == answer.question_id)?;
        review
            .assessments
            .iter()
            .find(|a| {
                a.classification == Classification::Supported
                    && a.applies_decisions.contains(&answer.question_id)
                    && a.evidence.iter().any(|e| {
                        e.path == answer.answer_path
                            && e.sha256.as_ref() == Some(&answer.answer_sha256)
                            && e.start_line.is_some_and(|n| n >= body.start_line)
                            && e.end_line.is_some_and(|n| n <= body.end_line)
                    })
            })
            .map(|a| a.unit_id)
    }

    fn original_quote(&self, e: &Support) -> bool {
        (crate::claims::primary(&e.path)
            || self.extraction_ranges.get(&e.path).is_some_and(|spans| {
                e.start_line
                    .zip(e.end_line)
                    .is_some_and(|(lo, hi)| crate::source_navigation::covers(spans, lo, hi))
            }))
            && self.independent_quote(e, false)
    }

    fn independent_quote(&self, e: &Support, require_advisory_basis: bool) -> bool {
        if !require_advisory_basis
            && self.partial_line.as_ref().is_some_and(|(p, n, t)| {
                e.path == *p && e.start_line == Some(*n) && e.end_line == Some(*n) && e.quote == *t
            })
        {
            return true;
        }
        let path = e.path.as_str();
        let quote = e.quote.as_str();
        let Some(source) = self.sources.iter().find(|s| s.path == path) else {
            return false;
        };
        if !source.requires_decision_span() {
            return true;
        }
        self.resolved_answers.iter().any(|(question_path, answer)| {
            if require_advisory_basis && !answer.advisory_basis {
                return false;
            }
            let pinned = |path: &str, digest: &str| {
                self.sources
                    .iter()
                    .find(|source| source.path == path && source.sha256 == digest)
            };
            let Some(asset) = pinned(&answer.answer_path, &answer.answer_sha256) else {
                return false;
            };
            pinned(question_path, &answer.question_sha256).is_some()
                && ((path == answer.answer_path
                    && crate::clarification::conclusion_section(
                        &asset.content,
                        &answer.question_id,
                    )
                    .is_ok_and(|decision| {
                        crate::clarification::conclusion_lines(&asset.content, &answer.question_id)
                            .is_ok_and(|lines| {
                                e.start_line.is_some_and(|n| lines.contains(&n))
                                    && e.end_line.is_some_and(|n| lines.contains(&n))
                            })
                            && decision.contains(quote)
                    }))
                    || (path == question_path
                        && self
                            .sources
                            .iter()
                            .find(|s| s.path == path)
                            .is_some_and(|s| {
                                s.content
                                    .lines()
                                    .skip(1)
                                    .take_while(|l| *l != "---")
                                    .position(|l| l == quote)
                                    .map(|i| i + 2)
                                    == e.start_line
                            })
                        && quote == format!("resolution: \"{}\"", answer.locator)))
        })
    }

    // Only the application-owned revision sets partial_line.
    // Locate its suffix by position, even when earlier units repeat the text.
    pub(crate) fn bind_risk_basis(&mut self, key: &str, question_hash: &str) -> Result<()> {
        let (meta, _) = parse_note(&self.candidate)?;
        if !standalone_discussion(&meta, &self.path) {
            return Ok(());
        }
        // Renew the conditional premise only for the split publication
        // verified by estimate_update for this exact existing plan.
        let (_, _, _, source, line) = self.risk_suffix()?;
        let bodies = self.decision_bodies();
        let answer = self
            .resolved_answers
            .get_mut(key)
            .context("Require the published split estimate on this plan")?;
        ensure!(
            answer.question_sha256 == question_hash
                && bodies.iter().any(|b| b.question_id == answer.question_id
                    && b.source_id == source
                    && b.start_line == line
                    && b.end_line == line),
            "Require the exact expected-effort section for this plan"
        );
        answer.advisory_basis = true;
        Ok(())
    }

    fn risk_suffix(&self) -> Result<(&Unit, &Unit, &Unit, usize, usize)> {
        let (path, line, text) = self
            .partial_line
            .as_ref()
            .context("Missing partial estimate")?;
        let [.., heading, expected, pending] = self.units.as_slice() else {
            anyhow::bail!("Incomplete risk supplement");
        };
        let (meta, _) = parse_note(&self.candidate)?;
        ensure!(
            meta["type"] == "delivery_plan"
                && heading.text == format!("## {}", risk_heading(&self.document_language))
                && expected.text == *text
                && meta["pending_decisions"][0]["question"] == pending.text,
            "Risk supplement differs from the reviewed projection"
        );
        let index = self
            .sources
            .iter()
            .position(|s| &s.path == path)
            .context("Missing partial estimate source")?;
        // The notice must exactly reproduce the pinned unresolved state. It
        // cannot be used as independent support for a number or commitment.
        let source = &self.sources[index];
        ensure!(
            hash(source.content.as_bytes()) == source.sha256
                && source.content.lines().any(|l| l == pending.text),
            "Risk supplement unit {} differs from the pinned pending notice",
            pending.id
        );
        ensure!(
            line.checked_sub(1)
                .and_then(|n| self.sources[index].content.lines().nth(n))
                == Some(text.as_str()),
            "Missing confirmed expected effort line"
        );
        Ok((heading, expected, pending, index + 1, *line))
    }

    pub(crate) fn first_discussion(&self) -> bool {
        self.resolved_answers
            .values()
            .any(|answer| answer.discussion_basis)
    }

    pub fn policy(&self) -> String {
        self.render_policy(&CURRENT)
    }

    fn render_policy(&self, text: &PolicyText) -> String {
        if self.contract.document() {
            return document::policy(self);
        }
        let metadata = parse_note(&self.candidate).ok().map(|(m, _)| m);
        let meta = metadata.as_ref().unwrap_or(&Value::Null);
        let kind = meta["type"].as_str();
        let provisional = meta.get("pending_decisions").is_some();
        let standalone = provisional && standalone_discussion(meta, &self.path);
        let mut policy = text.grounding.to_owned();
        policy.push_str(text.lineage);
        if provisional {
            policy.push_str(text.pending);
        }
        match kind {
            Some("brd" | "delivery_plan") => policy.push_str(text.independent),
            Some("pbi" | "testcase") => policy.push_str(text.product),
            _ => {}
        }
        if self.first_discussion() {
            policy.push_str(text.first_discussion);
        }
        if self.partial_line.is_some() {
            if standalone {
                policy.push_str(text.capacity);
            }
            policy.push_str(text.risk);
        } else if standalone && self.resolved_answers.is_empty() {
            policy.push_str(include_str!("../resources/prompts/reviewer/unanswered.md"));
        } else if standalone {
            policy.push_str(text.windows);
        }
        if kind == Some("plan") && meta["advisory_only"] == true {
            policy.push_str(text.advisory);
        }
        if provisional
            && kind.and_then(design_parent).is_some()
            && (kind != Some("testcase") || text.testcase.is_empty())
        {
            policy.push_str(text.design);
        }
        if kind == Some("testcase") {
            policy.push_str(text.testcase);
        }
        if kind == Some("plan") && meta["forecast_version"] == 1 {
            policy.push_str(text.packages);
        }
        if self.sources.iter().any(Source::requires_decision_span) {
            policy.push_str(text.question);
        }
        if self.delivery_focused {
            policy.push('\n');
            policy.push_str(text.delivery);
            policy.push_str(text.delivery_focused);
        }
        policy
    }
    pub fn spec(&self) -> ToolSpec {
        let mut schema = self.authorization_spec();
        let decisions: Vec<_> = self
            .decision_bodies()
            .into_iter()
            .map(|b| b.question_id)
            .collect();
        if !decisions.is_empty() {
            schema.parameters["properties"][self.contract.rows()]["items"]["properties"]["applies_decisions"] = json!({
                "description":self.frozen_standard().map_or(tool_text!(review.applies_decisions),|f|f.adoption.as_str()),
                "type":"array","uniqueItems":true,"maxItems":64,"items":{"type":"string","enum":decisions}
            });
        }
        schema
    }

    // Adoption annotations cannot authorize a save. Keep them out of the
    // authorization schema digest. Policy and packet changes require fresh review.
    fn authorization_spec(&self) -> ToolSpec {
        if let Some(frozen) = self.frozen_standard() {
            return frozen.schema.clone();
        }
        let mut schema = spec();
        if self.contract == Contract::DocumentV3 {
            return findings::current_schema(schema);
        }
        if self.contract == Contract::DocumentV2 {
            return document::schema(schema);
        }
        if self.delivery_focused {
            schema.parameters["properties"]["decision_impact"] =
                crate::clarification::impact_schema();
            // The isolated reviewer has evidence but no operator conversation.
            schema.parameters["properties"]["decision_impact"]["enum"] =
                json!(["decision", "incidental_management"]);
            let impact =
                json!({"type":"string","enum":["decision","incidental_management","wording"]});
            let finding = &mut schema.parameters["properties"]["findings"]["items"]["properties"];
            finding["decision_impact"] = impact;
        }
        schema
    }
    /// The canonical packet retains paths and content pins. Only the wire copy
    /// needs short identifiers, ordered by the prepared source inventory.
    pub(crate) fn wire(&self) -> Result<Value> {
        self.wire_for(&CURRENT)
    }

    fn wire_for(&self, text: &PolicyText) -> Result<Value> {
        let mut packet = serde_json::to_value(self)?;
        if !self.retained.is_empty() {
            packet["retained"] = json!(self.retained.iter().map(|a| a.unit_id).collect::<Vec<_>>());
            packet["units"]
                .as_array_mut()
                .unwrap()
                .retain(|u| !self.retained.iter().any(|a| a.unit_id == u["id"]));
        }
        let bodies = self.decision_bodies();
        let meta = parse_note(&self.candidate)?.0;
        // Derive scope from the same pinned records as citation validation.
        // The author cannot promote an open Question through candidate metadata.
        let mut published = Vec::new();
        let mut context_only = Vec::new();
        let mut held = Vec::new();
        for (i, source) in self
            .sources
            .iter()
            .enumerate()
            .filter(|(_, s)| s.question_context())
        {
            let Ok((question, _)) = parse_note(&source.content) else {
                continue;
            };
            let row = json!({
                "question_source_id": i+1, "id": question["id"],
                "scope": question["blocking_scope"], "affected_paths": question["affected_paths"],
                "affected_ids": question["affected_ids"]
            });
            if self.resolved_answers.get(&source.path).is_some_and(|a| {
                a.question_sha256 == source.sha256
                    && bodies.iter().any(|b| b.question_id == a.question_id)
            }) {
                published.push(row);
            } else {
                if question["workflow_status"] == "open"
                    && question["id"].is_string()
                    && meta["pending_decisions"].as_array().is_some_and(|items| {
                        items.iter().any(|q| {
                            q["id"] == question["id"] && q["question_sha256"] == source.sha256
                        })
                    })
                {
                    held.push(question["id"].clone());
                }
                context_only.push(row);
            }
        }
        packet["decision_scope"] = json!({
            "target": self.path,
            "kind": meta["type"],
            "published_with_decision_bodies": published,
            "context_only_no_authority": context_only,
            "held_question_ids": held
        });
        if !bodies.is_empty() {
            packet["decision_bodies"] = json!(bodies);
            packet["decision_citation_rule"] =
                json!(if let Some(frozen) = self.frozen_standard() {
                    frozen.decision_citation.as_str()
                } else {
                    text.decision_citation
                });
        }
        if matches!(
            self.authoring_version,
            Some(12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
        ) && meta.get("calculation_proofs").is_some()
        {
            if matches!(
                self.authoring_version,
                Some(15 | 16 | 17 | STANDARD_VERSION)
            ) {
                let bindings = calculations::bindings(self, &meta)?;
                packet["calculation_premises"] = json!(bindings);
                if matches!(self.authoring_version, Some(16 | 17 | STANDARD_VERSION)) {
                    for (id, binding) in bindings {
                        let def = &meta["calculation_proofs"][binding.calculation]["definition"];
                        packet["calculation_premises"][id.to_string()]["required_input"] = json!(
                            eligibility::required_input(self, &meta, id, def)
                                .map(|(i, e)| json!({"source_id":i+1,"line":e.start_line}))
                        );
                    }
                }
            }
            packet["verified_calculations"] = meta["calculation_proofs"].clone();
            packet["units"].as_array_mut().unwrap().retain(|u| {
                calculations::generated(&meta, u["id"].as_u64().unwrap() as usize).is_none()
            });
        } else if let Some(a) = self.allocation(&meta) {
            // Do not juxtapose a nominal all-period total with an
            // independently scoped, calendar-bound expression.
            if matches!(
                self.authoring_version,
                Some(15 | 16 | 17 | STANDARD_VERSION)
            ) {
                let mut background = a.data;
                background.as_object_mut().unwrap().remove("calculation");
                packet["planning_context"] = background;
            } else {
                packet["allocation_capacity"] = a.data;
            }
        }
        let capacity_source = meta["capacity_source"].as_str();
        for (i, source) in packet["sources"]
            .as_array_mut()
            .context("Missing source inventory")?
            .iter_mut()
            .enumerate()
        {
            source["source_id"] = json!(i + 1);
            if self.contract.document() {
                let ranges = self.eligible_ranges(i, &meta);
                if matches!(
                    self.authoring_version,
                    Some(15 | 16 | 17 | STANDARD_VERSION)
                ) {
                    let s = &self.sources[i];
                    let direct = crate::claims::primary(&s.path)
                        || self.extraction_ranges.contains_key(&s.path);
                    source["independent_ranges"] = if direct { json!(ranges) } else { json!([]) };
                }
                if matches!(self.authoring_version, Some(16 | 17 | STANDARD_VERSION)) {
                    source["inherited_lines"] = eligibility::inherited(self, i, &ranges);
                }
                source["eligible_ranges"] = json!(ranges);
            }
            source.as_object_mut().unwrap().remove("content");
            source["numbered_lines"] = json!(
                self.sources[i]
                    .content
                    .lines()
                    .enumerate()
                    .map(|(n, line)| {
                        // This label is display metadata only. Evidence decoding uses
                        // the original pinned bytes, including interior blank rows.
                        if line.trim().is_empty() {
                            format!("{}: [blank row; not evidence]", n + 1)
                        } else {
                            format!("{}: {line}", n + 1)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
        if let Some(path) = capacity_source {
            let (i, src) = self
                .sources
                .iter()
                .enumerate()
                .find(|(_, s)| s.path == path)
                .context("Missing capacity scenario")?;
            let (_, _, lo, hi) =
                crate::planning::discussion_input(&meta, &src.content, &self.document_language)?;
            let instruction = match self.frozen_standard() {
                Some(frozen) => frozen.capacity_review.as_str(),
                None if self.authoring_version.is_some() => {
                    "Use required_range verbatim for the final unit."
                }
                None => text.capacity_review,
            };
            packet["capacity_review"] = json!({"unit_id":self.units.len(),"source":path,"source_id":i+1,"start_line":lo,"end_line":hi,"required_range":{"source_id":i+1,"start_line":lo,"end_line":hi},"instruction":instruction});
        }
        if self.partial_line.is_some() {
            let (heading, expected, pending, source, line) = self.risk_suffix()?;
            let outcome = if self.contract == Contract::DocumentV3 {
                "status"
            } else {
                "classification"
            };
            packet["risk_supplement"] = json!([
                {"unit_id":heading.id,(outcome):"structural","evidence":[]},
                {"unit_id":expected.id,(outcome):"supported","evidence":[{"source_id":source,"start_line":line,"end_line":line}]},
                {"unit_id":pending.id,(outcome):"unknown","evidence":[]}
            ]);
        }
        Ok(packet)
    }
    pub fn fingerprint(&self) -> Result<String> {
        self.digest_with(&CURRENT)
    }

    // For completed saves and durably confirmed source journals only.
    pub(crate) fn matches_recorded_digest(&self, digest: &str) -> Result<bool> {
        Ok(self.fingerprint()? == digest || self.matches_previous_digest(digest)?)
    }

    pub(crate) fn matches_previous_digest(&self, digest: &str) -> Result<bool> {
        Ok(self.previous_policy(digest)?.is_some())
    }

    // Recognition and replay share one registry. Policies predating reviewed
    // ACs cannot authenticate a packet containing those bindings.
    fn previous_policy(&self, digest: &str) -> Result<Option<historical::Family>> {
        if self.contract.document() {
            return Ok(None);
        }
        use historical::Family::*;
        let metadata = parse_note(&self.candidate).ok().map(|(m, _)| m);
        let kind = metadata.as_ref().and_then(|m| m["type"].as_str());
        let tc = kind == Some("testcase");
        for family in [
            BeforeOpenChoice,
            StageTwoFinal,
            StageTwo,
            StageOne,
            Released029,
        ] {
            let applicable = match family {
                BeforeOpenChoice => {
                    matches!(kind, Some("brd" | "delivery_plan"))
                        && self.reviewed_ac_lines.is_empty()
                }
                StageTwoFinal => tc || self.reviewed_ac_lines.is_empty(),
                StageTwo => tc,
                StageOne | Released029 => self.reviewed_ac_lines.is_empty(),
            };
            if applicable && self.digest_with(family.text())? == digest {
                return Ok(Some(family));
            }
        }
        Ok(None)
    }

    fn digest_with(&self, text: &PolicyText) -> Result<String> {
        if self.contract.document() {
            self.verify_standard()?;
            let spec = self.spec();
            return Ok(hash(&serde_json::to_vec(
                &json!({"policy":self.policy(),"packet":self.wire()?,"schema":spec.parameters,"description":spec.description}),
            )?));
        }
        Ok(hash(
            serde_json::to_vec(
                &json!({"policy":self.render_policy(text),"packet":self.wire_for(text)?,"schema":self.authorization_spec().parameters}),
            )?
            .as_slice(),
        ))
    }
    pub fn ensure_current(&self, w: &Workspace, args: &Value) -> Result<()> {
        ensure!(
            self.fingerprint()? == Self::prepare(w, args)?.fingerprint()?,
            "Draft, source or language changed during grounding review; reread before writing"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Supported,
    ReviseDraft,
    NeedsClarification,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objection: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_anchor: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correction: Option<String>,
    /// Absent on historical observations predating unit-bound findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_id: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_impact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
    pub claim: String,
    pub reason: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Support {
    pub path: String,
    pub quote: String,
    // Historical reviews stored only path and quote. Never infer their positions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Classification {
    Supported,
    Unknown,
    Structural,
    NeedsClarification,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assessment {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applies_decisions: Vec<String>,
    pub unit_id: usize,
    pub classification: Classification,
    pub rationale: String,
    pub evidence: Vec<Support>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_impact: Option<String>,
    pub decision: Decision,
    pub checked_sources: Vec<String>,
    #[serde(default)]
    pub assessments: Vec<Assessment>,
    pub findings: Vec<Finding>,
    pub question: String,
    pub body: String,
}
impl Finding {
    fn wording(&self) -> bool {
        matches!(
            self.decision_impact.as_deref(),
            Some("wording" | "incidental_management")
        )
    }
}
impl Review {
    /// One draft path is the only scope the isolated reviewer knows.
    pub(crate) fn question_round(&self, path: &str) -> Value {
        let mut items: Vec<Value> = Vec::new();
        for finding in &self.findings {
            if finding.deferred_until.is_some() || finding.wording() {
                continue;
            }
            let question = finding.question.as_deref().unwrap_or(&self.question).trim();
            let body = if self.findings.len() == 1 && finding.question.is_none() {
                self.body.clone()
            } else {
                format!("{}\n\n{}", finding.claim, finding.reason)
            };
            if let Some(existing) = items.iter_mut().find(|item| item["question"] == question) {
                existing["body"] =
                    json!(format!("{}\n\n{body}", existing["body"].as_str().unwrap()));
                continue;
            }
            let mut item = json!({"question":question,"body":body,"decision_impact":"decision","blocking_scope":"records","affected_paths":[path]});
            if let Some(suggestion) = &finding.suggestion {
                item["suggestion"] = json!(suggestion);
            }
            items.push(item);
        }
        let mut ready = items.into_iter();
        let mut first = ready
            .next()
            .expect("validated clarification has a ready question");
        first["related"] = Value::Array(ready.collect());
        first
    }
}

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "submit_grounding_review".into(),
        description: tool_text!(review.submit_grounding_review).into(),
        parameters: json!({"type":"object","additionalProperties":false,
        "required":["decision","checked_sources","assessments","findings","question","body"],
        "properties":{
            "decision":{"type":"string","enum":["supported","revise_draft","needs_clarification"]},
            "checked_sources":{"type":"array","description":tool_text!(review.checked_sources),"minItems":1,"maxItems":64,"uniqueItems":true,"items":{"type":"integer","minimum":1,"maximum":64}},
            "assessments":{"type":"array","description":tool_text!(review.assessments),"minItems":1,"maxItems":256,"items":{
                "type":"object","additionalProperties":false,"required":["unit_id","classification","rationale","evidence"],"properties":{
                    "unit_id":{"type":"integer","minimum":1,"maximum":256},
                    "classification":{"type":"string","enum":["supported","unknown","structural","needs_clarification"]},
                    "rationale":{"type":"string","minLength":1,"maxLength":3000},
                    "evidence":{"type":"array","maxItems":16,"items":{"type":"object","additionalProperties":false,"required":["source_id","start_line","end_line"],"properties":{"source_id":{"type":"integer","minimum":1,"maximum":64},"start_line":{"type":"integer","minimum":1},"end_line":{"type":"integer","minimum":1}}}}
                }
            }},
            "findings":{"type":"array","maxItems":256,"items":{"type":"object","additionalProperties":false,"required":["unit_id","reason"],"properties":{"decision_impact":{"type":"string","enum":["wording","decision"],"description":tool_text!(review.finding_decision_impact)},"question":{"type":"string","minLength":1,"maxLength":3000},"deferred_until":{"type":"string","minLength":1,"maxLength":3000},"suggestion":{"type":"string","minLength":1,"maxLength":3000},"unit_id":{"type":"integer","minimum":1,"maximum":256},"reason":{"type":"string","minLength":1,"maxLength":3000}}}},
            "question":{"type":"string","maxLength":3000},
            "body":{"type":"string","maxLength":16000}
        }}),
    }
}
/// Byte positions in the original source, excluding only the final line terminator.
/// Keep interior CRLF and blank lines unchanged. Like str::lines, no phantom final row.
fn line_offsets(content: &str) -> Vec<std::ops::Range<usize>> {
    let mut offset = 0;
    content
        .split_inclusive('\n')
        .map(|raw| {
            let start = offset;
            offset += raw.len();
            let text = raw
                .strip_suffix('\n')
                .map_or(raw, |l| l.strip_suffix('\r').unwrap_or(l));
            start..start + text.len()
        })
        .collect()
}

#[derive(Debug)]
enum ContractConflict {
    HeldPlan(Vec<usize>),
    PartialOverlap(usize, usize),
    PlanningOnly(Vec<usize>),
    EmptySupport(Vec<usize>),
    BlankRows(Vec<(usize, usize, usize, usize)>),
    RiskShape(Vec<String>),
    DecisionLines(Vec<String>),
    ScenarioSpan(usize, usize, usize, usize),
    Unknown(Vec<usize>),
    Roster(Vec<usize>),
    Disposition(Vec<usize>),
}
impl std::fmt::Display for ContractConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HeldPlan(ids) => write!(
                f,
                "Explicitly retain the outstanding decision as unknown. Check linked scope units {ids:?} in plan_holds. For each hold classify a separate unresolved unit unknown with empty evidence and omit applies_decisions. If mixed with an assertion, request author revision. Keep independent supported decisions separate."
            ),
            Self::PartialOverlap(unit, source) => write!(
                f,
                include_str!("../resources/prompts/reviewer/repair-overlap.md"),
                unit = unit,
                source = source
            ),
            Self::PlanningOnly(ids) => write!(
                f,
                include_str!("../resources/prompts/reviewer/repair-planning.md"),
                ids = ids
            ),
            Self::EmptySupport(ids) => write!(
                f,
                include_str!("../resources/prompts/reviewer/repair-support.md"),
                ids = ids
            ),
            Self::BlankRows(rows) => write!(
                f,
                include_str!("../resources/prompts/reviewer/repair-blank.md"),
                rows = rows
            ),
            Self::RiskShape(rows) => write!(
                f,
                include_str!("../resources/prompts/reviewer/repair-risk.md"),
                rows = rows.join(". ")
            ),
            Self::ScenarioSpan(unit, source, lo, hi) => write!(
                f,
                include_str!("../resources/prompts/reviewer/repair-scenario.md"),
                unit = unit,
                source = source,
                lo = lo,
                hi = hi
            ),
            Self::DecisionLines(rows) => write!(
                f,
                include_str!("../resources/prompts/reviewer/repair-decision.md"),
                rows = rows.join("; ")
            ),
            Self::Unknown(ids) => write!(
                f,
                include_str!("../resources/prompts/reviewer/repair-unknown.md"),
                ids = ids
            ),
            Self::Roster(ids) => write!(
                f,
                include_str!("../resources/prompts/reviewer/repair-roster.md"),
                ids = ids
            ),
            Self::Disposition(ids) => write!(
                f,
                include_str!("../resources/prompts/reviewer/repair-disposition.md"),
                ids = ids
            ),
        }
    }
}
impl std::error::Error for ContractConflict {}

/// This error can return validated editorial findings to the author, never
/// a positive review, a decision, or a request to reconsider a rejection.
#[derive(Debug)]
pub(crate) struct RejectedWording(pub Vec<Finding>);
impl std::fmt::Display for RejectedWording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Draft rejected for wording. Blank reviewer spans cannot substantiate claims."
        )
    }
}
impl std::error::Error for RejectedWording {}
/// Reviewer and author wire coordinates identify two inclusive physical rows.
pub(crate) fn endpoints<T: Ord>(a: T, b: T) -> (T, T) {
    if a <= b { (a, b) } else { (b, a) }
}

fn decode_sources(
    packet: &Packet,
    value: &mut Value,
    blanks: &mut Vec<(usize, usize, usize, usize)>,
) -> Result<(Vec<usize>, Vec<String>)> {
    let checked = value["checked_sources"]
        .as_array_mut()
        .context("Missing checked_sources")?;
    let mut missing: BTreeSet<_> = (1..=packet.sources.len()).collect();
    let mut bad = vec![];
    for id in checked {
        let n = id.as_u64().context("Invalid source id")? as usize;
        if !missing.remove(&n) {
            bad.push(n);
        }
        if let Some(source) = packet.sources.get(n - 1) {
            *id = json!(source.path);
        }
    }
    bad.extend(missing);
    // An invalid roster cannot authorize a write. Validate the remaining
    // response first so a bad quote or decision cannot be hidden by roster drift.
    if !bad.is_empty() {
        value["checked_sources"] = json!([]);
    }
    let offsets = packet
        .sources
        .iter()
        .map(|src| {
            ensure!(
                hash(src.content.as_bytes()) == src.sha256,
                "Review source digest mismatch"
            );
            Ok(line_offsets(&src.content))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut issues = Vec::new();
    // Check the original spans before any diagnostic view can discard,
    // contain or coalesce them. A damaged endpoint still needs a pinned source.
    let (meta, _) = parse_note(&packet.candidate)?;
    let mut outside = Vec::new();
    let mut mechanical = value["decision"] == "supported"
        && value["question"] == ""
        && value["body"] == ""
        && value["decision_impact"].is_null()
        && value["assessments"].as_array().is_some_and(|rows| {
            rows.len() == packet.units.len()
                && rows
                    .iter()
                    .map(|r| r["unit_id"].as_u64())
                    .collect::<BTreeSet<_>>()
                    == packet.units.iter().map(|u| Some(u.id as u64)).collect()
        })
        && bad.is_empty()
        && packet.plan_holds.is_empty()
        && packet.partial_line.is_none()
        && packet.resolved_answers.is_empty()
        && value["findings"].as_array().is_some_and(Vec::is_empty);
    for a in value["assessments"]
        .as_array_mut()
        .context("Expected assessments")?
    {
        let unit = a["unit_id"].as_u64().context("Missing unit ID")? as usize;
        let supported = a["classification"] == "supported";
        mechanical &= a
            .get("applies_decisions")
            .is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty))
            && a["classification"] != "needs_clarification";
        for q in a["evidence"].as_array_mut().context("Expected evidence")? {
            let n = q["source_id"].as_u64().context("Invalid quote source")? as usize;
            let (start, end) = endpoints(
                q["start_line"].as_u64().context("Invalid start_line")? as usize,
                q["end_line"].as_u64().context("Invalid end_line")? as usize,
            );
            let Some(source) = n.checked_sub(1).and_then(|i| packet.sources.get(i)) else {
                mechanical = false;
                issues.push(format!(
                    "unit {unit}: unknown source {n} lines {start}..{end}"
                ));
                continue;
            };
            mechanical &= !source.requires_decision_span();
            let rows = &offsets[n - 1];
            let invalid = start == 0 || end > rows.len();
            if let Some(pins) = meta.get("evidence_ranges") {
                let allowed = if packet.contract.document() {
                    packet
                        .eligible_ranges(n - 1, &meta)
                        .iter()
                        .any(|[lo, hi]| invalid || (*lo <= start && end <= *hi))
                } else if invalid {
                    pins.as_array().is_some_and(|rs| {
                        rs.iter()
                            .any(|r| r["path"] == source.path && r["sha256"] == source.sha256)
                    })
                } else {
                    pinned(pins, &source.path, &source.sha256, start, end)
                };
                if !allowed {
                    outside.push(format!(
                        "unit {unit}: source {n} lines {start}..{end} outside author pins"
                    ));
                }
            }
            if invalid {
                mechanical &= supported;
                issues.push(format!(
                    "unit {unit}: Invalid source {n} lines {start}..{end} ({} lines)",
                    rows.len()
                ));
                continue;
            }
            let quote = &source.content[rows[start - 1].start..rows[end - 1].end];
            if quote.chars().count() > 16000
                || quote.trim().is_empty() && (start != end || source.requires_decision_span())
            {
                mechanical = false;
                issues.push(format!(
                    "unit {unit}: Empty or oversized evidence in source {n} lines {start}..{end}"
                ));
                continue;
            }
            if quote.trim().is_empty() {
                blanks.push((unit, n, start, end));
            }
            q.as_object_mut().unwrap().remove("source_id");
            q["start_line"] = json!(start);
            q["end_line"] = json!(end);
            q["quote"] = json!(quote);
            q["sha256"] = json!(source.sha256);
            q["path"] = json!(source.path);
        }
    }
    if !issues.is_empty() {
        let prior_eligible = mechanical && blanks.is_empty();
        let isolated = coordinate_only(packet, value, &mut issues)? && outside.is_empty();
        issues.extend(outside);
        return Err(protocol::Location::Lines {
            issues,
            prior_eligible,
            mechanical: prior_eligible && isolated,
        }
        .into());
    }
    Ok((bad, outside))
}

// Diagnose only. Remove unreadable locators from the decoded view without
// substituting evidence. Only missing support caused by this removal is
// compatible with an isolated coordinate defect. Never return a receipt.
fn coordinate_only(packet: &Packet, value: &mut Value, issues: &mut Vec<String>) -> Result<bool> {
    let before = issues.len();
    let mut stripped = BTreeSet::new();
    for row in value["assessments"]
        .as_array_mut()
        .context("Missing assessments")?
    {
        let unit = row["unit_id"].as_u64().context("Missing unit")? as usize;
        let supported = row["classification"] == "supported";
        let spans = row["evidence"].as_array_mut().context("Missing evidence")?;
        if supported && spans.is_empty() {
            issues.push(format!("unit {unit}: empty support"));
        }
        spans.retain(|q| q.get("source_id").is_none());
        if supported && spans.is_empty() {
            stripped.insert(unit);
        }
    }
    if let Err(error) = check_decoded(
        packet,
        value.take(),
        Interpretation::Current,
        vec![],
        vec![],
    ) {
        let removed_only = matches!(error.downcast_ref::<ContractConflict>(),
            Some(ContractConflict::EmptySupport(ids)) if ids.iter().copied().collect::<BTreeSet<_>>() == stripped);
        if !removed_only {
            issues.push("Additional assessment contract violation".into());
        }
    }
    Ok(before == issues.len())
}

pub fn parse(packet: &Packet, completion: &Completion) -> Result<Review> {
    parse_calls(packet, &completion.calls, WireFormat::Legacy)
}

fn parse_calls(
    packet: &Packet,
    calls: &[crate::provider::Call],
    format: WireFormat,
) -> Result<Review> {
    parse_for(packet, calls, format, Interpretation::Current)
}
fn parse_for(
    packet: &Packet,
    calls: &[crate::provider::Call],
    format: WireFormat,
    policy: Interpretation,
) -> Result<Review> {
    ensure!(
        calls.len() == 1 && calls[0].name == spec().name,
        "Grounding review must return exactly one submit_grounding_review result; draft remains unwritten"
    );
    let value: Value = packet
        .contract
        .arguments(&calls[0].arguments)
        .context(ReviewFailure::Json)?;
    format.decode_for(packet, value, policy)
}

// This is a write invariant. Historical review replay still checks the
// original response against the original packet, without granting a new save.
impl Packet {
    pub(crate) fn bind_deferred_units(
        &mut self,
        w: &Workspace,
        meta: &Value,
        body: &str,
        remainder: impl Fn(&str) -> Option<String>,
    ) -> Result<()> {
        let text = QuestionText::parse(Some(w), &self.path, body)?;
        self.plan_holds = deferred_units(self, meta, &text, None, Some(&remainder))?;
        Ok(())
    }
}

fn plan_holds(
    packet: &Packet,
    text: &QuestionText,
    remainder: impl Fn(&str) -> Option<String>,
) -> Result<Vec<PlanHold>> {
    let (meta, _) = parse_note(&packet.candidate)?;
    if meta.get("pending_decisions").is_some()
        && (standalone_discussion(&meta, &packet.path)
            || crate::draft_lifecycle::discussion(&meta, &packet.path))
        && !packet.first_discussion()
        && packet.partial_line.is_none()
    {
        return deferred_units(packet, &meta, text, None, Some(&remainder));
    }
    Ok(vec![])
}

#[derive(Debug)]
pub(crate) struct MissingScopes(Vec<PlanHold>);
impl std::fmt::Display for MissingScopes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Retain each held decision on its own unknown line. Include the exact outstanding scope outside its visible Question link. Keep separate supported claims. {}",
            serde_json::json!(self.0)
        )
    }
}
impl std::error::Error for MissingScopes {}
impl MissingScopes {
    pub(crate) fn feedback(&self, path: &str) -> Value {
        json!({"status":"revision_required","code":"PLAN_HOLD_SCOPE","path":path,"stage":"before_review","field":"body","holds":self.0,"instruction":"Resubmit write_draft. For each listed hold use exactly one unresolved line containing the exact scope outside a visible [[path]] link. Remove duplicate or conflicting assertions, HTML and other Question links from that line. Keep independent supported claims on separate lines."})
    }
}

fn missing_unknown(holds: &[PlanHold], review: &Review) -> Vec<usize> {
    let mut missing = vec![];
    for hold in holds {
        if !hold.require_empty_evidence_per_unit {
            if !review.assessments.iter().any(|a| {
                a.classification == Classification::Unknown
                    && hold.linked_scope_units.contains(&a.unit_id)
            }) {
                missing.extend_from_slice(&hold.linked_scope_units);
            }
            continue;
        }
        for &id in &hold.linked_scope_units {
            if !review.assessments.iter().any(|a| {
                a.unit_id == id
                    && a.classification == Classification::Unknown
                    && a.evidence.is_empty()
                    && a.applies_decisions.is_empty()
            }) {
                missing.push(id);
            }
        }
    }
    missing
}

pub(crate) fn check_plan_holds(
    w: &Workspace,
    packet: &Packet,
    review: &Review,
    remainder: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    let (meta, body) = parse_note(&packet.candidate)?;
    let bound_holds = !packet.plan_holds.is_empty();
    if !(bound_holds || standalone_discussion(&meta, &packet.path))
        || meta.get("pending_decisions").is_none()
    {
        return Ok(());
    }
    let text = QuestionText::parse(Some(w), &packet.path, &body)?;
    let holds = if bound_holds {
        deferred_units(packet, &meta, &text, None, Some(&remainder))?
    } else {
        plan_holds(packet, &text, remainder)?
    };
    ensure!(
        missing_unknown(&holds, review).is_empty(),
        "Retain each held decision on its own unknown line. Include the exact outstanding scope outside its visible Question link."
    );
    Ok(())
}

type HeldRemainder<'a> = dyn Fn(&str) -> Option<String> + 'a;

// Only explicit local links can narrow the existing unknown-unit guard.
// A link identifies a candidate line for review. It never proves the claim.
fn deferred_units(
    packet: &Packet,
    metadata: &Value,
    text: &QuestionText,
    first_review: Option<&Review>,
    standalone: Option<&HeldRemainder<'_>>,
) -> Result<Vec<PlanHold>> {
    let mut holds = vec![];
    let mut linked = BTreeMap::<&str, BTreeSet<usize>>::new();
    for (&id, line) in &text.lines {
        for path in &line.links {
            linked.entry(path).or_default().insert(id);
        }
    }
    let unknown: BTreeSet<_> = first_review
        .into_iter()
        .flat_map(|r| &r.assessments)
        .filter(|a| a.classification == Classification::Unknown)
        .map(|a| a.unit_id)
        .collect();
    for pending in metadata["pending_decisions"]
        .as_array()
        .context("Missing deferred decisions")?
    {
        let id = pending["id"]
            .as_str()
            .context("Missing deferred Question ID")?;
        let source = packet
            .sources
            .iter()
            .find(|source| {
                source.sha256 == pending["question_sha256"]
                    && source.question_context()
                    && parse_note(&source.content)
                        .is_ok_and(|(meta, _)| meta["id"] == id && meta["type"] == "question")
            })
            .context("Missing pinned deferred Question")?;
        if let Some(remainder) = standalone {
            let scope =
                remainder(&source.path).unwrap_or(crate::records::string(pending, "question")?);
            holds.push(text.hold(id, &source.path, scope)?);
        } else if let Some(units) = linked.get(source.path.as_str()) {
            if units.is_disjoint(&unknown) {
                return Err(anyhow::Error::new(protocol::Location::Deferred(
                    units.iter().copied().take(16).collect(),
                )).context(format!(
                    "Explicitly retain the outstanding decision as unknown. {id} is linked from candidate units {:?}. Review those units and separate the open decision onto its own linked line if mixed with supported claims. Do not assume the answer.",
                    units.iter().collect::<Vec<_>>()
                )));
            }
        } else {
            ensure!(
                !unknown.is_empty(),
                "Explicitly retain the outstanding decision as unknown. Review {id} and put the open decision on its own linked line."
            );
        }
    }
    text.check_holds(holds, |path| {
        packet
            .sources
            .iter()
            .any(|s| s.path == path && s.question_context())
    })
}

impl QuestionText {
    fn hold(&self, id: &str, path: &str, scope: String) -> Result<PlanHold> {
        ensure!(!scope.trim().is_empty(), "Empty verified Question scope");
        let linked_scope_units = self
            .lines
            .iter()
            .filter(|(_, line)| line.links.iter().any(|p| p == path) && line.mentions(&scope))
            .map(|(&unit, _)| unit)
            .collect();
        Ok(PlanHold {
            id: id.into(),
            path: path.into(),
            scope,
            linked_scope_units,
            required_classification: Classification::Unknown,
            require_empty_evidence_per_unit: true,
        })
    }
    fn check_holds(
        &self,
        holds: Vec<PlanHold>,
        is_question: impl Fn(&str) -> bool,
    ) -> Result<Vec<PlanHold>> {
        let missing: Vec<_> = holds
            .iter()
            .filter(|h| {
                let [unit] = h.linked_scope_units.as_slice() else {
                    return true;
                };
                let line = &self.lines[unit];
                !line.witnesses(&h.scope)
                    || line.links.iter().any(|p| p != &h.path && is_question(p))
            })
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(MissingScopes(missing).into());
        }
        Ok(holds)
    }
}
pub(crate) fn audit_holds(
    records: &crate::records::Records,
    doc: &crate::workspace::Document,
    questions: &[&crate::workspace::Document],
) -> Result<()> {
    let text = QuestionText::parse(Some(&records.workspace), &doc.path, &doc.body)?;
    let holds = questions
        .iter()
        .map(|q| {
            let scope = crate::runtime::Session::published_remainder(records, q, &doc.metadata)?
                .unwrap_or_else(|| q.title.clone());
            text.hold(tools::string(&q.metadata, "id")?, &q.path, scope)
        })
        .collect::<Result<_>>()?;
    text.check_holds(holds, |p| {
        records
            .active
            .iter()
            .any(|d| d.path == p && d.kind == "question")
    })?;
    Ok(())
}

// Every raw locator has already been resolved against the pinned bytes.
// Only overlapping pairs need an additional authority check. Context on
// other units or sources keeps its role under the ordinary review rules.
fn normalize_evidence(
    packet: &Packet,
    review: &mut Review,
    historical: bool,
) -> Result<Option<ContractConflict>> {
    let mut partial = None;
    for assessment in &mut review.assessments {
        let evidence = &mut assessment.evidence;
        let mut remove = BTreeSet::new();
        for (i, a) in evidence.iter().enumerate() {
            for (j, b) in evidence.iter().enumerate().take(i) {
                if a.path != b.path || a.start_line > b.end_line || b.start_line > a.end_line {
                    continue;
                }
                ensure!(
                    !a.quote.trim().is_empty()
                        && !b.quote.trim().is_empty()
                        && packet.independent_quote(a, false)
                        && packet.independent_quote(b, false),
                    "Overlapping citations must be nonblank and within verified decision scope"
                );
                if matches!(packet.authoring_version, Some(16 | 17 | STANDARD_VERSION))
                    && (a.start_line, a.end_line) != (b.start_line, b.end_line)
                    && !packet.original_quote(a)
                {
                    // A contained inherited row may be the only qualified selection.
                    continue;
                }
                if a.start_line >= b.start_line && a.end_line <= b.end_line {
                    remove.insert(i);
                } else if b.start_line >= a.start_line && b.end_line <= a.end_line {
                    remove.insert(j);
                } else if historical {
                    let source = packet
                        .sources
                        .iter()
                        .position(|s| s.path == a.path)
                        .context("Unknown evidence source")?
                        + 1;
                    partial = Some(ContractConflict::PartialOverlap(assessment.unit_id, source));
                }
            }
        }
        // Validate original pairs before dropping duplicate or contained intervals.
        for i in remove.into_iter().rev() {
            evidence.remove(i);
        }
    }
    if partial.is_some() {
        ensure!(
            matches!(review.decision, Decision::Supported),
            "Partial overlap alongside unresolved findings"
        );
    }
    Ok(partial)
}

fn pinned(rows: &Value, path: &str, sha: &str, lo: usize, hi: usize) -> bool {
    rows.as_array().is_some_and(|ranges| {
        ranges.iter().any(|r| {
            r["path"] == path
                && r["sha256"] == sha
                && r["start_line"].as_u64().is_some_and(|n| n <= lo as u64)
                && r["end_line"].as_u64().is_some_and(|n| n >= hi as u64)
        })
    })
}

impl Review {
    pub(crate) fn check_ranges(&self, ranges: &Value) -> Result<()> {
        let mut issues = Vec::new();
        for unit in &self.assessments {
            for span in &unit.evidence {
                let (Some(sha), Some(lo), Some(hi)) =
                    (&span.sha256, span.start_line, span.end_line)
                else {
                    anyhow::bail!("Missing evidence coordinates");
                };
                if !pinned(ranges, &span.path, sha, lo, hi) {
                    issues.push(format!("unit {} {}:{lo}-{hi}", unit.unit_id, span.path));
                }
            }
        }
        ensure!(
            issues.is_empty(),
            "Reviewer evidence outside cited lines for {}. Read and cite the supporting range.",
            issues.join(", ")
        );
        Ok(())
    }
}

// Keep the original order of historical, already disjoint receipts. Merge
// overlapping originals only after the full semantic checks, never as a
// means to satisfy a decision marker or a required exact support range.
fn coalesce(packet: &Packet, review: &mut Review, metadata: &Value) {
    let pins = metadata.get("evidence_ranges");
    for a in &mut review.assessments {
        let spans = &mut a.evidence;
        let mut i = 0;
        while i < spans.len() {
            let mut j = i + 1;
            while j < spans.len() {
                let (left, right) = (&spans[i], &spans[j]);
                if left.path != right.path
                    || left.start_line > right.end_line
                    || right.start_line > left.end_line
                {
                    j += 1;
                    continue;
                }
                let source = packet.sources.iter().find(|s| s.path == left.path).unwrap();
                let lo = left.start_line.min(right.start_line).unwrap();
                let hi = left.end_line.max(right.end_line).unwrap();
                // Never join distinct grants, even if their line sets intersect.
                if source.requires_decision_span()
                    || matches!(packet.authoring_version, Some(16 | 17 | STANDARD_VERSION))
                        && !packet.original_quote(left)
                    || pins.is_some_and(|p| !pinned(p, &source.path, &source.sha256, lo, hi))
                {
                    j += 1;
                    continue;
                }
                let lines = line_offsets(&source.content);
                let quote = &source.content[lines[lo - 1].start..lines[hi - 1].end];
                if quote.chars().count() > 16000 {
                    j += 1;
                    continue;
                }
                spans[i].quote = quote.into();
                spans[i].start_line = Some(lo);
                spans[i].end_line = Some(hi);
                spans.remove(j);
                j = i + 1;
            }
            i += 1;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Interpretation {
    RepairProbe,
    PriorRepair,
    PriorOverlap,
    Current,
    CompletedPreview,
    CompletedBeforeAc,
}

fn check_review(packet: &Packet, mut value: Value, policy: Interpretation) -> Result<Review> {
    ensure!(
        packet
            .sources
            .iter()
            .map(|s| &s.path)
            .collect::<BTreeSet<_>>()
            .len()
            == packet.sources.len(),
        "Ambiguous source inventory"
    );
    let mut blanks = vec![];
    let (bad_roster, outside) = decode_sources(packet, &mut value, &mut blanks).map_err(|e| {
        let message = e.to_string();
        e.context(ReviewFailure::Citation).context(message)
    })?;
    let semantics = match policy {
        Interpretation::RepairProbe | Interpretation::PriorRepair => Interpretation::Current,
        other => other,
    };
    let probe = (matches!(packet.authoring_version, Some(16 | 17 | STANDARD_VERSION))
        && bad_roster.is_empty()
        && blanks.is_empty()
        && outside.is_empty())
    .then(|| value.clone());
    let mut result = check_decoded(packet, value, semantics, bad_roster, blanks);
    if let Some(view) = probe
        && let Err(err) = &mut result
        && let Some(fault) = err.downcast_mut::<eligibility::Fault>()
    {
        fault.diagnose(packet, view);
    }
    // A temporary schema diagnosis and a legacy conflict both seek another
    // request. Never spend that allowance on an independently unpinned span.
    // Completed history verifies the first failure under its original rules.
    if !outside.is_empty()
        && (packet.contract.document()
            || policy == Interpretation::RepairProbe
            || policy == Interpretation::Current && result.as_ref().is_err_and(repairable))
    {
        return Err(anyhow::Error::new(protocol::Location::Lines {
            issues: outside,
            mechanical: false,
            prior_eligible: false,
        })
        .context(ReviewFailure::Citation));
    }
    result
}

fn check_decoded(
    packet: &Packet,
    mut value: Value,
    policy: Interpretation,
    bad_roster: Vec<usize>,
    blanks: Vec<(usize, usize, usize, usize)>,
) -> Result<Review> {
    // Only the validated wire format crosses this boundary. Historical observations
    // carry the derived claim; it is never accepted from the reviewer.
    for finding in value["findings"]
        .as_array_mut()
        .context("Expected findings")?
    {
        let id = finding["unit_id"]
            .as_u64()
            .context("Missing finding unit ID")?;
        let unit = packet
            .units
            .iter()
            .find(|unit| unit.id as u64 == id)
            .context("Finding references an unknown candidate unit")?;
        finding["claim"] = json!(unit.text);
    }
    let mut review: Review = serde_json::from_value(value)?;
    if matches!(
        packet.authoring_version,
        Some(12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
    ) {
        review.assessments.extend(packet.retained.iter().cloned());
        if !packet.retained.is_empty() {
            review.assessments.sort_by_key(|a| a.unit_id);
        }
        calculations::complete(packet, &mut review)?;
    }
    ensure!(
        packet.units == review_units(&packet.candidate)?,
        "Grounding unit inventory does not match candidate"
    );
    let assessed: BTreeSet<_> = review.assessments.iter().map(|a| a.unit_id).collect();
    ensure!(
        assessed.len() == review.assessments.len()
            && assessed == packet.units.iter().map(|u| u.id).collect(),
        "Grounding review did not assess every candidate unit exactly once"
    );
    let historical = policy == Interpretation::PriorOverlap;
    let policy = if historical {
        Interpretation::Current
    } else {
        policy
    };
    let partial_overlap = normalize_evidence(packet, &mut review, historical)?;
    let (metadata, body) = parse_note(&packet.candidate)?;
    let provisional = metadata.get("pending_decisions").is_some();
    if metadata["type"] == "testcase"
        && policy == Interpretation::Current
        && matches!(review.decision, Decision::Supported)
    {
        if matches!(
            packet.authoring_version,
            Some(5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
        ) {
            test_design::check_coverage(packet, &metadata, &review.assessments)?;
        } else if provisional {
            test_design::check_save(packet, &metadata, &review.assessments)?;
        }
    }
    let mut short_span = None;
    if let Some(path) = metadata["capacity_source"].as_str()
        && matches!(review.decision, Decision::Supported)
    {
        let src = packet
            .sources
            .iter()
            .find(|s| s.path == path)
            .context("Missing capacity scenario")?;
        let (condition, line, lo, hi) =
            crate::planning::discussion_input(&metadata, &src.content, &packet.document_language)?;
        let unit = packet.units.last().context("Missing comparison")?;
        let receipt = packet
            .resolved_answers
            .get(
                metadata["capacity_question"]
                    .as_str()
                    .context("Missing condition question")?,
            )
            .context("Missing verified capacity condition")?;
        let a = review
            .assessments
            .iter()
            .find(|a| a.unit_id == unit.id)
            .context("Missing comparison assessment")?;
        ensure!(
            unit.text == line
                && matches!(a.classification, Classification::Supported)
                && a.evidence.iter().any(|e| e
                    .path
                    .starts_with("01_Sources/Assets/CLARIFICATION-")
                    && e.path == receipt.answer_path
                    && (!provisional || receipt.advisory_basis)
                    && e.quote == condition
                    && packet.independent_quote(e, provisional)),
            "Cite exact scenario line and published condition for the conditional development comparison"
        );
        let mut citations = a.evidence.iter().filter(|e| e.path == path);
        let span = citations.next().context("Missing scenario evidence")?;
        if span.start_line != Some(lo) || span.end_line != Some(hi) {
            ensure!(
                citations.next().is_none()
                    && span.start_line.is_some_and(|v| v >= lo)
                    && span.end_line.is_some_and(|v| v <= hi),
                "Wrong scenario interval"
            );
            let id = packet
                .sources
                .iter()
                .position(|s| s.path == path)
                .context("Missing capacity source")?
                + 1;
            short_span = Some(ContractConflict::ScenarioSpan(unit.id, id, lo, hi));
        }
    }
    let advisory = provisional
        && (if packet.authoring_version.is_some() {
            crate::draft_lifecycle::conditional_plan(&metadata, &packet.path)
                == Some(crate::draft_lifecycle::ConditionalPlan::Proposal)
        } else {
            metadata["type"] == "plan" && metadata["advisory_only"] == true
        })
        && matches!(review.decision, Decision::Supported);
    let mut risk_errors = Vec::new();
    if let Some((path, line, text)) = &packet.partial_line
        && matches!(review.decision, Decision::Supported)
    {
        let (heading, expected, pending, source, _) = packet.risk_suffix()?;
        let assessment = |unit: &Unit| {
            review
                .assessments
                .iter()
                .find(|a| a.unit_id == unit.id)
                .with_context(|| format!("Missing risk supplement unit {}", unit.id))
        };
        for (unit, kind, label) in [
            (heading, Classification::Structural, "structural"),
            (pending, Classification::Unknown, "unknown"),
        ] {
            let a = assessment(unit)?;
            if a.classification != kind || !a.evidence.is_empty() {
                let message = format!(
                    include_str!("../resources/prompts/reviewer/repair-risk-kind.md"),
                    label = label,
                    source = source,
                    line = line,
                    unit = unit.id,
                    expected = expected.id
                );
                // Allow one protocol correction for redundant context on the
                // exact rendered heading or notice, never positive pending claims.
                ensure!(
                    (a.classification == kind
                        || (unit.id == heading.id
                            && a.classification == Classification::Supported))
                        && !a.evidence.is_empty()
                        && a.evidence.iter().all(|e| if e.path == *path {
                            e.start_line == Some(*line)
                                && e.end_line == Some(*line)
                                && e.quote == *text
                        } else {
                            packet.independent_quote(e, false)
                        }),
                    "{message}"
                );
                risk_errors.push(message);
            }
        }
        let a = assessment(expected)?;
        let exact = |e: &Support| {
            e.path == *path
                && e.start_line == Some(*line)
                && e.end_line == Some(*line)
                && e.quote == *text
        };
        let message = format!(
            include_str!("../resources/prompts/reviewer/repair-risk-effort.md"),
            source = source,
            line = line,
            expected = expected.id
        );
        ensure!(
            a.classification == Classification::Supported
                && a.evidence.iter().filter(|e| exact(e)).count() == 1,
            "{message}"
        );
        if a.evidence.len() != 1 {
            // A redundant, verified pointer to this exact decision is a
            // presentation error. It never substitutes for the decision.
            ensure!(
                a.evidence.len() == 2
                    && a.evidence.iter().filter(|e| !exact(e)).all(|e| {
                        packet.resolved_answers.get(&e.path).is_some_and(|answer| {
                            answer.answer_path == *path
                                && packet.independent_quote(e, false)
                                && packet.decision_bodies().iter().any(|b| {
                                    b.source_id == source
                                        && b.question_id == answer.question_id
                                        && b.start_line == *line
                                        && b.end_line == *line
                                })
                        })
                    }),
                "{message}"
            );
            risk_errors.push(message);
        }
    }
    let standalone = provisional
        && (if packet.authoring_sha256.is_some() {
            crate::draft_lifecycle::discussion(&metadata, &packet.path)
        } else {
            standalone_discussion(&metadata, &packet.path)
        })
        && matches!(review.decision, Decision::Supported);
    let first = packet.first_discussion() && matches!(review.decision, Decision::Supported);
    let independent =
        standalone && packet.resolved_answers.is_empty() && !packet.plan_holds.is_empty();
    let deferred_brd = metadata["type"] == "brd"
        && !packet.plan_holds.is_empty()
        && matches!(review.decision, Decision::Supported);
    if first || independent || deferred_brd {
        ensure!(
            review
                .assessments
                .iter()
                .any(|a| a.classification == Classification::Supported
                    && a.evidence
                        .iter()
                        .any(|e| (e.path.starts_with("01_Sources/Assets/")
                            && !e.path.starts_with("01_Sources/Assets/CLARIFICATION-")
                            || e.path.starts_with("03_Systems/Snapshots/"))
                            && packet.independent_quote(e, false))),
            "A first draft needs a supported premise from original evidence"
        );
    }
    let mut cites_decision = false;
    let bodies = packet.decision_bodies();
    let allocation = packet.allocation(&metadata);
    let mut unsupported: Option<eligibility::Fault> = None;
    let mut planning_only = Vec::new();
    let mut empty_support = Vec::new();
    let mut marker_errors = Vec::new();
    let mut unresolved = false;
    for assessment in &mut review.assessments {
        ensure!(
            !assessment.rationale.trim().is_empty(),
            "Grounding assessment requires rationale"
        );
        for evidence in &mut assessment.evidence {
            let source = packet.sources.iter().find(|s| s.path == evidence.path);
            ensure!(
                source.is_some_and(|s| s.content.contains(&evidence.quote)),
                "Grounding evidence must quote the actual supplied source"
            );
        }
        for id in &assessment.applies_decisions {
            ensure!(
                assessment.classification == Classification::Supported
                    && bodies.iter().any(|b| b.question_id == *id
                        && assessment
                            .evidence
                            .iter()
                            .any(|e| e.path == packet.sources[b.source_id - 1].path
                                && e.start_line.is_some_and(|n| n >= b.start_line)
                                && e.end_line.is_some_and(|n| n <= b.end_line))),
                "Each applied decision requires its matching verified decision body on the supported unit"
            );
        }
        let mut marker_only = false;
        if assessment.classification == Classification::Supported
            && matches!(review.decision, Decision::Supported)
        {
            for e in &assessment.evidence {
                let Some(body) = bodies.iter().find(|b| {
                    packet.sources[b.source_id - 1].path == e.path
                        && e.start_line
                            .is_some_and(|lo| lo == b.start_line || lo + 1 == b.start_line)
                        && e.end_line
                            .is_some_and(|hi| hi == b.end_line || hi == b.end_line + 1)
                        && (e.start_line != Some(b.start_line) || e.end_line != Some(b.end_line))
                }) else {
                    continue;
                };
                marker_only = true;
                marker_errors.push(format!(
                    "unit {} source {} ({}) allowed lines {}-{}",
                    assessment.unit_id,
                    body.source_id,
                    body.question_id,
                    body.start_line,
                    body.end_line
                ));
            }
        }
        if advisory || standalone {
            cites_decision |= matches!(assessment.classification, Classification::Supported)
                && assessment.evidence.iter().any(|e| {
                    e.path.starts_with("01_Sources/Assets/CLARIFICATION-")
                        && packet.independent_quote(e, true)
                });
        }
        if advisory {
            let heading = assessment.unit_id == 1
                && packet
                    .units
                    .first()
                    .is_some_and(|u| u.text.trim_start().starts_with("# "));
            ensure!(
                (heading && matches!(assessment.classification, Classification::Structural))
                    || (matches!(assessment.classification, Classification::Supported)
                        && assessment
                            .evidence
                            .iter()
                            .any(|e| e.path.starts_with("01_Sources/Assets/")
                                && !e.path.starts_with("01_Sources/Assets/CLARIFICATION-"))),
                "Advisory plan lines require direct original evidence. Use one heading and cite the conditional basis for each line."
            );
        }
        if let Some(packages) = scoped_packages(&metadata) {
            let body_units = packet.units.len() - packages.len() * PACKAGE_FIELDS.len();
            // The renderer owns the layout: the final body lines are the computed
            // rows, one per package. A reviewer cannot exempt them as headings or unknowns.
            if assessment.unit_id <= body_units
                && assessment.unit_id > body_units.saturating_sub(packages.len())
            {
                ensure!(
                    !matches!(review.decision, Decision::Supported)
                        || (assessment.classification == Classification::Supported
                            && assessment.evidence.iter().any(|e| package_quote(
                                packet,
                                &packages[assessment.unit_id - 1 - (body_units - packages.len())],
                                "estimate",
                                e
                            ))),
                    "Computed forecast rows must be assessed as supported"
                );
            }
            if let Some(offset) = assessment.unit_id.checked_sub(body_units + 1) {
                let package = &packages[offset / PACKAGE_FIELDS.len()];
                let field = PACKAGE_FIELDS[offset % PACKAGE_FIELDS.len()];
                ensure!(
                    !matches!(review.decision, Decision::Supported)
                        || assessment.classification == Classification::Supported
                            && assessment
                                .evidence
                                .iter()
                                .any(|e| package_quote(packet, package, field, e)),
                    "Each package input requires affirmative review against its own original line"
                );
            }
        }
        match assessment.classification {
            Classification::Supported => {
                if assessment.evidence.is_empty() {
                    empty_support.push(assessment.unit_id);
                    continue;
                }
                // Defer this contract error until all other checks have run.
                // A rejected review is never evidence. Keep its actionable findings
                // even if another unit also needs a corrected allocation proof.
                let calculated = if matches!(
                    packet.authoring_version,
                    Some(8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
                ) && !matches!(review.decision, Decision::Supported)
                {
                    allocation
                        .as_ref()
                        .is_some_and(|c| c.cited(&assessment.evidence))
                } else {
                    packet
                        .calculation(allocation.as_ref(), assessment)?
                        .is_some()
                };
                if !calculated
                    && standalone
                    && packet.partial_line.is_some()
                    && scoped_packages(&metadata).is_none()
                    && assessment.evidence.iter().all(|e| {
                        matches!(
                            e.path.as_str(),
                            "06_Delivery/People.md"
                                | "06_Delivery/Iterations.md"
                                | "06_Delivery/Planning.md"
                        )
                    })
                {
                    planning_only.push(assessment.unit_id);
                    continue;
                }
                let independent = assessment.evidence.iter().any(|e| {
                    let eligible = match packet.authoring_version {
                        Some(
                            5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17
                            | STANDARD_VERSION,
                        ) => {
                            eligibility::qualifies(packet, assessment.unit_id, e)
                                || packet.authoring_version == Some(6)
                                    && e.path.starts_with("01_Sources/Extracted/")
                        }
                        // Historical checks, including v4's provisional TC interpretation.
                        version => {
                            test_design::eligible(packet, e, &review.decision, policy)
                                || crate::claims::eligible(packet, assessment.unit_id, e)
                                || crate::claims::primary(&e.path)
                                || version != Some(4)
                                    && (!provisional
                                        || !first
                                            && !deferred_brd
                                            && !standalone
                                            && !discussion_pair(&metadata, &packet.path)
                                            && metadata["type"]
                                                .as_str()
                                                .and_then(design_parent)
                                                .is_none())
                        }
                    };
                    eligible && packet.independent_quote(e, false)
                });
                if matches!(packet.authoring_version, Some(16 | 17 | STANDARD_VERSION))
                    && !(calculated || marker_only || independent)
                {
                    let fault = eligibility::Fault::context(packet, assessment);
                    if let Some(prior) = &mut unsupported {
                        prior.include(fault);
                    } else {
                        unsupported = Some(fault);
                    }
                    continue;
                }
                ensure!(
                    scoped_packages(&metadata).is_none_or(|packages| packages.iter().any(|p| {
                        PACKAGE_FIELDS.iter().any(|k| {
                            assessment
                                .evidence
                                .iter()
                                .any(|e| package_quote(packet, p, k, e))
                        })
                    })) && (calculated || marker_only || independent),
                    "Supported candidate unit {} requires source quotations independent of any pending question. Cite an eligible original, verified inherited line or reviewed AC for derived test design",
                    assessment.unit_id
                )
            }
            Classification::NeedsClarification => {
                unresolved = true;
                ensure!(
                    review
                        .findings
                        .iter()
                        .any(|f| f.unit_id == Some(assessment.unit_id)),
                    "Unsupported candidate unit requires a matching finding"
                );
            }
            Classification::Unknown | Classification::Structural => {
                ensure!(
                    packet.contract.original() || assessment.evidence.is_empty(),
                    "Unknown and structural units carry no evidence"
                );
            }
        }
    }
    if let Some(fault) = unsupported {
        return Err(fault.into());
    }
    ensure!(
        !(advisory || standalone) || independent || cites_decision,
        "Ground a conditional premise in the verified published decision section for the affected work"
    );
    if first {
        let text = QuestionText::parse(None, &packet.path, &body)?;
        deferred_units(packet, &metadata, &text, Some(&review), None)?;
    }
    ensure!(
        !(standalone || first)
            || !packet.plan_holds.is_empty()
            || review
                .assessments
                .iter()
                .any(|a| a.classification == Classification::Unknown),
        "Explicitly retain the outstanding decision as unknown"
    );
    // Defer only the disposition mismatch. Never mutate an assessment to
    // manufacture a valid review, or short-circuit the other contract checks.
    let unknown_conflict = packet.contract.original()
        && !unresolved
        && matches!(review.decision, Decision::NeedsClarification);
    ensure!(
        unknown_conflict || unresolved != matches!(review.decision, Decision::Supported),
        "Grounding decision must agree with unresolved candidate units"
    );
    match review.decision {
        Decision::Supported => ensure!(
            review.findings.is_empty() && review.question.is_empty() && review.body.is_empty(),
            "Supported review cannot contain unresolved findings or questions"
        ),
        Decision::NeedsClarification | Decision::ReviseDraft => {
            let fields_valid = match review.decision {
                _ if packet.contract.document() => {
                    review.question.is_empty() && review.body.is_empty()
                }
                Decision::ReviseDraft => review.question.is_empty() && review.body.is_empty(),
                _ => !review.question.trim().is_empty() && !review.body.trim().is_empty(),
            };
            ensure!(
                !review.findings.is_empty() && fields_valid,
                "Grounding findings require a concrete clarification question and explanation"
            );
            let expected = if unknown_conflict {
                Classification::Unknown
            } else {
                Classification::NeedsClarification
            };
            let matching_units: BTreeSet<_> = review
                .assessments
                .iter()
                .filter(|a| a.classification == expected)
                .map(|a| a.unit_id)
                .collect();
            for finding in &review.findings {
                ensure!(
                    !finding.reason.trim().is_empty()
                        && finding
                            .unit_id
                            .is_some_and(|id| matching_units.contains(&id)),
                    "Grounding finding must identify an unresolved candidate unit and explain the missing support"
                );
            }
        }
    }
    for f in &review.findings {
        ensure!(
            f.question.as_deref().is_none_or(|q| !q.trim().is_empty())
                && f.suggestion.as_deref().is_none_or(|q| !q.trim().is_empty())
                && !(f.deferred_until.is_some() && f.question.is_some())
                && (!f.wording() || (f.question.is_none() && f.deferred_until.is_none())),
            "Invalid question or prerequisite in grounding review"
        );
    }
    // No blank span ever reaches a valid Review. Keep malformed geometry,
    // specialized proof, other contract errors and actual decisions fail-closed.
    if !blanks.is_empty() || !empty_support.is_empty() {
        ensure!(
            bad_roster.is_empty()
                && !provisional
                && metadata.get("capacity_source").is_none()
                && scoped_packages(&metadata).is_none()
                && !advisory
                && risk_errors.is_empty()
                && marker_errors.is_empty()
                && review.decision_impact.is_none()
                && short_span.is_none()
                && packet.partial_line.is_none()
                && blanks.len() <= 32
                && blanks.iter().all(|(u, _, _, _)| review
                    .assessments
                    .iter()
                    .any(|a| a.unit_id == *u && a.classification == Classification::Supported)),
            "Empty or oversized evidence in a restricted review"
        );
        if !empty_support.is_empty() {
            ensure!(
                blanks.is_empty() && matches!(review.decision, Decision::Supported),
                "Supported candidate unit requires source quotations independent of any pending question"
            );
            return Err(ContractConflict::EmptySupport(empty_support).into());
        }
        if matches!(review.decision, Decision::ReviseDraft)
            && review.findings.iter().all(Finding::wording)
        {
            return Err(RejectedWording(review.findings).into());
        }
        ensure!(
            matches!(review.decision, Decision::Supported),
            "Empty or oversized evidence with unresolved findings"
        );
        return Err(ContractConflict::BlankRows(blanks).into());
    }
    if !bad_roster.is_empty() {
        ensure!(
            matches!(review.decision, Decision::Supported) && review.decision_impact.is_none(),
            "Incomplete source roster alongside another disposition"
        );
        return Err(ContractConflict::Roster(bad_roster).into());
    }
    // All authority and exact-range predicates have run on the original
    // spans. Canonicalize the audit record for every disposition.
    coalesce(packet, &mut review, &metadata);
    if packet.contract.document() && !review.findings.is_empty() {
        return Ok(review);
    }
    // A concrete, material question takes precedence over a revision label.
    // Keep it on the normal scope/prerequisite validation path.
    let explicit_decision = review
        .findings
        .iter()
        .any(|f| f.decision_impact.as_deref() == Some("decision") && f.question.is_some());
    if matches!(review.decision, Decision::ReviseDraft) && !explicit_decision {
        ensure!(
            review.question.is_empty()
                && review.body.is_empty()
                && review
                    .findings
                    .iter()
                    .all(|f| f.question.is_none() && f.deferred_until.is_none())
                && review.decision_impact.as_deref() != Some("decision"),
            "Revision cannot carry questions, prerequisites or a top-level decision"
        );
        let ids: Vec<_> = review
            .findings
            .iter()
            .filter(|f| f.decision_impact.as_deref() == Some("decision"))
            .filter_map(|f| f.unit_id)
            .collect();
        if !ids.is_empty() {
            return Err(ContractConflict::Disposition(ids).into());
        }
        return Ok(review);
    }
    if matches!(review.decision, Decision::NeedsClarification) {
        ensure!(
            review
                .findings
                .iter()
                .any(|f| f.decision_impact.as_deref() != Some("wording")),
            "Wording alone requires revise_draft"
        );
    }
    if packet.delivery_focused || explicit_decision {
        let material = review.findings.iter().find(|finding| {
            finding.decision_impact.as_deref() == Some("decision")
                && finding.deferred_until.is_none()
        });
        if material.is_some()
            || (matches!(review.decision, Decision::NeedsClarification)
                && review.findings.len() > 1)
        {
            for finding in &review.findings {
                match finding.decision_impact.as_deref() {
                    Some("incidental_management" | "wording") => {}
                    Some("decision") => ensure!(
                        finding.deferred_until.is_some()
                            || finding
                                .question
                                .as_deref()
                                .is_some_and(|q| !q.trim().is_empty()),
                        "Each material grounding finding needs a concrete question"
                    ),
                    _ => {
                        anyhow::bail!("Classify each grounding finding before selecting a question")
                    }
                }
            }
            if let Some(material) = material {
                review.decision = Decision::NeedsClarification;
                review.decision_impact = material.decision_impact.clone();
                review.question = material.question.clone().unwrap();
                review.body = format!("{}\n\n{}", material.claim, material.reason);
            } else {
                ensure!(
                    !review
                        .findings
                        .iter()
                        .any(|f| f.decision_impact.as_deref() == Some("decision")),
                    "Identify the unresolved prerequisite that can be asked now"
                );
                review.decision_impact = Some("incidental_management".into());
            }
        }
    }
    if packet.delivery_focused && matches!(review.decision, Decision::NeedsClarification) {
        match review.decision_impact.as_deref() {
            Some("decision") => {}
            Some("incidental_management") => {
                review.decision = Decision::ReviseDraft;
                review.question.clear();
                review.body.clear();
            }
            _ => anyhow::bail!("Delivery-focused clarification needs decision_impact"),
        }
    }
    if matches!(review.decision, Decision::NeedsClarification) {
        let ready_questions: std::collections::BTreeSet<_> = review
            .findings
            .iter()
            .filter(|f| f.deferred_until.is_none() && !f.wording())
            .map(|f| f.question.as_deref().unwrap_or(&review.question).trim())
            .filter(|q| !q.is_empty())
            .collect();
        let mut ready = 0;
        for finding in &review.findings {
            if finding.wording() {
                continue;
            }
            if let Some(prerequisite) = &finding.deferred_until {
                ensure!(
                    ready_questions.contains(prerequisite.trim()),
                    protocol::Location::Prerequisite
                );
                ensure!(
                    finding.question.is_none(),
                    "A dependent finding must name its prerequisite instead of a ready question"
                );
            } else {
                ensure!(
                    review.findings.len() == 1
                        || finding
                            .question
                            .as_deref()
                            .is_some_and(|q| !q.trim().is_empty()),
                    "Identify the ready question or prerequisite for every finding"
                );
                ready += 1;
            }
        }
        ensure!(
            ready > 0,
            "Identify the unresolved prerequisite that can be asked now"
        );
    }
    if unknown_conflict {
        ensure!(
            matches!(review.decision, Decision::NeedsClarification),
            "Incidental revision cannot request clarification on unknown units"
        );
        return Err(ContractConflict::Unknown(
            review.findings.iter().filter_map(|f| f.unit_id).collect(),
        )
        .into());
    }
    if !risk_errors.is_empty() {
        return Err(ContractConflict::RiskShape(risk_errors).into());
    }
    if !marker_errors.is_empty() {
        return Err(ContractConflict::DecisionLines(marker_errors).into());
    }
    if let Some(error) = short_span {
        return Err(error.into());
    }
    if !planning_only.is_empty() {
        return Err(ContractConflict::PlanningOnly(planning_only).into());
    }
    if let Some(error) = partial_overlap {
        return Err(error.into());
    }
    // A validated author-revision finding on a mixed line must reach the
    // author. It grants no support and must not trigger relabelling.
    let author_revision = matches!(review.decision, Decision::ReviseDraft)
        && packet
            .plan_holds
            .iter()
            .all(|h| h.require_empty_evidence_per_unit);
    if !packet.plan_holds.is_empty() && !author_revision {
        let missing = missing_unknown(&packet.plan_holds, &review);
        if !missing.is_empty() {
            return Err(ContractConflict::HeldPlan(missing).into());
        }
    }
    Ok(review)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewOutcome {
    ProviderFailure,
    InvalidResponse,
    RevisionRequired,
    HumanDecision,
    Cancelled,
    Supported,
}
impl ReviewOutcome {
    pub fn guidance(self) -> &'static str {
        match self {
            Self::ProviderFailure => {
                "Grounding provider failed. Check the profile and request budget before choosing to continue."
            }
            Self::InvalidResponse => {
                "Invalid structured grounding review. Inspect the recorded response and review contract before choosing to continue."
            }
            Self::RevisionRequired => "Revise unsupported content using the pinned evidence.",
            Self::HumanDecision => {
                "Answer the scoped clarification before continuing the affected work."
            }
            Self::Cancelled => {
                "Grounding review cancelled. Inspect the pending draft before continuing."
            }
            Self::Supported => "Grounding review completed. Normal draft checks still apply.",
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewFailure {
    Http,
    Connection,
    Sse,
    Interrupted,
    Incomplete,
    Refusal,
    ZeroCalls,
    MultipleCalls,
    WrongCall,
    Json,
    Schema,
    Citation,
    Contract,
    Cancelled,
}
impl std::fmt::Display for ReviewFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Grounding review {self:?}")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReviewTerminal {
    pub required: bool,
    pub attempt: usize,
    #[serde(flatten)]
    pub transport: crate::provider::Terminal,
    pub failure: Option<ReviewFailure>,
}

/// Persisted with the session, before dispatch. No review receipt is a capability.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Observation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) authorization_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<ReviewTerminal>,
    #[serde(default, skip_serializing_if = "WireFormat::legacy")]
    pub(crate) wire_format: WireFormat,
    pub call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    pub packet_sha256: String,
    pub packet: Packet,
    pub candidate_sha256: String,
    pub sources: Vec<Value>,
    pub request_number: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) conflicting_units: Vec<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) contract_repair: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) execution_revision: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) execution_scopes: Vec<Value>,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<ReviewOutcome>,
    pub review: Option<Review>,
    #[serde(default)]
    pub response: Option<Value>,
    pub error: Option<String>,
}

#[cfg(test)]
mod first_discussion_replay {
    use super::*;

    fn recorded() -> (Packet, Value) {
        let mut fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/first-discussion.json")).unwrap();
        let packet: Packet = serde_json::from_value(fixture["packet"].take()).unwrap();
        assert!(
            packet
                .policy()
                .contains("an explicit unknown unit for the deferred decision")
        );
        (packet, fixture["review"].take())
    }

    #[test]
    fn published_scope_and_held_limits_require_unit_level_provenance() {
        let (packet, mut review) = recorded();
        let wire = packet.wire().unwrap();
        let scope = &wire["decision_scope"];
        let body = &wire["decision_bodies"][0];
        assert_eq!(scope["target"], packet.path);
        assert_eq!(
            scope["published_with_decision_bodies"][0]["id"],
            body["question_id"]
        );
        assert_eq!(
            scope["held_question_ids"][0],
            scope["context_only_no_authority"][0]["id"]
        );
        assert!(scope["held_question_ids"][0].is_string());
        assert_ne!(scope["held_question_ids"][0], body["question_id"]);
        // The publication exists in the packet, but unit 3 cites only original sources.
        review["assessments"][2]["applies_decisions"] = json!([body["question_id"]]);
        let err = WireFormat::ResponsesStrictV1
            .decode(&packet, review.clone())
            .unwrap_err();
        assert!(
            err.to_string().contains("matching verified decision body"),
            "{err}"
        );
        review["assessments"][2]["applies_decisions"] = json!([scope["held_question_ids"][0]]);
        assert!(
            WireFormat::ResponsesStrictV1
                .decode(&packet, review)
                .is_err()
        );
    }

    #[test]
    fn repeated_exact_risk_estimate_keeps_one_authorized_line() {
        let (mut packet, _) = recorded();
        let path = "01_Sources/Assets/CLARIFICATION-risk.md";
        let text = "Expected effort is two days.";
        let pending = "QA estimate pending.";
        let content = format!("1\n2\n3\n4\n5\n6\n7\n{text}\n{pending}");
        packet.sources = vec![Source {
            path: path.into(),
            sha256: hash(content.as_bytes()),
            content,
        }];
        packet.resolved_answers.clear();
        packet.path = "09_Operations/PLAN-RISK.md".into();
        packet.document_language = "en".into();
        packet.delivery_focused = false;
        packet.partial_line = Some((path.into(), 8, text.into()));
        packet.candidate = crate::workspace::note(
            json!({"type":"delivery_plan","pending_decisions":[{"question":pending}]}),
            &format!("## Estimate risk update\n{text}\n{pending}"),
        )
        .unwrap();
        packet.candidate_sha256 = hash(packet.candidate.as_bytes());
        packet.units = review_units(&packet.candidate).unwrap();
        let span = |end| json!({"source_id":1,"start_line":8,"end_line":end});
        let mut review = json!({"decision":"supported","checked_sources":[1],"question":"","body":"","findings":[],"assessments":[
        {"unit_id":1,"classification":"structural","rationale":"Heading","evidence":[]},
        {"unit_id":2,"classification":"supported","rationale":"Confirmed","evidence":[span(8)]},
        {"unit_id":3,"classification":"unknown","rationale":"Pending","evidence":[]}]});
        for format in [WireFormat::ResponsesStrictV1, WireFormat::Legacy] {
            review["assessments"][1]["evidence"] = json!([span(8)]);
            format.decode(&packet, review.clone()).unwrap();
            review["assessments"][1]["evidence"] = json!([span(8), span(8)]);
            assert_eq!(
                format.decode(&packet, review.clone()).unwrap().assessments[1]
                    .evidence
                    .len(),
                1
            );
            for hi in [9, 10] {
                review["assessments"][1]["evidence"] = json!([span(8), span(hi)]);
                assert!(format.decode(&packet, review.clone()).is_err());
            }
        }
    }

    #[test]
    fn rendered_question_identity_and_contiguous_witness_matrix() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::at(dir.path().to_owned());
        let target = "07_Decisions/QUESTION-1.md";
        std::fs::create_dir(w.path("07_Decisions").unwrap()).unwrap();
        std::fs::create_dir(w.path("09_Operations").unwrap()).unwrap();
        std::fs::write(w.path(target).unwrap(), "test").unwrap();
        let parse =
            |body: &str| QuestionText::parse(Some(&w), "09_Operations/PLAN.md", body).unwrap();
        let scope = "Delivery order?";
        for link in [
            "[[07_Decisions/QUESTION-1.md]]",
            "[[QUESTION-1]]",
            "[[QUESTION-1.md|Pending]]",
            "[[../07_Decisions/QUESTION-1]]",
            "[Pending](../07_Decisions/QUESTION-1.md \"Details\")",
            "[Pending](../07_Decisions/%51UESTION-1.md#heading)",
            "[Pending](/07_Decisions/QUESTION-1.md)",
            "[Pending](../07_Decisions/QUESTION-1.md?view=1#heading)",
        ] {
            for (words, mentions, witness) in [
                (scope, true, true),
                ("**Delivery** order?", true, true),
                ("Delivery order\\?", true, true),
                ("Delivery  order?", true, false),
                ("Delivery\torder?", true, false),
                ("Delivery&nbsp;order?", true, false),
                ("Delivery %%hidden%%order?", true, false),
                ("Delivery order? <br>", true, false),
                ("Delivery order? Delivery  order?", true, false),
                ("Manual promotion only.", false, false),
            ] {
                let body = format!("{words} {link}");
                let text = parse(&body);
                let line = &text.lines[&1];
                assert_eq!(line.links, [target], "{body}");
                assert_eq!(
                    (line.mentions(scope), line.witnesses(scope)),
                    (mentions, witness),
                    "{body}"
                );
            }
        }
        for body in [
            "Delivery [approved](../07_Decisions/QUESTION-1.md)order?",
            "[Delivery order?](../07_Decisions/QUESTION-1.md)",
            "Delivery [order?](../07_Decisions/QUESTION-1.md)",
            "Delivery order? [](../07_Decisions/QUESTION-1.md)",
            "Delivery order? [[QUESTION-1]] [[07_Decisions/QUESTION-1.md]]",
        ] {
            let text = parse(body);
            let line = &text.lines[&1];
            assert!(
                line.links.contains(&target.to_owned()) && !line.witnesses(scope),
                "{body}"
            );
        }
        std::fs::write(w.path("09_Operations/QUESTION-1.md").unwrap(), "other").unwrap();
        assert!(
            parse("Delivery order? [[QUESTION-1]]").lines[&1]
                .links
                .is_empty()
        );
        assert_eq!(
            parse("Delivery order? [[07_Decisions/QUESTION-1.md]]").lines[&1].links,
            [target]
        );
    }

    #[test]
    fn standalone_three_scopes_require_independent_unknown_units() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::at(dir.path().to_owned());
        std::fs::create_dir(w.path("07_Decisions").unwrap()).unwrap();
        let parse = |p: &Packet| {
            QuestionText::parse(Some(&w), &p.path, &parse_note(&p.candidate).unwrap().1).unwrap()
        };
        let (mut packet, mut review) = recorded();
        packet.path = "09_Operations/PLAN-CLASS.md".into();
        for answer in packet.resolved_answers.values_mut() {
            answer.discussion_basis = false;
            answer.advisory_basis = true;
        }
        let mut pending = vec![];
        let mut body =
            String::from("# Plan\nManual promotion only.\n## A\n## B\n## C\n## D\n## E\n## F\n");
        for (i, scope) in [
            "Waiting list status and notifications?",
            "Identity and duplicate requests across channels?",
            "Eligibility review scope?",
        ]
        .iter()
        .enumerate()
        {
            let id = format!("QUESTION-HOLD-{i}");
            let path = format!("07_Decisions/{id}.md");
            let content = crate::workspace::note(
                json!({"type":"question","id":id,"workflow_status":"open","title":scope}),
                scope,
            )
            .unwrap();
            std::fs::write(w.path(&path).unwrap(), &content).unwrap();
            let sha256 = hash(content.as_bytes());
            pending.push(json!({"id":id,"question_sha256":sha256,"question":scope}));
            packet.sources.push(Source {
                path: path.clone(),
                sha256,
                content,
            });
            body.push_str(&format!("Pending: {scope} [[{path}]]\n"));
        }
        let meta = json!({"type":"delivery_plan","advisory_only":true,"parents":["BRD-CLASS"],"pending_decisions":pending});
        packet.candidate = crate::workspace::note(
            meta.clone(),
            &body.replace("Waiting list status and notifications?", "Notify?"),
        )
        .unwrap();
        let err = plan_holds(&packet, &parse(&packet), |_| None).unwrap_err();
        assert_eq!(
            err.downcast_ref::<MissingScopes>().unwrap().0[0].id,
            "QUESTION-HOLD-0"
        );
        let link = "[[07_Decisions/QUESTION-HOLD-0.md]]";
        for extra in [
            "<br>",
            "[[07_Decisions/QUESTION-HOLD-1.md]]",
            link,
            "Waiting list status and notifications?",
        ] {
            packet.candidate = crate::workspace::note(
                meta.clone(),
                &body.replace(link, &format!("{link} {extra}")),
            )
            .unwrap();
            let err = plan_holds(&packet, &parse(&packet), |_| None).unwrap_err();
            let hold = &err.downcast_ref::<MissingScopes>().unwrap().0[0];
            assert_eq!(hold.id, "QUESTION-HOLD-0");
            assert_eq!(hold.linked_scope_units, [9]);
        }
        packet.candidate = crate::workspace::note(meta, &body).unwrap();
        packet.candidate_sha256 = hash(packet.candidate.as_bytes());
        packet.units = review_units(&packet.candidate).unwrap();
        packet.plan_holds = plan_holds(&packet, &parse(&packet), |_| None).unwrap();
        review["checked_sources"] = json!((1..=packet.sources.len()).collect::<Vec<_>>());
        let mut rows = vec![];
        for i in 1..=11 {
            let mut row = review["assessments"][if i == 2 || i >= 9 { 8 } else { 0 }].clone();
            row["unit_id"] = json!(i);
            rows.push(row);
        }
        review["assessments"] = json!(rows);
        for format in [WireFormat::ResponsesStrictV1, WireFormat::Legacy] {
            let mut input = review.clone();
            if format.legacy() {
                WireFormat::ResponsesStrictV1
                    .canonicalize(&packet, &mut input)
                    .unwrap();
            }
            let err = format.decode(&packet, input.clone()).unwrap_err();
            assert!(
                matches!(err.downcast_ref::<ContractConflict>(),Some(ContractConflict::HeldPlan(ids)) if ids==&[9,10,11]),
                "{err}"
            );
            // A legacy conflict may still be replayed as the failed first
            // observation, but cannot earn a retry with an unrelated pin.
            let mut restricted = packet.clone();
            let (mut meta, body) = parse_note(&restricted.candidate).unwrap();
            let cited = input["assessments"][1]["evidence"][0]["source_id"]
                .as_u64()
                .unwrap();
            let other = &packet.sources[usize::from(cited == 1)];
            meta["evidence_ranges"] =
                json!([{"path":other.path,"sha256":other.sha256,"start_line":1,"end_line":1}]);
            restricted.candidate = crate::workspace::note(meta, &body).unwrap();
            restricted.candidate_sha256 = hash(restricted.candidate.as_bytes());
            let mixed = format.decode(&restricted, input.clone()).unwrap_err();
            assert!(!repairable(&mixed));
            assert!(mixed.is::<protocol::Location>());
            let prior = format
                .decode_for(&restricted, input.clone(), Interpretation::PriorRepair)
                .unwrap_err();
            assert!(prior.is::<ContractConflict>());
            for i in 8..11 {
                let mut row = json!({"unit_id":i+1,"classification":"unknown","rationale":"Open question.","evidence":[]});
                if !format.legacy() {
                    row["applies_decisions"] = Value::Null;
                }
                input["assessments"][i] = row;
            }
            let accepted = format.decode(&packet, input.clone()).unwrap();
            let mut mixed = input.clone();
            mixed["decision"] = json!("revise_draft");
            mixed["assessments"][8]["classification"] = json!("needs_clarification");
            mixed["findings"] = json!([{"unit_id":9,"reason":"Separate the unsupported assertion.","decision_impact":"wording"}]);
            if !format.legacy() {
                for key in ["question", "suggestion", "deferred_until"] {
                    mixed["findings"][0][key] = Value::Null;
                }
            }
            assert!(matches!(
                format.decode(&packet, mixed).unwrap().decision,
                Decision::ReviseDraft
            ));
            let mut double = packet.plan_holds.clone();
            double[0].linked_scope_units.push(2);
            assert_eq!(missing_unknown(&double, &accepted), vec![2]);
            input["assessments"][8]["evidence"] = input["assessments"][1]["evidence"].clone();
            let error = format.decode(&packet, input.clone()).unwrap_err();
            assert!(
                matches!(error.downcast_ref::<ContractConflict>(), Some(ContractConflict::HeldPlan(ids)) if ids == &[9]),
                "{error}"
            );
            let mut historical = packet.clone();
            for hold in &mut historical.plan_holds {
                hold.require_empty_evidence_per_unit = false;
            }
            let bytes = serde_json::to_string(&historical).unwrap();
            assert!(!bytes.contains("require_empty_evidence_per_unit"));
            let restored: Packet = serde_json::from_str(&bytes).unwrap();
            assert_eq!(
                restored.fingerprint().unwrap(),
                historical.fingerprint().unwrap()
            );
            format.decode(&restored, input).unwrap();
            check_plan_holds(&w, &packet, &accepted, |_| None).unwrap();
            assert_eq!(accepted.assessments[1].applies_decisions.len(), 1);
        }
    }

    #[test]
    fn request_51_identifies_the_mixed_units_without_reclassifying_them() {
        let (packet, review) = recorded();
        let error = WireFormat::ResponsesStrictV1
            .decode(&packet, review)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("QUESTION-adc8d50e-1f1c-4505-b8d6-880c3f95943e")
                && error.contains("[7, 12]"),
            "{error}"
        );
    }

    #[test]
    fn first_discussion_unknown_must_address_the_linked_question() {
        for prefix in ["../07_Decisions/", "../07_Decisions/./"] {
            for (line, valid) in [
                ("通知方式尚未決定。", false),
                (
                    "[正式登入方式](../07_Decisions/QUESTION-adc8d50e-1f1c-4505-b8d6-880c3f95943e.md)仍未決定。",
                    true,
                ),
            ] {
                let (mut packet, mut review) = recorded();
                packet.candidate.push_str(&format!("\n\n{line}\n"));
                packet.candidate = packet.candidate.replace("../07_Decisions/", prefix);
                packet.candidate_sha256 = hash(packet.candidate.as_bytes());
                packet.units = review_units(&packet.candidate).unwrap();
                review["assessments"].as_array_mut().unwrap().push(json!({"unit_id":13,"classification":"unknown","evidence":[],"rationale":"Decision still open.","applies_decisions":null}));
                let original = review.clone();
                let result = WireFormat::ResponsesStrictV1.decode(&packet, review);
                if valid {
                    let expected = serde_json::to_value(result.unwrap()).unwrap();
                    let mut duplicate = original.clone();
                    let evidence = duplicate["assessments"][2]["evidence"]
                        .as_array_mut()
                        .unwrap();
                    evidence.push(evidence[0].clone());
                    for format in [WireFormat::ResponsesStrictV1, WireFormat::Legacy] {
                        let mut input = duplicate.clone();
                        if format.legacy() {
                            WireFormat::ResponsesStrictV1
                                .canonicalize(&packet, &mut input)
                                .unwrap();
                        }
                        assert_eq!(
                            serde_json::to_value(format.decode(&packet, input).unwrap()).unwrap(),
                            expected
                        );
                    }
                } else {
                    assert!(result.unwrap_err().to_string().contains("[7, 12]"));
                }
            }
        }
    }
}
