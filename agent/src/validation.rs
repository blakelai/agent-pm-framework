//! Deterministic readiness and provenance checks; findings never establish approval.
use crate::traceability::ProofUse;
use crate::{
    baselines, governance,
    locale::Catalog,
    markdown::{Prose, literal_ranges},
    profile,
    records::{self, Records, truth},
    traceability,
    workspace::{Document, Workspace},
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Finding {
    pub level: &'static str,
    pub code: &'static str,
    pub file: String,
    pub message: String,
}
#[derive(Default)]
struct Findings(Vec<Finding>);
impl Findings {
    fn add(
        &mut self,
        level: &'static str,
        code: &'static str,
        file: &str,
        message: impl Into<String>,
    ) {
        self.0.push(Finding {
            level,
            code,
            file: file.into(),
            message: message.into(),
        });
    }
    fn error(&mut self, code: &'static str, file: &str, message: impl Into<String>) {
        self.add("ERROR", code, file, message);
    }
    fn warn(&mut self, code: &'static str, file: &str, message: impl Into<String>) {
        self.add("WARN", code, file, message);
    }
    fn check<T>(&mut self, code: &'static str, file: &str, result: Result<T>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.error(code, file, format!("{error:#}"));
                None
            }
        }
    }
}
fn managed(path: &str) -> bool {
    records::MANAGED
        .iter()
        .any(|p| path.starts_with(&format!("{p}/")))
        && !path.starts_with("01_Sources/Inbox/")
        && !Path::new(path).starts_with(crate::vault_paths::WITHDRAWAL_ARCHIVE)
        && !path.split('/').any(|p| p == "Baselines")
}
fn scan(workspace: &Workspace, paths: &[String], findings: &mut Findings) -> Records {
    let mut active = vec![];
    let mut invalid_runs = vec![];
    let mut ids = BTreeSet::new();
    for folder in records::MANAGED {
        for path in paths
            .iter()
            .filter(|p| p.starts_with(&format!("{folder}/")) && managed(p))
        {
            if let Err(error) = workspace.path(path) {
                findings.error("PROPERTIES", path, error.to_string());
                continue;
            }
            if !path.ends_with(".md") {
                continue;
            }
            // Plain notes lack an ID; the separate OKF profile reports missing metadata.
            let Some(text) = findings.check("PROPERTIES", path, workspace.read(path)) else {
                continue;
            };
            if !text
                .trim_start_matches('\u{feff}')
                .replace("\r\n", "\n")
                .starts_with("---\n")
            {
                continue;
            }
            let Some(d) = findings.check("PROPERTIES", path, records::parse_document(path, &text))
            else {
                // The Properties error remains visible. A readable YAML string ID still
                // participates in collision detection, without admitting the record.
                if let Ok((meta, body)) = crate::workspace::parse_note(&text) {
                    if let Some(id) = meta["id"].as_str().filter(|id| !id.is_empty())
                        && !ids.insert(id.to_owned())
                    {
                        findings.error("DUPLICATE_ID", path, id);
                    }
                    if records::execution_claim(&meta) {
                        invalid_runs.push((
                            records::document(path, &text, meta, body),
                            format!("Invalid Test-Run properties: {path}"),
                        ));
                    }
                }
                continue;
            };
            findings.check("PROPERTY_TYPE", path, records::record_shape(&d));
            if records::execution_claim(&d.metadata) && d.kind != "test_run" {
                findings.error("TEST_RECORD", path, "Invalid execution record type");
                active.push(d);
                continue;
            }
            if d.kind == "test_run"
                && d.id
                    .as_deref()
                    .is_none_or(|id| records::identifier(id).is_err())
            {
                findings.error("TEST_RECORD", path, "Test run requires a valid ID");
                active.push(d);
                continue;
            }
            if !truth(&d.metadata["id"]) {
                continue;
            }
            let Some(id) = &d.id else { continue };
            if !ids.insert(id.clone()) {
                findings.error("DUPLICATE_ID", path, id.clone());
            }
            if !truth(&d.metadata["type"]) {
                findings.error("TYPE", path, "Missing type");
            }
            property_types(&d, findings);
            active.push(d);
        }
    }
    let mut records = Records::for_validation(
        workspace,
        active,
        paths
            .iter()
            .filter(|p| !Path::new(p).starts_with(crate::vault_paths::WITHDRAWAL_ARCHIVE))
            .cloned()
            .collect(),
    );
    records.invalid = invalid_runs;
    records.index_executions();
    records
}
fn property_types(d: &Document, findings: &mut Findings) {
    let path = &d.path;
    for field in [
        "parents",
        "basis",
        "evidence",
        "depends_on",
        "contexts",
        "satisfies",
        "origins",
        "requirements",
        "cases",
        "requirement_versions",
        "items",
        "test_runs",
        "covers_ac",
        "ac_coverage",
        "ac_requirements",
    ] {
        if let Some(value) = d.metadata.get(field) {
            if !value.is_array() {
                findings.error("PROPERTY_TYPE", path, format!("{field} must be a list"));
            } else if value.as_array().unwrap().iter().any(|v| !v.is_string()) {
                findings.error(
                    "PROPERTY_TYPE",
                    path,
                    format!("{field} entries must be strings"),
                );
            }
        }
    }
}

struct Glossary<'a> {
    document: &'a Document,
    terms: Vec<(String, Vec<String>)>,
}
fn glossaries(records: &Records) -> BTreeMap<String, Glossary<'_>> {
    let heading = Regex::new(r"\*\*([^*]+)\*\*:\s*\n").unwrap();
    let avoid = Regex::new(r"(?m)^_Avoid_:\s*(.+)$").unwrap();
    let separator = Regex::new("[,，、]").unwrap();
    records
        .active
        .iter()
        .filter(|d| d.kind == "glossary")
        .filter_map(|d| {
            let context = d.metadata["context"].as_str()?;
            let mut terms = vec![];
            for h in heading.captures_iter(&d.body) {
                let rest = &d.body[h.get(0).unwrap().end()..];
                let block = rest.split("\n**").next().unwrap();
                let avoided = avoid
                    .captures(block)
                    .map(|c| separator.split(&c[1]).map(str::to_owned).collect())
                    .unwrap_or_default();
                terms.push((h[1].into(), avoided));
            }
            Some((context.into(), Glossary { document: d, terms }))
        })
        .collect()
}
fn without_markdown_literals(body: &str) -> Cow<'_, str> {
    let mut output = String::new();
    let mut cursor = 0;
    for range in literal_ranges(body) {
        if range.end <= cursor {
            continue;
        }
        output.push_str(&body[cursor..range.start.max(cursor)]);
        output.push(if body[range.clone()].contains('\n') {
            '\n'
        } else {
            ' '
        });
        cursor = range.end;
    }
    if cursor == 0 {
        return Cow::Borrowed(body);
    }
    output.push_str(&body[cursor..]);
    Cow::Owned(output)
}

fn property_wiki_refs<'a>(value: &'a Value, refs: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => refs.extend(records::wiki_refs(text)),
        Value::Array(values) => values
            .iter()
            .for_each(|value| property_wiki_refs(value, refs)),
        Value::Object(values) => values
            .values()
            .for_each(|value| property_wiki_refs(value, refs)),
        _ => (),
    }
}

fn block_link(records: &Records, d: &Document, path: &str, fragment: &str) -> Result<bool> {
    let Some(anchor) = fragment.strip_prefix('^') else {
        return Ok(false);
    };
    let count = |body: &str| {
        Prose::new(body)
            .block_anchors()
            .filter(|(_, id)| *id == anchor)
            .count()
    };
    let found = if path == d.path {
        count(&d.body)
    } else if let Some(t) = records.active.iter().find(|t| t.path == path) {
        count(&t.body)
    } else {
        let text = profile::read_text(&records.workspace, path)?;
        count(profile::frontmatter(&text)?.1)
    };
    if found == 0 && traceability::retired::matches(records, d, path, fragment) {
        return Ok(true);
    }
    ensure!(found > 0, "Block reference not found");
    ensure!(found == 1, "Ambiguous block reference");
    Ok(false)
}

fn linked_paths(
    records: &Records,
    d: &Document,
    findings: &mut Findings,
    planned_question: bool,
) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    let mut properties = vec![];
    property_wiki_refs(&d.metadata, &mut properties);
    let prose = Prose::new(&d.body);
    let links = prose
        .parser()
        .into_offset_iter()
        .filter_map(|(event, range)| {
            prose
                .wiki_link(&event, range)
                .map(|(_, reference)| reference)
        });
    for (reference, in_body) in properties
        .into_iter()
        .map(|r| (r, false))
        .chain(links.map(|r| (r, true)))
    {
        let mut retired = false;
        findings.check(
            "LINK",
            &d.path,
            (|| -> Result<()> {
                let path = if in_body {
                    records.resolve_body_link(&d.path, reference)?
                } else {
                    records.resolve_path(reference)?
                };
                ensure!(
                    !planned_question || crate::vault_paths::readable_knowledge(&path),
                    "Question link must refer to project knowledge: {reference}"
                );
                let (target, _) = records::split_wiki_alias(reference);
                paths.insert(path.clone());
                if let Some((_, fragment)) = target.split_once('#') {
                    retired = block_link(records, d, &path, fragment)?;
                }
                Ok(())
            })(),
        );
        if retired {
            findings.warn(
                "SOURCE_BLOCK_STALE",
                &d.path,
                format!("Recheck retired block {reference}"),
            );
        }
    }
    // Markdown file links are relative to the containing note. External URLs
    // and anchors without a file do not introduce a Vault document dependency.
    for event in prose.parser() {
        use pulldown_cmark::{Event, Tag};
        let Event::Start(Tag::Link { dest_url, .. }) = &event else {
            continue;
        };
        let Some((file, suffix)) = crate::markdown::local_document_link(&event) else {
            continue;
        };
        if !planned_question && !file.ends_with(".md") {
            continue;
        }
        let resolved = records.resolve_document_file(&d.path, &file);
        let resolved = if planned_question {
            resolved.and_then(|target| {
                ensure!(crate::vault_paths::readable_knowledge(&target), "Question link must refer to project knowledge");
                Ok(target)
            }).with_context(|| {
                let relative = format!("../{file}");
                if crate::vault_paths::readable_knowledge(&file) && records.workspace.path(&file).is_ok_and(|p| p.is_file())
                    && records.resolve_body_link(&d.path, &relative).as_deref().ok() == Some(file.as_str()) {
                    format!("Invalid Markdown destination {dest_url} in {}. Verified source-relative destination: ../{dest_url}", d.path)
                } else {
                    format!("Invalid Markdown destination {dest_url} in {}. Inspect the source and supply its exact path relative to 07_Decisions/.", d.path)
                }
            })
        } else {
            resolved
        };
        if let Some(path) = findings.check("LINK", &d.path, resolved) {
            if file.ends_with(".md")
                && let Some((_, fragment)) = suffix.split_once('#')
                && findings.check(
                    "LINK",
                    &d.path,
                    block_link(records, d, &path, &crate::okf::decode(fragment)),
                ) == Some(true)
            {
                findings.warn(
                    "SOURCE_BLOCK_STALE",
                    &d.path,
                    format!("Recheck retired block {dest_url}"),
                );
            }
            paths.insert(path);
        }
    }
    paths
}
/// Validate the emitted Markdown at its final Question location before journaling the round.
pub(crate) fn check_planned_question_links(records: &Records, d: &Document) -> Result<()> {
    let mut checks = Findings::default();
    linked_paths(records, d, &mut checks, true);
    if let Some(finding) = checks.0.first() {
        anyhow::bail!(
            "{}: {}. Correct the question links and resubmit the round.",
            d.path,
            finding.message
        );
    }
    Ok(())
}
fn check_links(records: &Records, d: &Document, findings: &mut Findings) {
    linked_paths(records, d, findings, false);
}
fn agent_document(path: &str) -> bool {
    path.starts_with("90_Agent/")
        || path.starts_with("80_Templates/")
        || path.starts_with(".agents/")
        || path.starts_with("agent/")
        || [
            "AGENTS.md",
            "README.md",
            "HOME.md",
            "References.md",
            "index.md",
            "log.md",
            "00_Governance/Settings.md",
            "00_Governance/Schema.md",
            "00_Governance/Workflow.md",
            "00_Governance/Project-Setup.md",
            "00_Governance/Language-Settings.md",
            "03_Systems/OpenWiki-Integration.md",
            "00_Governance/Baselines-and-Changes.md",
            "00_Governance/Discovery-and-Prioritization.md",
            "03_Systems/Integration-Review.md",
            "06_Delivery/Planning.md",
            "08_Verification/Acceptance-and-Release.md",
            "09_Operations/Benefits-and-Costs.md",
            "tools/README.md",
        ]
        .contains(&path)
}
fn context_gap(records: &Records, d: &Document) -> Option<DraftGap> {
    if d.metadata
        .get("contexts")
        .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
    {
        return None; // Invalid types and declared references use strict validation.
    }
    let mut available = records
        .active
        .iter()
        .filter(|doc| doc.kind == "glossary")
        .filter_map(|doc| doc.metadata["context"].as_str())
        .filter(|name| name.len() <= 128 && glossary_for(records, name).is_ok_and(|g| g.is_some()))
        .take(12)
        .collect::<Vec<_>>();
    available.sort_unstable();
    Some(DraftGap {
        code: "CONTEXT",
        field: DraftField::Contexts,
        repair: format!(
            "Read CONTEXT-MAP.md and inspect project glossary contexts (up to 12): {available:?}. Cite the applicable glossary. Use its read source_ref in metadata.contexts for Chat, or its context ID in a Vault note. If absent, draft an evidence-supported glossary from project sources first. Ask only about material ambiguity. Required before promotion."
        ),
    })
}

pub(crate) fn glossary_for<'a>(records: &'a Records, name: &str) -> Result<Option<&'a Document>> {
    ensure!(!name.trim().is_empty(), "Invalid glossary context");
    let matching = |d: &&Document| d.kind == "glossary" && d.metadata["context"] == name;
    let mut found = records.active.iter().filter(matching);
    let first = found.next();
    ensure!(
        found.next().is_none() && !records.invalid.iter().map(|(d, _)| d).any(|d| matching(&d)),
        "Ambiguous or invalid glossary {name}"
    );
    if let Some(doc) = first {
        records.require_usable(&doc.path)?;
    }
    Ok(first)
}

/// Declared terminology is a direct basis. Reject any conflicting pin
/// even when another citation supplies the current hash.
pub(crate) fn glossary_pinned(doc: &Document, pins: &[Value]) -> Result<bool> {
    let mut supplied = false;
    for pin in pins.iter().filter(|p| p["path"] == doc.path) {
        ensure!(
            pin["sha256"] == doc.hash,
            "Glossary changed: {}. Reread and cite the current glossary.",
            doc.path
        );
        supplied = true;
    }
    Ok(supplied)
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DraftField {
    Contexts,
    Owner,
    Parents,
    Evidence,
    PendingDecisions,
}

/// Only construct a saveable report after the complete candidate passed the
/// scoped overlay. Invalid structure or proof returns an error, never "ready".
#[derive(Serialize)]
pub(crate) struct ValidationReport {
    subject: String,
    candidate_sha256: String,
    can_save: bool,
    pub requires_review: bool,
    pub gaps: Vec<DraftGap>,
    findings: Vec<Finding>,
    related_records: BTreeSet<String>,
    proof: &'static str,
    blocked_operations: Vec<&'static str>,
    pub affected_documents: Vec<String>,
}
impl ValidationReport {
    pub fn readiness(&self) -> &'static str {
        if self.gaps.is_empty() {
            "ready"
        } else {
            "partial"
        }
    }
    pub fn draft(w: &Workspace, packet: &crate::grounding::Packet, args: &Value) -> Result<Self> {
        let mut records = Records::for_edit(w)?;
        let doc = crate::records::parse_document(&packet.path, &packet.candidate)?;
        records.overlay(&doc);
        let mut checks = Findings::default();
        let related_records = change_references(&records, &doc, &mut checks);
        let policy = DraftPolicy {
            recorded_holds: None,
            delivery_focused: w.delivery_focused()?,
            allow_partial: true,
        };
        let language = crate::locale::language_tag(&w.language()?)?;
        inspect_record(
            &records,
            ProofUse::Current,
            policy,
            &doc,
            Some(&language),
            &glossaries(&records),
            &mut checks,
        );
        let findings = checks.0;
        for finding in findings.iter().filter(|f| f.level == "ERROR") {
            ensure!(
                provisional_draft(&doc)
                    && matches!(
                        finding.code,
                        "OWNERSHIP" | "EVIDENCE_REQUIRED" | "TRACEABILITY"
                    ),
                "{}: {}: {}",
                finding.file,
                finding.code,
                finding.message
            );
        }
        let expected = args["expected_hash"].as_str();
        let requires_review = expected != Some(&packet.candidate_sha256)
            && !crate::draft_lifecycle::status_repair(w, &doc.path, expected, &packet.candidate)?;
        let mut gaps = draft_gaps(&records, &doc);
        for f in &findings {
            if f.level == "ERROR" && !gaps.iter().any(|g| g.code == f.code) {
                gaps.push(DraftGap {
                    code: f.code,
                    field: if f.code == "OWNERSHIP" {
                        DraftField::Owner
                    } else {
                        DraftField::Parents
                    },
                    repair: f.message.clone(),
                });
            }
        }
        let affected_documents = records
            .active
            .iter()
            .filter(|d| {
                d.path != doc.path
                    && change_references(&records, d, &mut Findings::default()).contains(&doc.path)
            })
            .map(|d| d.path.clone())
            .collect();
        let blocked_operations = if gaps.is_empty() {
            vec![]
        } else {
            vec!["rely_on_incomplete_scope", "promote"]
        };
        Ok(Self {
            subject: doc.path,
            candidate_sha256: packet.candidate_sha256.clone(),
            can_save: true,
            findings,
            related_records,
            proof: "current_candidate_and_pins",
            requires_review,
            gaps,
            blocked_operations,
            affected_documents,
        })
    }
}

#[derive(Serialize)]
pub(crate) struct DraftGap {
    pub code: &'static str,
    pub field: DraftField,
    pub repair: String,
}

// Only declared dependencies of this candidate. A valid inherited product
// chain deliberately returns an empty slice from evidence_links.
pub(crate) fn draft_gaps(records: &Records, d: &Document) -> Vec<DraftGap> {
    let mut gaps = vec![];
    if d.metadata["pending_decisions"]
        .as_array()
        .is_some_and(|p| !p.is_empty())
    {
        gaps.push(DraftGap {code:"PENDING_DECISIONS",field:DraftField::PendingDecisions,repair:"Keep the referenced decisions unknown. Resolve and adopt them before relying on dependent claims.".into()});
    }
    if !matches!(d.kind.as_str(), "brd" | "prd" | "requirement" | "pbi") {
        return gaps;
    }
    if let Some(gap) = context_gap(records, d) {
        gaps.push(gap);
    }
    if let Err(e) = traceability::evidence_links(records, d) {
        gaps.push(DraftGap {
            code:"EVIDENCE_REQUIRED",
            field:DraftField::Evidence,
            repair:format!("{e:#}. Cite the applicable original range or repair the verified parent chain. Include selected EVD records and originals in citations."),
        });
    }
    gaps
}

fn context_names(m: &Value) -> Vec<&str> {
    m["contexts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}
fn terminology(
    records: &Records,
    d: &Document,
    contexts: &BTreeMap<String, Glossary<'_>>,
    findings: &mut Findings,
) {
    let names = context_names(&d.metadata);
    let multi = names.iter().copied().collect::<BTreeSet<_>>().len() > 1;
    if multi {
        findings.warn("MULTI_CONTEXT_REVIEW", &d.path, "Review terminology by passage in this multi-context document; global replacements are not inferred");
    }
    let prose = Prose::new(&d.body);
    let authored = without_markdown_literals(prose.text())
        .lines()
        .filter(|line| !line.starts_with('>'))
        .collect::<Vec<_>>()
        .join("\n");
    for name in names {
        if let Err(error) = glossary_for(records, name) {
            findings.error("CONTEXT", &d.path, error.to_string());
            continue;
        }
        let Some(glossary) = contexts.get(name) else {
            findings.error("CONTEXT", &d.path, format!("Unknown context: {name}"));
            continue;
        };
        if d.metadata["doc_status"] == "approved"
            && glossary.document.metadata["doc_status"] != "approved"
        {
            findings.error(
                "GLOSSARY_UNCONFIRMED",
                &d.path,
                format!("Glossary is not approved: {name}"),
            );
        }
        if multi {
            continue;
        }
        for (canonical, avoids) in &glossary.terms {
            for term in avoids
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && *s != "無")
            {
                let pattern = if term.is_ascii() {
                    format!(r"(?i)(?:^|[^\w]){}(?:$|[^\w])", regex::escape(term))
                } else {
                    format!("(?i){}", regex::escape(term))
                };
                if Regex::new(&pattern).unwrap().is_match(&authored) {
                    findings.warn("TERMINOLOGY", &d.path, format!("{name}: review term \"{term}\"; suggested canonical term \"{canonical}\""));
                }
            }
        }
    }
}
fn require_targets(
    records: &Records,
    refs: Option<&Value>,
    expected: &[&str],
    missing: &str,
) -> Result<Vec<Document>> {
    let targets = records.targets(refs, expected)?;
    ensure!(!targets.is_empty(), "{missing}");
    Ok(targets)
}
pub(crate) const ENABLER_ORIGINS: &[&str] = &[
    "system_analysis",
    "design",
    "decision",
    "requirement",
    "question",
];

fn pbi(
    records: &Records,
    usage: ProofUse,
    d: &Document,
    parents: &[Document],
    contexts: &BTreeMap<String, Glossary<'_>>,
    findings: &mut Findings,
) {
    let m = &d.metadata;
    let work = m["work_type"].as_str().unwrap_or("");
    let delivery = m["delivery_status"].as_str().unwrap_or("");
    let requirements = findings
        .check(
            "REQUIREMENT_LINK",
            &d.path,
            records.targets(m.get("satisfies"), &["requirement"]),
        )
        .unwrap_or_default();
    if ["feature", "migration"].contains(&work) && requirements.is_empty() {
        findings.error(
            "REQUIREMENT_LINK",
            &d.path,
            "Feature/migration work needs atomic requirements",
        );
    }
    let allowed = traceability::Relation::Origins.expected(d);
    if !allowed.is_empty() {
        findings.check(
            "WORK_ORIGIN",
            &d.path,
            require_targets(records, m.get("origins"), allowed, "Missing work origin"),
        );
    }
    if work == "spike"
        && (!truth(&m["research_question"]) || !m["timebox_days"].as_f64().is_some_and(|v| v > 0.))
    {
        findings.error(
            "SPIKE_CONTRACT",
            &d.path,
            "Spike needs a research question and positive timebox_days",
        );
    }
    let acs = traceability::declared_criteria(&d.body);
    if acs.is_empty() {
        findings.error(
            "AC_REQUIRED",
            &d.path,
            "Provide numbered outcome/acceptance criteria",
        );
    }
    if ["ready", "in_progress", "blocked", "done"].contains(&delivery) {
        if !["ready_by", "ready_at", "readiness_evidence"]
            .iter()
            .all(|k| truth(&m[k]))
        {
            findings.error(
                "READINESS_RECORD",
                &d.path,
                "Provide an actual team readiness record",
            );
        }
        if ["feature", "migration"].contains(&work) {
            let checked = (|| -> Result<Vec<String>> {
                let baseline = m["baseline_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .context("Executing feature/migration work must pin baseline_id")?;
                let (manifest, _) = baselines::approval(records, baseline)?;
                let mut required: BTreeSet<&str> = parents
                    .iter()
                    .chain(&requirements)
                    .filter_map(|d| d.id.as_deref())
                    .collect();
                required.extend(
                    context_names(m)
                        .iter()
                        .filter_map(|c| contexts.get(*c))
                        .filter_map(|g| g.document.id.as_deref()),
                );
                ensure!(
                    required
                        .iter()
                        .all(|id| manifest["documents"].get(*id).is_some()),
                    "Baseline must include PRD, requirements and applicable glossaries"
                );
                let mut warnings = vec![];
                for req in &requirements {
                    if manifest["documents"][req.id.as_deref().unwrap()]["content_sha256"]
                        != records::content_hash(&req.metadata, &req.body)?
                    {
                        warnings.push(format!("Current requirement differs from the execution baseline; PBI remains pinned to {baseline}"));
                    }
                }
                Ok(warnings)
            })();
            if let Some(messages) = findings.check("EXECUTION_BASELINE", &d.path, checked) {
                for m in messages {
                    findings.warn("NEWER_DRAFT", &d.path, m);
                }
            }
        }
    }
    if delivery != "done" {
        if m["ac_coverage"].as_array().is_some_and(|a| !a.is_empty()) {
            findings.check("AC_COVERAGE", &d.path, traceability::acceptance(records, d));
        }
        return;
    }
    for field in ["acceptance_evidence", "dod_evidence"] {
        findings.check(
            if field == "acceptance_evidence"
                && traceability::requires_case(work)
                && usage != ProofUse::Recorded
            {
                "DONE_TEST_RESULTS"
            } else {
                "DONE_EVIDENCE"
            },
            &d.path,
            if usage == ProofUse::Recorded {
                require_targets(records, m.get(field), &[], &format!("Missing {field}"))
            } else {
                crate::delivery::completion(records, d, field)
            },
        );
    }
    if !traceability::requires_case(work) {
        return;
    }
    let Some(links) = findings.check(
        "AC_COVERAGE",
        &d.path,
        traceability::facts_for(records, d, usage),
    ) else {
        return;
    };
    if usage == ProofUse::Recorded
        && links.errors.is_empty()
        && let Err(e) = traceability::acceptance(records, d)
    {
        findings.warn(
            "AC_SCOPE",
            &d.path,
            format!("Recorded evidence only. Review before reuse. {e}"),
        );
    }
    for error in links.errors {
        findings.error("AC_COVERAGE", &d.path, error);
    }
    if usage != ProofUse::Recorded && requirements.len() > 1 {
        for ac in &acs {
            findings.check(
                "AC_SCOPE",
                &d.path,
                traceability::criterion_requirements(records, d, ac),
            );
        }
    }
    let mapped: BTreeSet<_> = links.designs.keys().cloned().collect();
    if mapped != acs {
        findings.error(
            "AC_COVERAGE",
            &d.path,
            "Not all acceptance criteria are covered",
        );
    }
    if ["feature", "migration"].contains(&work) && !requirements.is_empty()
        || work == "bug" && usage != ProofUse::Recorded
    {
        findings.check(
            "DONE_TEST_RESULTS",
            &d.path,
            (|| -> Result<()> {
                let baseline = m["baseline_id"].as_str();
                let pinned = requirements
                    .iter()
                    .map(|d| {
                        if let Some(id)=baseline{baselines::pinned_document(records, id, d.id.as_deref().unwrap())}else{Ok(d.clone())}
                    })
                    .collect::<Result<Vec<_>>>()?;
                let case_ids: BTreeSet<_> = links
                    .designs
                    .values()
                    .chain(links.explicit.values())
                    .flatten()
                    .collect();
                let cases = case_ids
                    .into_iter()
                    .map(|id| records.by_id(id).cloned())
                    .collect::<Result<Vec<_>>>()?;
                let runs = records.targets(m.get("acceptance_evidence"), &["test_run"])?;
                // The attachment records which evidence was accepted. Only
                // historical inspection may restrict selection to that list.
                let candidates: Vec<_> = match usage {
                    ProofUse::Current | ProofUse::Candidate(_,_) => records.execution_inventory().collect(),
                    ProofUse::Recorded => runs.iter().collect(),
                };
                let mut latest = traceability::results_for(
                    records,
                    &cases,
                    &pinned,
                    candidates,
                    usage,
                    baseline,
                )?;
                latest.retain(|_, winner| runs.iter().any(|linked| linked.path == winner.path));
                ensure!(
                    latest.values().all(|r| r.metadata["result"] == "passed")
                        && links
                            .explicit
                            .values()
                            .flatten()
                            .all(|id| latest.contains_key(id))
                        && links
                            .designs
                            .iter()
                            .all(|(ac, ids)| links.explicit.contains_key(ac)
                                || ids.iter().any(|id| latest.contains_key(id))),
                    "Latest applicable test result must pass and appear in acceptance_evidence for every required AC"
                );
                Ok(())
            })(),
        );
    }
}
fn file_hash(path: &Path) -> Result<String> {
    ensure!(
        fs::metadata(path)?.is_file(),
        "Expected a regular source file"
    );
    let mut input = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn repository_root(workspace: &Workspace, repo: &Document) -> Result<PathBuf> {
    let value = records::string(&repo.metadata, "repo_path")?;
    let path = if let Some(rest) = value.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME").context("Cannot resolve repository home directory")?)
            .join(rest)
    } else {
        PathBuf::from(value)
    };
    let path = if path.is_absolute() {
        path
    } else {
        workspace.path(path.to_str().context("Repository path must be UTF-8")?)?
    };
    let path = path
        .canonicalize()
        .context("Repository path does not exist")?;
    ensure!(path.is_dir(), "Repository path is not a directory");
    Ok(path)
}
/// Apply native provenance rules to one declared EVD, without importing
/// unrelated findings or requiring formal source review for draft work.
pub(crate) fn evidence_errors(records: &Records, evidence: &Document) -> Vec<Finding> {
    let mut findings = Findings::default();
    source(records, evidence, &mut findings);
    findings
        .0
        .into_iter()
        .filter(|f| f.level == "ERROR")
        .collect()
}

fn source(records: &Records, d: &Document, findings: &mut Findings) {
    let w = &records.workspace;
    let m = &d.metadata;
    if d.kind == "source" {
        let checked = (|| -> Result<String> {
            let asset = records::string(m, "asset")?;
            ensure!(
                asset.starts_with("01_Sources/Assets/"),
                "Archived source must be in 01_Sources/Assets"
            );
            file_hash(&w.path(&asset)?)
        })();
        if let Some(hash) = findings.check("SOURCE_MISSING", &d.path, checked)
            && m["sha256"] != hash
        {
            findings.error("SOURCE_CHANGED", &d.path, "Archived source hash mismatch");
        }
        let review = crate::reviews::summary(records, d);
        if review.state == "inbox_accepted" && m["extraction_status"] == "visual_review_required" {
            findings.warn("VISUAL_REVIEW_REQUIRED", &d.path, "Inbox placement recorded. Inspect the original before relying on visual or layout-dependent claims.");
        }
        if !review.source_usable() {
            findings.warn(
                "SOURCE_REVIEW",
                &d.path,
                format!(
                    "Source review pending: {}",
                    m["extraction_status"].as_str().unwrap_or("None")
                ),
            );
        }
    }
    if d.kind != "evidence" {
        return;
    }
    let verified = crate::reviews::summary(records, d).verified;
    if !truth(&m["locator"]) || !truth(&m["assertion_type"]) {
        findings.error(
            "EVIDENCE_METADATA",
            &d.path,
            "Missing locator or assertion_type",
        );
    }
    if !verified {
        findings.warn(
            "EVIDENCE_REVIEW",
            &d.path,
            "Evidence needs source review; verified does not mean business approval",
        );
    }
    if truth(&m["repo_id"]) {
        let checked = (|| -> Result<()> {
            let repo_id = records::string(m, "repo_id")?;
            let repo = records.repository(&repo_id)?;
            let root = repository_root(w, repo)?;
            let relative = records::string(m, "source_path")?;
            let current = Workspace::at(root).path(&relative)?;
            if file_hash(&current)? != m["source_sha256"] {
                findings.add(
                    if verified { "ERROR" } else { "WARN" },
                    "STALE_EVIDENCE",
                    &d.path,
                    "Referenced repository file changed; review evidence again",
                );
            }
            let snapshot = records::string(m, "snapshot_id")?;
            let manifest: Value = serde_json::from_str(&profile::read_text(
                w,
                &format!("03_Systems/Snapshots/{snapshot}/manifest.json"),
            )?)?;
            ensure!(
                manifest["files"].is_object(),
                "Snapshot manifest needs a files mapping"
            );
            if manifest["files"][&relative] != m["source_sha256"] {
                findings.add(
                    "ERROR",
                    "SNAPSHOT_MISMATCH",
                    &d.path,
                    "Evidence and snapshot versions differ",
                );
            }
            if truth(&manifest["openwiki_active_run"]) {
                findings.add(
                    "WARN",
                    "OPENWIKI_INCOMPLETE",
                    &d.path,
                    "OpenWiki had an unfinished run when captured",
                );
            }
            Ok(())
        })();
        findings.check("EVIDENCE_SOURCE", &d.path, checked);
    } else if truth(&m["source_id"]) {
        let checked = records::string(m, "source_id").and_then(|id| records.by_id(&id));
        if let Some(source) = findings.check("EVIDENCE_SOURCE", &d.path, checked) {
            if source.metadata["sha256"] != m["source_sha256"] {
                findings.error(
                    "STALE_EVIDENCE",
                    &d.path,
                    "Source version differs from evidence",
                );
            }
            let review = crate::reviews::summary(records, source);
            if verified
                && !(review.verified
                    || review.source_usable()
                        && source.metadata["extraction_status"] == "text_extracted")
            {
                findings.error(
                    "VISUAL_REVIEW_REQUIRED",
                    &d.path,
                    "Original material review is incomplete",
                );
            }
        }
    } else {
        findings.error(
            "EVIDENCE_SOURCE",
            &d.path,
            "Evidence must identify material or repository provenance",
        );
    }
}

/// Assignment, readiness or baseline ends provisional treatment.
fn provisional_draft(d: &Document) -> bool {
    let m = &d.metadata;
    if !m["sprint"].is_null()
        || !m["workflow_status"].is_null()
        || ["baseline_id", "ready_at", "ready_by", "readiness_evidence"]
            .iter()
            .any(|key| truth(&m[*key]))
    {
        return false;
    }
    if d.kind == "pbi" {
        m["delivery_status"] == "proposed"
            && (m["doc_status"].is_null() || m["doc_status"] == "draft")
    } else {
        matches!(d.kind.as_str(), "brd" | "prd" | "requirement")
            && m["doc_status"] == "draft"
            && records::positive_version(m).is_ok()
    }
}
// Public provenance and recorded holds identify Questions to check. Only a
// unique current source pin can satisfy the check. Coordinates are optional.
fn pending_inventory(
    records: &Records,
    d: &Document,
    recorded: Option<&BTreeSet<String>>,
) -> Result<bool> {
    let m = &d.metadata;
    let declared = m.get("pending_decisions").is_some();
    if !crate::draft_lifecycle::managed(m) {
        return Ok(declared);
    }
    let references: BTreeSet<_> = traceability::recorded_paths(m)
        .chain(recorded.into_iter().flatten().map(String::as_str))
        .chain(
            m["evidence_ranges"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r["path"].as_str()),
        )
        .filter(|p| p.starts_with("07_Decisions/"))
        .collect();
    let open = records
        .active
        .iter()
        .filter(|q| {
            q.kind == "question"
                && q.metadata["workflow_status"] == "open"
                && q.metadata.get("clarification_schema").is_some()
                && references.contains(q.path.as_str())
        })
        .collect::<Vec<_>>();
    if open.is_empty() && !declared {
        return Ok(false);
    }
    let parents = match d.kind.as_str() {
        "brd" => Vec::new(),
        // An open reference always requires validation, even if an editor
        // removed advisory metadata. Closed pre-contract risk addenda retain
        // their historical warning under the original discussion contract.
        "delivery_plan" | "plan"
            if crate::draft_lifecycle::discussion(m, &d.path) || !open.is_empty() =>
        {
            records.targets(m.get("parents"), &["brd"])?
        }
        kind if crate::grounding::design_parent(kind).is_some() => {
            crate::claims::lineage::recorded_design(records, d)?
        }
        _ => return Ok(declared),
    };

    use crate::draft_lifecycle::{ConditionalPlan, conditional_plan};
    let purpose = conditional_plan(m, &d.path);
    let mut expected = BTreeMap::new();
    for q in open {
        let path = &q.path;
        let context = crate::clarification::VerifiedDecisionContext::resolve(records, q)?;
        let root = if purpose == Some(ConditionalPlan::Packages) {
            // The operator confirmed the BRD bytes, including the full pending
            // ledger. Earlier BRDs did not also list Questions as sources.
            let parent = parents.first().context("Missing package BRD")?;
            ensure!(
                context.direct.contains(&parent.path),
                "Package hold is outside its BRD"
            );
            BTreeSet::from([parent.path.clone()])
        } else if let Some(root) = context.pending_roots(records, &d.path, &parents)? {
            root
        } else {
            continue;
        };
        let id = q.id.as_deref().context("Missing pending Question ID")?;
        ensure!(
            *path == format!("07_Decisions/{id}.md")
                && m["sources"].as_array().is_some_and(|pins| {
                    let mut matching = pins.iter().filter(|pin| pin["resource"] == *path);
                    matching.next().is_some_and(|pin| pin["sha256"] == q.hash)
                        && matching.next().is_none()
                }),
            "Invalid or stale pending Question pin for {id}"
        );
        expected.insert(id, (q, root));
    }
    if expected.is_empty() && !declared {
        return Ok(false);
    }
    if matches!(d.kind.as_str(), "plan" | "delivery_plan") {
        ensure!(
            purpose.is_some(),
            "Open decisions require an unassigned discussion, scoped proposal or confirmed package forecast"
        );
    }
    let rows = m["pending_decisions"]
        .as_array()
        .context("Expected pending Question references")?;
    ensure!(
        !rows.is_empty() && m["doc_status"] == "draft",
        "Expected a provisional document"
    );
    let mut questions = Vec::new();
    for row in rows {
        let id = records::string(row, "id")?;
        let (q, root) = expected
            .remove(id.as_str())
            .with_context(|| format!("Unexpected, repeated or unpinned pending Question {id}"))?;
        questions.push(q);
        ensure!(
            crate::clarification::matches_pending_roots(row, &root)
                && row["question_sha256"] == q.hash
                && row["question"] == q.title,
            "Pending Question {id} changed. Review the current decision and revise the draft."
        );
    }
    ensure!(
        expected.is_empty(),
        "Missing pending Questions: {:?}",
        expected.keys()
    );
    match purpose {
        Some(ConditionalPlan::Packages) => {
            let pending = questions
                .iter()
                .map(|q| {
                    Ok((
                        records::string(&q.metadata, "id")?,
                        q.title.clone(),
                        q.hash.clone(),
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            let parent = parents
                .first()
                .context("Expected a BRD for package forecast")?;
            let rendered = crate::grounding::package_forecast::render(
                &records.workspace,
                m,
                &parent.path,
                &pending,
            )?;
            ensure!(
                rendered.trim() == d.body.trim(),
                "Package forecast differs from the confirmed inputs"
            );
        }
        Some(ConditionalPlan::Proposal) => {
            ensure!(questions.len() == 1, "Expected a single scoped proposal");
            crate::clarification::proposal_basis(records, questions[0], &d.path, |doc| {
                m["sources"].as_array().is_some_and(|pins| {
                    pins.iter()
                        .any(|pin| pin["resource"] == doc.path && pin["sha256"] == doc.hash)
                })
            })?;
        }
        _ => crate::grounding::audit_holds(records, d, &questions)?,
    }
    Ok(true)
}

#[derive(Clone, Copy)]
struct DraftPolicy<'a> {
    recorded_holds: Option<&'a BTreeSet<String>>,
    delivery_focused: bool,
    allow_partial: bool,
}
impl DraftPolicy<'_> {
    const STRICT: Self = Self {
        recorded_holds: None,
        delivery_focused: false,
        allow_partial: false,
    };
}

fn inspect_record(
    records: &Records,
    usage: ProofUse,
    policy: DraftPolicy,
    d: &Document,
    language: Option<&str>,
    contexts: &BTreeMap<String, Glossary<'_>>,
    findings: &mut Findings,
) {
    let delivery_focused = policy.delivery_focused;
    let m = &d.metadata;
    let kind = d.kind.as_str();
    findings.check(
        "CALCULATION",
        &d.path,
        crate::grounding::calculations::audit(&records.workspace, m, &d.body),
    );
    findings.check(
        "EXTRACTION_PROVENANCE",
        &d.path,
        crate::source_navigation::check_extracted_ranges(&records.workspace, m),
    );
    if kind == "pbi" {
        findings.check(
            "ESTIMATE",
            &d.path,
            crate::planning::estimates::validate(m, &d.body),
        );
    }
    let pending = findings.check(
        "PENDING_DECISIONS",
        &d.path,
        pending_inventory(records, d, policy.recorded_holds),
    ) == Some(true);
    if pending {
        findings.warn("PENDING_DECISIONS",&d.path,"Dependent claims remain provisional until the referenced decisions are resolved and adopted.");
    }
    if kind == crate::reviews::KIND
        && findings
            .check(
                "MATERIAL_REVIEW",
                &d.path,
                crate::reviews::check(records, d),
            )
            .is_some()
        && let Err(e) = crate::reviews::current(records, d)
    {
        findings.warn("MATERIAL_REVIEW_STALE", &d.path, e.to_string());
    }
    if kind == "question" && m.get("clarification_schema").is_some() {
        findings.check(
            "CLARIFICATION_SCOPE",
            &d.path,
            crate::clarification::check(records, d),
        );
    }
    findings.check(
        "DELIVERY_WORKFLOW",
        &d.path,
        crate::delivery::check_for(records, d, usage),
    );
    if let Some(language) = language
        && [
            "brd",
            "prd",
            "requirement",
            "glossary",
            "pbi",
            "system_analysis",
            "testcase",
            "decision",
            "contract",
            "design",
            "material_review",
        ]
        .contains(&kind)
    {
        let expected = if agent_document(&d.path) {
            "en"
        } else {
            language
        };
        if m["language"] != expected {
            findings.warn("DOCUMENT_LANGUAGE", &d.path, format!("Declared language is missing or differs from {expected}; review or migrate the authorized scope without changing historical baselines"));
        }
    }
    if kind == "project" && m["workflow_status"] == "unconfigured" {
        findings.warn("PROJECT_SETUP", &d.path, "Complete Project setup; no scope, resource commitments or delivery baseline have been recorded");
    }
    if baselines::DOCUMENT_TYPES.contains(&kind) {
        if ![
            Some("draft"),
            Some("in_review"),
            Some("approved"),
            Some("retired"),
        ]
        .contains(&m["doc_status"].as_str())
            || records::positive_version(m).is_err()
        {
            findings.error(
                "DOCUMENT_STATE",
                &d.path,
                "Controlled documents need doc_status and a positive integer version",
            );
        }
        if m.get("workflow_status").is_some() {
            findings.error(
                "LEGACY_STATUS",
                &d.path,
                "Use doc_status for controlled-document state",
            );
        }
    }
    if kind == "pbi" {
        if ![
            Some("proposed"),
            Some("ready"),
            Some("in_progress"),
            Some("blocked"),
            Some("done"),
            Some("cancelled"),
        ]
        .contains(&m["delivery_status"].as_str())
        {
            findings.error("DELIVERY_STATE", &d.path, "Invalid delivery_status");
        }
        if m.get("workflow_status").is_some() {
            findings.error(
                "LEGACY_STATUS",
                &d.path,
                "Use delivery_status for PBI execution state",
            );
        }
        if ![
            Some("feature"),
            Some("bug"),
            Some("enabler"),
            Some("spike"),
            Some("migration"),
        ]
        .contains(&m["work_type"].as_str())
        {
            findings.error("WORK_TYPE", &d.path, "Specify work_type");
        }
    }
    if ["brd", "prd", "requirement", "pbi"].contains(&kind) {
        if delivery_focused {
            if m["owner"]
                .as_str()
                .is_none_or(|owner| owner.trim().is_empty())
            {
                if provisional_draft(d) && (m["owner"].is_null() || m["owner"].is_string()) {
                    findings.warn("DRAFT_OWNER_UNKNOWN", &d.path, "Draft owner is unspecified. Record the actual owner before review, sprint assignment or readiness.");
                } else {
                    findings.error("OWNERSHIP", &d.path, "Specify the actual owner");
                }
            }
        } else if !truth(&m["owner"]) {
            findings.error("OWNERSHIP", &d.path, "Specify owner and contexts");
        }
        if let Some(gap) = context_gap(records, d) {
            if policy.allow_partial && provisional_draft(d) && records::positive_version(m).is_ok()
            {
                findings.warn(gap.code, &d.path, gap.repair);
            } else {
                findings.error(
                    gap.code,
                    &d.path,
                    "Specify the applicable domain contexts using actual project glossary records",
                );
            }
        }
        let evidence = findings
            .check(
                "EVIDENCE_REQUIRED",
                &d.path,
                traceability::evidence_links(records, d),
            )
            .unwrap_or_default();
        let expected = traceability::Relation::Parents.expected(d);
        let declared = m["parents"].as_array().cloned().unwrap_or_default();
        // Invalid REQ parents have their own diagnostic. Compare explicit
        // PBI parents only when the upstream has a resolvable product scope.
        let infer = kind == "pbi"
            && !expected.is_empty()
            && (usage != ProofUse::Recorded
                || declared.is_empty()
                || traceability::Relation::Satisfies
                    .targets(records, d)
                    .is_ok_and(|reqs| {
                        reqs.iter().all(|req| {
                            traceability::Relation::Parents
                                .targets(records, req)
                                .is_ok()
                        })
                    }));
        let parents = findings
            .check(
                "PARENT_TYPE",
                &d.path,
                if infer {
                    traceability::product_parents(records, d)
                } else {
                    records.targets(Some(&json!(declared)), expected)
                },
            )
            .unwrap_or_default();
        if !expected.is_empty() && declared.is_empty() && parents.is_empty() {
            findings.error(
                "TRACEABILITY",
                &d.path,
                format!("Missing upstream {}", expected[0]),
            );
        }
        for reference in evidence.iter().filter_map(Value::as_str) {
            if let Ok(e) = records.resolve(reference) {
                if e.kind != "evidence" {
                    findings.error("EVIDENCE_TYPE", &d.path, "Evidence field must link to EVD");
                } else if m["doc_status"] == "approved"
                    && !crate::reviews::summary(records, &e).verified
                {
                    findings.error("UNVERIFIED_EVIDENCE", &d.path, e.id.unwrap_or_default());
                }
            }
        }
        terminology(records, d, contexts, findings);
        if kind == "pbi" {
            // A duplicate owner already has an identity error. Resolving
            // its labels would repeat that error once per criterion.
            if d.id.as_deref().is_some_and(|id| records.by_id(id).is_ok())
                && (m.get("ac_requirements").is_some()
                    || m["satisfies"].as_array().is_some_and(|a| a.len() > 1))
            {
                for ac in traceability::declared_criteria(&d.body) {
                    if let Err(e) = traceability::criterion_requirements(records, d, &ac) {
                        findings.warn("AC_SCOPE", &d.path, e.to_string());
                    }
                }
            }
            pbi(records, usage, d, &parents, contexts, findings);
        }
        if m["doc_status"] == "draft" || m["delivery_status"] == "proposed" {
            findings.warn(
                "DRAFT",
                &d.path,
                "Draft/proposed work is not a team delivery commitment",
            );
        }
    }
    if kind == "testcase" {
        if m.get("covers_ac").is_some() {
            findings.check(
                "AC_COVERAGE",
                &d.path,
                traceability::scope_for(records, m, usage),
            );
        }
        findings.check(
            "TEST_TRACE",
            &d.path,
            traceability::scope_for(records, m, usage).and_then(|scope| {
                ensure!(
                    !scope.criteria.is_empty() || !scope.requirements.is_empty(),
                    "Test case must link to requirements or exact criteria"
                );
                Ok(())
            }),
        );
    }
    if kind == "test_run" {
        if ![Some("passed"), Some("failed"), Some("blocked")].contains(&m["result"].as_str()) {
            findings.error("TEST_RESULT", &d.path, "Invalid test result");
        }
        findings.check(
            "TEST_TRACE",
            &d.path,
            traceability::Relation::Cases.targets(records, d),
        );
        let frozen = m.get("execution_scope").is_some();
        if !frozen
            && records
                .targets(m.get("cases"), &["testcase"])
                .is_ok_and(|cases| {
                    cases.iter().any(|tc| {
                        tc.metadata["covers_ac"]
                            .as_array()
                            .is_some_and(|v| !v.is_empty())
                    })
                })
        {
            findings.warn("LEGACY_EXECUTION_SCOPE",&d.path,"Historical requirement evidence only. No frozen case or criterion proof for a new transition.");
        }
        if frozen {
            findings.check(
                "EXECUTION_SCOPE",
                &d.path,
                traceability::execution::validate(m),
            );
        }
        if ![
            "executed_at",
            "executed_by",
            "environment",
            "build",
            "evidence",
        ]
        .iter()
        .all(|k| truth(&m[k]))
            || (frozen && !traceability::execution::actual_metadata(m))
            || (!frozen && !truth(&m["requirement_versions"]))
        {
            findings.error("TEST_RECORD", &d.path, "Missing execution time, actor, environment, build, evidence or requirement versions");
        }
    }
    if ["risk", "issue", "action", "question"].contains(&kind)
        && ![Some("closed"), Some("resolved")].contains(&m["workflow_status"].as_str())
        && (!truth(&m["owner"]) || !truth(&m["due_date"]))
    {
        findings.warn(
            "FOLLOWUP_OWNER",
            &d.path,
            "Open follow-up needs an owner and due date",
        );
    }
    source(records, d, findings);
    if matches!(
        kind,
        "pbi"
            | "decision"
            | "plan"
            | "delivery_plan"
            | "prd"
            | "requirement"
            | "system_analysis"
            | "design"
            | "contract"
            | "glossary"
            | "brd"
    ) {
        let errors = if usage == ProofUse::Recorded {
            traceability::inspect_edges(records, d)
        } else {
            traceability::lineage_from(records, d)
                .err()
                .into_iter()
                .collect()
        };
        for err in errors {
            if usage == ProofUse::Recorded
                && let Some(link) = err.downcast_ref::<traceability::LinkError>()
            {
                let covered = match link.relation {
                    traceability::Relation::Origins => "WORK_ORIGIN",
                    traceability::Relation::Parents => "PARENT_TYPE",
                    traceability::Relation::Evidence => "EVIDENCE_TYPE",
                    traceability::Relation::Satisfies => "REQUIREMENT_LINK",
                    _ => "",
                };
                // The inventory already reports an invalid upstream edge or
                // duplicate identity at its source. Avoid multiplying findings.
                if link.consumer != d.path
                    || findings
                        .0
                        .iter()
                        .any(|f| f.file == d.path && f.code == covered)
                    || records
                        .resolve_path(&link.reference)
                        .ok()
                        .and_then(|path| records.active.iter().find(|t| t.path == path))
                        .is_some_and(|t| {
                            findings.0.iter().any(|f| {
                                f.code == "DUPLICATE_ID" && Some(&f.message) == t.id.as_ref()
                            })
                        })
                {
                    continue;
                }
            }
            findings.check::<()>("DEPENDENCY", &d.path, Err(err));
        }
    }
}
fn baseline_checks(records: &Records, paths: &[String], findings: &mut Findings) {
    for d in &records.active {
        if !baselines::DOCUMENT_TYPES.contains(&d.kind.as_str())
            || d.metadata["doc_status"] != "approved"
        {
            continue;
        }
        findings.check(
            "BASELINE_INVALID",
            &d.path,
            (|| -> Result<()> {
                let baseline = d.metadata["baseline_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .context("Approved document needs baseline_id")?;
                let (manifest, _) = baselines::approval(records, baseline)?;
                let entry = &manifest["documents"][d.id.as_deref().unwrap()];
                ensure!(
                    !entry.is_null()
                        && entry["version"] == d.metadata["version"]
                        && entry["content_sha256"] == records::content_hash(&d.metadata, &d.body)?,
                    "Current text differs from its approved version; create a new draft/version"
                );
                Ok(())
            })(),
        );
    }
    for path in paths
        .iter()
        .filter(|p| p.starts_with("00_Governance/Baselines/"))
    {
        let parts: Vec<_> = path.split('/').collect();
        if parts.len() == 4 && parts[3] == "manifest.json" {
            findings.check(
                "BASELINE_INTEGRITY",
                path,
                baselines::load(&records.workspace, parts[2]),
            );
        } else if let Err(error) = records.workspace.path(path) {
            findings.error("BASELINE_INTEGRITY", path, error.to_string());
        }
    }
}
pub fn inspect(workspace: &Workspace) -> Result<Vec<Finding>> {
    Ok(inspect_inventory(workspace)?.0)
}

pub(crate) fn inspect_inventory(
    workspace: &Workspace,
) -> Result<(Vec<Finding>, Records, crate::freshness::Inventory)> {
    let mut findings = Findings::default();
    let language = findings.check(
        "LANGUAGE_SETTINGS",
        "00_Governance/Settings.md",
        governance::settings(workspace, None),
    );
    if language.is_some()
        && let Err(error) = Catalog::load(workspace)
    {
        findings.warn(
            "LANGUAGE_CATALOG",
            "00_Governance/Settings.md",
            format!("{error:#}"),
        );
    }
    let paths = profile::inventory(workspace)?;
    let records = scan(workspace, &paths, &mut findings);
    for d in &records.active {
        if d.kind == "repository"
            || (d.metadata["repo_path"].is_string()
                && d.id.as_deref().is_some_and(|id| id.starts_with("REPO-")))
        {
            findings.check("REPOSITORY_IDENTITY", &d.path, records::repository_key(d));
        }
        check_links(&records, d, &mut findings);
    }
    let contexts = glossaries(&records);
    let recorded = crate::runtime::Session::recorded_holds(&records);
    let focused = language
        .as_ref()
        .is_some_and(|settings| settings["clarification_mode"] == "delivery-focused");
    let language = language
        .as_ref()
        .and_then(|m| m["document_language"].as_str());
    for d in &records.active {
        for rel in traceability::relations(&d.kind, traceability::View::InspectionAndEditPaths) {
            for raw in d.metadata[rel.field()]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|s| s.contains("#^"))
            {
                if traceability::retired::prior(&records, d, rel, raw).is_some()
                    && (!raw.starts_with("[[") || traceability::reference(&records, raw).is_ok())
                {
                    findings.warn(
                        "SOURCE_BLOCK_STALE",
                        &d.path,
                        format!("Recheck retired block {raw}"),
                    );
                }
            }
        }
        if d.kind == "release"
            && d.metadata["workflow_status"] == "ready"
            && d.metadata["workflow_schema"] == crate::delivery::PROFILE
            && let Err(err) = crate::delivery::applicability(&records, d)
        {
            findings.warn("DELIVERY_REVIEW_REQUIRED", &d.path, format!("{err:#}"));
        }
        inspect_record(
            &records,
            ProofUse::Recorded,
            DraftPolicy {
                recorded_holds: recorded.get(&d.path),
                delivery_focused: focused,
                allow_partial: true,
            },
            d,
            language,
            &contexts,
            &mut findings,
        );
    }
    let inventory = crate::freshness::Inventory::scan(&records);
    for issue in inventory.issues.values().flatten() {
        findings.warn(issue.code(), &issue.downstream, issue.message());
    }
    let profile = profile::inspect_paths(workspace, &paths)?;
    for message in profile.errors {
        findings.error("OKF_PROFILE", "90_Agent/OKF-Profile.md", message);
    }
    for message in profile.warnings {
        findings.warn("OKF_GUIDANCE", "90_Agent/OKF-Profile.md", message);
    }
    baseline_checks(&records, &paths, &mut findings);
    Ok((findings.0, records, inventory))
}
/// Reuse PBI completion checks for delivery gates without recursively checking releases.
pub(crate) fn completed_item(records: &Records, item: &Document, usage: ProofUse) -> Result<()> {
    ensure!(
        item.kind == "pbi" && item.metadata["delivery_status"] == "done",
        "Expected a completed PBI"
    );
    let mut findings = Findings::default();
    check_links(records, item, &mut findings);
    inspect_record(
        records,
        usage,
        DraftPolicy::STRICT,
        item,
        None,
        &glossaries(records),
        &mut findings,
    );
    for f in findings.0 {
        ensure!(
            f.level != "ERROR",
            "{}: {}: {}",
            item.path,
            f.code,
            f.message
        );
    }
    Ok(())
}
/// Apply the same record/readiness checks to an unsaved editor candidate.
pub(crate) fn inspect_candidate(
    mut records: Records,
    candidate: &Document,
) -> Result<Vec<Finding>> {
    inspect_change(&mut records, candidate, ChangeIntent::FormalEdit)
}

pub(crate) fn inspect_draft_links(
    records: &mut Records,
    candidate: &Document,
    output: &str,
    citations: &[Value],
) -> Result<()> {
    for finding in inspect_change(records, candidate, ChangeIntent::Draft)? {
        ensure!(
            finding.level != "ERROR",
            "{}: {}: {}",
            finding.file,
            finding.code,
            finding.message
        );
    }
    traceability::check_draft(records, candidate, output, citations)
}

fn change_references(
    records: &Records,
    document: &Document,
    checks: &mut Findings,
) -> BTreeSet<String> {
    let mut paths = linked_paths(records, document, checks, false);
    paths.extend(semantic_paths(records, document, checks));
    paths
}
fn semantic_paths(
    records: &Records,
    document: &Document,
    checks: &mut Findings,
) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    let meta = &document.metadata;
    if traceability::supports_case_mapping(document)
        && let Some(pairs) = checks.check(
            "AC_COVERAGE",
            &document.path,
            traceability::case_criteria(records, document),
        )
    {
        paths.extend(
            pairs
                .into_iter()
                .filter_map(|(id, _)| records.by_id(&id).ok().map(|p| p.path.clone())),
        );
    }
    paths.extend(traceability::recorded_paths(meta).map(str::to_owned));
    for relation in
        traceability::relations(&document.kind, traceability::View::InspectionAndEditPaths)
    {
        let field = relation.field();
        if let Some(targets) = checks.check(
            "DEPENDENCY",
            &document.path,
            if relation == traceability::Relation::Cases && meta.get("execution_scope").is_some() {
                relation.targets(records, document)
            } else {
                records.targets(meta.get(field).filter(|v| !v.is_null()), &[])
            },
        ) {
            paths.extend(targets.into_iter().map(|d| d.path));
        } else {
            // An unusable record still owns its path. Retain identifiable edges
            // even when one member makes the typed dependency list fail.
            paths.extend(
                meta[field]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter_map(|reference| relation.path(records, document, reference).ok()),
            );
        }
    }
    for name in context_names(meta) {
        paths.extend(
            records
                .active
                .iter()
                .chain(records.invalid.iter().map(|(d, _)| d))
                .filter(|d| d.kind == "glossary" && d.metadata["context"] == name)
                .map(|d| d.path.clone()),
        );
    }
    paths
}

/// Invalid records must not disappear from the reverse edges of a blocked scope.
pub(crate) fn check_invalid_dependents(records: &Records, scope: &BTreeSet<String>) -> Result<()> {
    for (d, error) in &records.invalid {
        let refs = change_references(records, d, &mut Findings::default());
        for path in refs {
            ensure!(!scope.contains(&records.scope_path(&path)?), "{error}");
        }
    }
    Ok(())
}

/// Resolve outgoing edges for an independence proof, including evidence's ID-based links.
pub(crate) fn scope_dependencies(records: &Records, d: &Document) -> Result<BTreeSet<String>> {
    let mut checks = Findings::default();
    let mut paths = if crate::traceability::declares_scope(d) {
        // Still inspect every destination. Typed consumers declare their actual scope.
        check_links(records, d, &mut checks);
        semantic_paths(records, d, &mut checks)
    } else {
        change_references(records, d, &mut checks)
    };
    property_types(d, &mut checks);
    if let Some(f) = checks.0.first() {
        anyhow::bail!("{}: {}: {}", d.path, f.code, f.message);
    }
    for name in context_names(&d.metadata) {
        ensure!(
            records
                .active
                .iter()
                .chain(records.invalid.iter().map(|(d, _)| d))
                .filter(|doc| doc.kind == "glossary" && doc.metadata["context"] == name)
                .count()
                == 1,
            "{}: ambiguous or missing glossary context {name}",
            d.path
        );
    }
    for relation in traceability::relations(&d.kind, traceability::View::Provenance) {
        if d.metadata.get(relation.field()).is_some() {
            let doc = traceability::provenance(records, d, relation)?;
            paths.insert(doc.path.clone());
        }
    }
    Ok(paths)
}

#[derive(Clone, Copy, PartialEq)]
enum ChangeIntent {
    FormalEdit,
    Draft,
}
fn inspect_change(
    records: &mut Records,
    candidate: &Document,
    intent: ChangeIntent,
) -> Result<Vec<Finding>> {
    let readiness = intent == ChangeIntent::FormalEdit;
    // A formal edit must also retain ownership checks on the records it depends on.
    let focused =
        records.workspace.delivery_focused()? && (!readiness || provisional_draft(candidate));
    let policy = DraftPolicy {
        recorded_holds: None,
        delivery_focused: focused,
        allow_partial: !readiness || provisional_draft(candidate),
    };
    records.require_usable(&candidate.path)?;
    let language = crate::locale::language_tag(&records.workspace.language()?)?;
    if let Some(id) = &candidate.id {
        ensure!(
            !records
                .active
                .iter()
                .chain(records.invalid.iter().map(|(d, _)| d))
                .any(|d| d.path != candidate.path && d.id.as_ref() == Some(id)),
            "Duplicate document ID: {id}"
        );
    }
    // Compare each diagnostic with its own prior occurrences. A fixed error in
    // one record must never cancel a newly introduced error elsewhere.
    let mut prior = BTreeMap::new();
    let old = records.active.iter().find(|d| d.path == candidate.path);
    let entering_done = readiness
        && candidate.kind == "pbi"
        && candidate.metadata["delivery_status"] == "done"
        && old.is_none_or(|prior| prior.metadata["delivery_status"] != "done");
    // Publishing a new upstream version invalidates a previously sound
    // inheritance chain. Preserve the consumer and report its old pin on
    // inspection. Invalid pre-existing proof never receives this exception.
    let mut inherited = BTreeSet::new();
    let mut held_consumers = BTreeSet::new();
    if let Some(previous) = old
        && previous.kind == candidate.kind
        && previous.id == candidate.id
        && previous.hash != candidate.hash
    {
        for d in &records.active {
            let inherited_basis = matches!(candidate.kind.as_str(), "prd" | "brd" | "evidence")
                && matches!(d.kind.as_str(), "prd" | "requirement")
                && traceability::evidence_links(records, d).is_ok_and(|links| links.is_empty());
            let held = !entering_done
                && d.metadata.get("pending_decisions").is_some()
                && crate::grounding::design_parent(&d.kind).is_some();
            if (inherited_basis || held)
                && traceability::lineage_from(records, d)
                    .is_ok_and(|edges| edges.iter().any(|edge| edge.target.path == previous.path))
            {
                if inherited_basis {
                    inherited.insert(d.path.clone());
                }
                if held && matches!(pending_inventory(records, d, None), Ok(true)) {
                    held_consumers.insert(d.path.clone());
                }
            }
        }
    }
    let mut dependencies = old
        .map(|d| change_references(records, d, &mut Findings::default()))
        .unwrap_or_default();
    // Keep dependencies from both versions: removing a link cannot erase evidence of impact.
    dependencies.extend(change_references(
        records,
        candidate,
        &mut Findings::default(),
    ));
    let mut impacted = dependencies.clone();
    let mut invalid_before = Vec::new();
    for (d, error) in &records.invalid {
        let mut checks = Findings::default();
        let refs = change_references(records, d, &mut checks);
        ensure!(
            !impacted.contains(&d.path) && !refs.contains(&candidate.path),
            "{error}"
        );
        invalid_before.push((refs, checks.0));
    }
    let before_contexts = glossaries(records);
    for d in &records.active {
        let mut checks = Findings::default();
        let references = change_references(records, d, &mut checks);
        if references.contains(&candidate.path) {
            impacted.insert(d.path.clone());
        }
        property_types(d, &mut checks);
        if readiness || impacted.contains(&d.path) {
            inspect_record(
                records,
                ProofUse::Recorded,
                policy,
                d,
                Some(&language),
                &before_contexts,
                &mut checks,
            );
        }
        for f in checks.0.into_iter().filter(|f| f.level == "ERROR") {
            *prior.entry((f.file, f.code, f.message)).or_insert(0usize) += 1;
        }
    }
    records.overlay(candidate);
    let mut checks = Findings::default();
    if entering_done {
        checks.check(
            "DONE_SOURCE_REVIEW",
            &candidate.path,
            crate::freshness::check_transition(records, candidate),
        );
    }
    impacted.extend(change_references(records, candidate, &mut checks));
    for ((d, error), (previous, previous_findings)) in records.invalid.iter().zip(invalid_before) {
        let mut checks = Findings::default();
        let refs = change_references(records, d, &mut checks);
        ensure!(
            !impacted.contains(&d.path)
                && !refs.contains(&candidate.path)
                && refs == previous
                && checks.0 == previous_findings,
            "{error}"
        );
    }
    property_types(candidate, &mut checks);
    let contexts = glossaries(records);
    if readiness {
        inspect_record(
            records,
            ProofUse::Current,
            policy,
            candidate,
            Some(&language),
            &contexts,
            &mut checks,
        );
    }
    let mut findings = checks.0;
    for d in records.active.iter().filter(|d| d.path != candidate.path) {
        let mut checks = Findings::default();
        let inbound = change_references(records, d, &mut checks).contains(&candidate.path);
        property_types(d, &mut checks);
        let related = inbound || impacted.contains(&d.path);
        let structural = checks.0.len();
        if readiness || related {
            inspect_record(
                records,
                ProofUse::Recorded,
                policy,
                d,
                Some(&language),
                &contexts,
                &mut checks,
            );
        }
        if related && let Some(id) = &d.id {
            records.by_id(id)?;
        }
        for (index, f) in checks
            .0
            .into_iter()
            .enumerate()
            .filter(|(_, f)| f.level == "ERROR")
        {
            let remaining = prior.get_mut(&(f.file.clone(), f.code, f.message.clone()));
            let previously_present = remaining.is_some_and(|n| {
                let present = *n > 0;
                *n = n.saturating_sub(1);
                present
            });
            // Only a previously verified downstream ledger may become
            // stale here. Its own audit and next save still check live pins.
            if f.code == "EVIDENCE_REQUIRED" && inherited.contains(&d.path)
                || f.code == "PENDING_DECISIONS" && held_consumers.contains(&d.path)
            {
                continue;
            }
            // An upstream AC edit publishes first. Keep the consumer's old
            // links and pins visible for re-evaluation, even on a remap.
            if !entering_done
                && candidate.kind == "pbi"
                && d.kind == "testcase"
                && matches!(f.code, "AC_COVERAGE" | "TEST_TRACE")
                && d.metadata["covers_ac"].as_array().is_some_and(|links| {
                    links.iter().any(|v| {
                        v.as_str()
                            .and_then(|s| s.split_once('#'))
                            .is_some_and(|(id, _)| Some(id) == candidate.id.as_deref())
                    })
                })
            {
                continue;
            }
            // Chat may cite a work-in-progress record with outstanding readiness inputs.
            // Existing structural and provenance failures still block a dependent write.
            let required = readiness
                || index < structural
                || d.metadata["doc_status"] == "approved"
                || matches!(
                    f.code,
                    "SOURCE_MISSING"
                        | "SOURCE_CHANGED"
                        | "STALE_EVIDENCE"
                        | "SNAPSHOT_MISMATCH"
                        | "EVIDENCE_SOURCE"
                        | "PARENT_TYPE"
                );
            if !previously_present || related && required {
                findings.push(f);
            }
        }
    }
    Ok(findings)
}

pub(crate) fn candidate_findings(
    records: &Records,
    candidate: &Document,
    language: &str,
) -> Vec<Finding> {
    let mut findings = Findings::default();
    check_links(records, candidate, &mut findings);
    let contexts = glossaries(records);
    inspect_record(
        records,
        ProofUse::Current,
        DraftPolicy::STRICT,
        candidate,
        Some(language),
        &contexts,
        &mut findings,
    );
    findings.0
}
fn human_findings(findings: &[Finding]) -> String {
    let drafts: BTreeSet<_> = findings
        .iter()
        .filter(|f| f.code == "DRAFT")
        .map(|f| &f.file)
        .collect();
    let unknown: BTreeSet<_> = findings
        .iter()
        .filter(|f| f.code == "DRAFT_OWNER_UNKNOWN")
        .map(|f| &f.file)
        .collect();
    let followups = findings
        .iter()
        .filter(|f| matches!(f.code, "EVIDENCE_REVIEW" | "FOLLOWUP_OWNER"))
        .count();
    let mut body = format!(
        "Provisional documents: {}. Evidence or ownership follow-ups: {followups}.\n\n",
        drafts.len()
    );
    for f in findings {
        if f.code == "DRAFT_OWNER_UNKNOWN" && drafts.contains(&f.file) {
            continue;
        }
        let message = match f.code {
            "DRAFT" if unknown.contains(&f.file) => {
                "Draft/proposed; owner unspecified. Assign an actual owner before review, sprint assignment or readiness."
            }
            "EVIDENCE_REVIEW" => {
                "Review this evidence before approval. Draft design may continue; evidence review alone does not approve business decisions."
            }
            _ => &f.message,
        };
        body.push_str(&format!(
            "- **{} {}** [[{}]]：{}\n",
            f.level,
            f.code,
            f.file.strip_suffix(".md").unwrap_or(&f.file),
            message
        ));
    }
    body
}

/// Display projection only. The saved report and the tool response retain all diagnostics.
pub fn human_report(result: &Value, workspace: Option<&Workspace>) -> Option<String> {
    let rows = result["findings"].as_array()?;
    let drafts: BTreeSet<_> = rows
        .iter()
        .filter(|r| r["level"] == "WARN" && r["code"] == "DRAFT")
        .filter_map(|r| r["file"].as_str())
        .collect();
    let followups = rows
        .iter()
        .filter(|r| {
            r["level"] == "WARN"
                && matches!(
                    r["code"].as_str(),
                    Some("EVIDENCE_REVIEW" | "FOLLOWUP_OWNER")
                )
        })
        .count();
    let mut text = format!(
        "{} errors · {} provisional documents · {} follow-ups\n",
        result["errors"].as_u64()?,
        drafts.len(),
        followups
    );
    if let Some(steps) = result["source_review"]["steps"].as_array() {
        for step in steps {
            text.push_str(&format!(
                "{} {}\n",
                step["state"].as_str()?,
                step["path"].as_str()?
            ));
        }
    }
    for row in rows {
        let path = row["file"].as_str()?;
        let code = row["code"].as_str()?;
        let level = row["level"].as_str()?;
        if level == "WARN"
            && matches!(code, "DRAFT" | "DRAFT_OWNER_UNKNOWN")
            && drafts.contains(path)
        {
            continue;
        }
        let message = if code == "EVIDENCE_REVIEW" {
            "Review this evidence before approval. Evidence review alone does not establish business approval.".to_owned()
        } else {
            row["message"].as_str()?.to_owned()
        };
        text.push_str(&format!("\n{level} {code} · {path}: {message}"));
        if code == "FOLLOWUP_OWNER"
            && let Some(w) = workspace
            && let Ok(question) = records::read(w, path)
            && let Some(session) = question.metadata["session_id"].as_str()
            && let Ok(scopes) = crate::clarification::execution::current_targets(
                w,
                session,
                &BTreeSet::from([path]),
            )
        {
            let targets: BTreeSet<_> = scopes.iter().filter_map(|s| s["target"].as_str()).collect();
            if !targets.is_empty() {
                text.push_str(&format!(" Execution remains pending. For this question only, design may continue for these confirmed targets: {}. Other checks still apply.",targets.into_iter().collect::<Vec<_>>().join(", ")));
            }
        }
    }
    if let Some(next) = result["source_reviews"]["next_step"].as_str() {
        text.push_str(&format!("\n{next}"));
    }
    if !drafts.is_empty() {
        text.push_str(
            "\nProvisional documents still require review and ownership before readiness.",
        );
    }
    text.push_str("\nUse pm validate --json for all diagnostic rows.");
    Some(text)
}

pub fn run(workspace: &Workspace, strict: bool) -> Result<Value> {
    let (findings, records, inventory) = inspect_inventory(workspace)?;
    let review = inventory.review(&records, None);
    let errors = findings.iter().filter(|f| f.level == "ERROR").count();
    let warnings = findings.iter().filter(|f| f.level == "WARN").count();
    let mut body = format!(
        "# Document quality report\n\nErrors: {errors}; warnings: {warnings} .\n\nChecks cover structure, traceability, source hashes and terminology hints. Semantics, completeness, estimates and business decisions still need review.\n\n"
    );
    let pending = findings
        .iter()
        .filter(|f| f.code == "SOURCE_REVIEW")
        .count();
    let review_summary = format!("{pending} source(s) pending review.");
    let next_step = "In Browse, press F10 for Materials, select a source, inspect the original, then press V in Overview/Text to start its review.";
    body.push_str(&format!("{review_summary}\n\n"));
    if pending > 0 {
        body.push_str(&format!("{next_step}\n\n"));
    }
    body.push_str(&review.summary());
    body.push_str(&human_findings(&findings));
    if findings.is_empty() {
        body.push_str("No detectable issues.\n");
    }
    let report = records::write_report(
        workspace,
        "90_Agent/Reports/Quality-Report.md",
        "REPORT-QUALITY",
        &body,
    )?;
    Ok(
        json!({"report":report,"findings":findings,"source_review":review,"source_reviews":{"pending":pending,"next_step":(pending > 0).then_some(next_step)},"errors":errors,"warnings":warnings,"strict":strict,"exit_code":if errors > 0 || strict && warnings > 0 {1} else {0}}),
    )
}

#[cfg(test)]
mod human_tests {
    use super::*;
    #[test]
    fn groups_only_matching_provisional_rows_and_retains_actionable_followups() {
        let mut findings = Findings::default();
        for i in 0..9 {
            let path = format!("Draft-{i}.md");
            for code in ["DRAFT", "DRAFT_OWNER_UNKNOWN"] {
                findings.warn(code, &path, "Draft");
            }
        }
        findings.warn("EVIDENCE_REVIEW", "Evidence.md", "Evidence needs review");
        findings.warn(
            "FOLLOWUP_OWNER",
            "Question.md",
            "Open follow-up needs an owner and due date",
        );
        let report = human_findings(&findings.0);
        assert!(report.contains("Provisional documents: 9. Evidence or ownership follow-ups: 2."));
        assert_eq!(report.matches("Draft-").count(), 9);
        assert!(report.contains("Review this evidence before approval"));
        assert!(report.contains("owner and due date"));
        assert_eq!(
            serde_json::to_value(&findings.0)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            20
        );
        findings.error("OWNERSHIP", "Ready.md", "Required owner missing");
        findings.warn("DRAFT_OWNER_UNKNOWN", "Other.md", "Unknown owner");
        let report = human_findings(&findings.0);
        assert!(report.contains("ERROR OWNERSHIP") && report.contains("Other"));
    }
}
