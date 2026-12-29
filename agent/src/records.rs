//! Active project records and the legacy semantic-hash contract.
use crate::workspace::{
    Document, SETTINGS, Workspace, atomic_write, hash, note, parse_note, parse_settings,
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{SecondsFormat, Utc};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

pub(crate) const BRD_TARGET: &str = "Expected an exact managed BRD path. Retry with the existing unique BRD path and ID or create 04_Requirements/BRD-<key>.md with the unused filename stem as ID (ASCII letters, digits, _ or -, 80 bytes total). Use the same path for affected_paths.";
pub const MANAGED: &[&str] = &[
    "00_Governance",
    "01_Sources/Notes",
    "01_Sources/Evidence",
    "01_Sources/Reviews",
    "02_Domain",
    "03_Systems/Repositories",
    "03_Systems/Analysis",
    "04_Requirements",
    "05_Backlog",
    "06_Delivery",
    "07_Decisions",
    "08_Verification",
    "09_Operations",
];
/// Draft PBIs can trace to requirements or origins without their own EVD list.
pub(crate) fn evidence_links<'a>(kind: &str, meta: &'a Value) -> Result<&'a [Value]> {
    let links = meta["evidence"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    ensure!(
        !matches!(kind, "brd" | "prd" | "requirement") || !links.is_empty(),
        "Missing evidence links"
    );
    Ok(links)
}

pub fn truth(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
        Value::Number(v) => v.as_f64() != Some(0.),
    }
}
pub fn identifier(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 80
            && id.as_bytes()[0].is_ascii_alphanumeric()
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'),
        "IDs must contain only letters, numbers, underscores and hyphens"
    );
    Ok(())
}
pub fn link(d: &Document) -> String {
    format!("[[{}]]", d.path.strip_suffix(".md").unwrap_or(&d.path))
}
pub fn read(workspace: &Workspace, path: &str) -> Result<Document> {
    parse_document(path, &workspace.read(path)?)
}
pub(crate) fn parse_document(path: &str, text: &str) -> Result<Document> {
    let (metadata, body) = if path == SETTINGS {
        parse_settings(text)
    } else {
        parse_project_note(text)
    }
    .with_context(|| path.to_owned())?;
    Ok(document(path, text, metadata, body))
}

pub(crate) fn document(path: &str, text: &str, metadata: Value, body: String) -> Document {
    Document {
        path: path.into(),
        title: metadata["title"].as_str().unwrap_or(path).into(),
        kind: metadata["type"].as_str().unwrap_or("").into(),
        id: metadata["id"].as_str().map(String::from),
        hash: hash(text.as_bytes()),
        metadata,
        body,
    }
}

// Flat Properties are a persisted contract of the existing working Vault, separate
// from the general OKF YAML reader. For example, an unquoted exponent was a string
// in the original reader; silently retyping it would invalidate existing baselines.
pub fn parse_project_note(text: &str) -> Result<(Value, String)> {
    let (_, body) = parse_note(text)?; // Reject duplicate keys and invalid YAML first.
    let normalized = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let head = normalized
        .strip_prefix("---\n")
        .unwrap()
        .split_once("\n---")
        .unwrap()
        .0;
    if head.trim_start().starts_with('{') {
        return Ok((json_property(head)?, body));
    }
    let mut metadata = serde_json::Map::new();
    let mut last: Option<String> = None;
    for line in head.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(value) = trimmed
            .strip_prefix('-')
            .filter(|s| s.starts_with(char::is_whitespace))
        {
            let key = last.as_ref().context("Invalid property list")?;
            let entry = metadata.get_mut(key).unwrap();
            if entry.is_null() {
                *entry = json!([]);
            }
            entry
                .as_array_mut()
                .context("Invalid property list")?
                .push(scalar(value)?);
            continue;
        }
        let (key, value) = line
            .split_once(':')
            .context("Use flat Properties or JSON-style nested values")?;
        ensure!(
            !key.is_empty()
                && (key.as_bytes()[0].is_ascii_alphabetic() || key.starts_with('_'))
                && key
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
                && (value.is_empty() || value.starts_with(char::is_whitespace)),
            "Use flat Properties or JSON-style nested values"
        );
        ensure!(!metadata.contains_key(key), "Duplicate property: {key}");
        metadata.insert(key.into(), scalar(value)?);
        last = Some(key.into());
    }
    Ok((Value::Object(metadata), body))
}
fn scalar(text: &str) -> Result<Value> {
    let text = text.trim();
    if text.starts_with(['"', '[', '{']) {
        return json_property(text);
    }
    if text.starts_with('\'') {
        return Ok(Value::String(serde_yaml::from_str(text)?));
    }
    let end = text.char_indices().find_map(|(i, c)| {
        (c == '#' && i > 0 && text[..i].ends_with(char::is_whitespace)).then_some(i)
    });
    let text = text[..end.unwrap_or(text.len())].trim_end();
    match text {
        "" | "null" | "~" => return Ok(Value::Null),
        "true" => return Ok(json!(true)),
        "false" => return Ok(json!(false)),
        "|" | ">" => bail!("Use flat Properties or JSON-style nested values"),
        _ => {}
    }
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let parts: Vec<_> = unsigned.split('.').collect();
    if parts.len() <= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
    {
        if parts.len() == 2 {
            let value: f64 = text.parse()?;
            ensure!(value.is_finite(), "Property number must be finite");
            return Ok(json!(value));
        }
        if let Ok(value) = text.parse::<i64>() {
            return Ok(json!(value));
        }
        return Ok(json!(
            text.parse::<u64>()
                .context("Property integer exceeds supported exact range")?
        ));
    }
    Ok(json!(text))
}

fn json_property(text: &str) -> Result<Value> {
    let mut values = serde_json::Deserializer::from_str(text).into_iter();
    let value = values
        .next()
        .context("Missing inline property value")?
        .context("Use JSON-style inline values")?;
    let trailing = &text[values.byte_offset()..];
    ensure!(
        trailing.is_empty()
            || (trailing.starts_with(char::is_whitespace)
                && trailing.lines().all(|line| {
                    let line = line.trim_start();
                    line.is_empty() || line.starts_with('#')
                })),
        "Unexpected content after inline property value"
    );
    Ok(value)
}

pub(crate) fn record_shape(d: &Document) -> Result<()> {
    if d.kind == crate::reviews::KIND || d.metadata["workflow_schema"] == crate::reviews::PROFILE {
        ensure!(
            d.kind == crate::reviews::KIND && d.id.as_deref().is_some_and(|id| !id.is_empty()),
            "Material reviews require type=material_review and a nonempty ID: {}",
            d.path
        );
    }
    if d.metadata.get("clarification_schema").is_some() {
        ensure!(
            d.kind == "question" && d.id.as_deref().is_some_and(|id| !id.is_empty()),
            "Scoped clarification requires type=question and a nonempty ID: {}",
            d.path
        );
    }
    ensure!(
        !truth(&d.metadata["id"]) || d.id.is_some(),
        "Document id must be a string: {}",
        d.path
    );
    Ok(())
}

/// Inventory asks whether the note could describe an execution. It never
/// establishes validity. All three signals are independent of the run ID.
pub(crate) fn execution_claim(m: &Value) -> bool {
    m["type"] == "test_run" || frozen_claim(&m["execution_scope"]) || legacy_claim(m)
}

fn frozen_claim(scope: &Value) -> bool {
    let Some(fields) = scope.as_object() else {
        return false;
    };
    // The envelope identifies the claim even if a case entry is broken.
    // A surviving case snapshot also works without any envelope headers.
    // Any three envelope fields survive the loss of one independent
    // field. A lone cases list or a build/schema pair is insufficient.
    if ["schema", "build", "evidence", "cases"]
        .iter()
        .filter(|key| fields.contains_key(**key))
        .count()
        >= 3
    {
        return true;
    }
    scope["cases"].as_object().is_some_and(|cases| {
        cases.values().any(|case| {
            (case.get("version").is_some() || case.get("sha256").is_some())
                && (case.get("criteria").is_some() || case.get("requirements").is_some())
        })
    })
}

fn legacy_claim(m: &Value) -> bool {
    // Scope plus independent execution markers. A UAT case list or a
    // result on an unrelated document is insufficient on its own.
    let scope = ["cases", "requirement_versions"]
        .iter()
        .filter(|key| m.get(**key).is_some())
        .count();
    let markers = ["executed_at", "executed_by", "result"]
        .iter()
        .filter(|key| m.get(**key).is_some())
        .count();
    scope > 0 && scope + markers >= 3
}

pub struct Records {
    pub workspace: Workspace,
    pub active: Vec<Document>,
    all: Vec<String>,
    candidate_path: Option<String>,
    pub(crate) invalid: Vec<(Document, String)>,
}
impl Records {
    pub fn load(workspace: &Workspace) -> Result<Self> {
        Self::load_index(workspace, true)
    }

    /// Keep every active record for candidate validation. The write scope checks
    /// ID collisions explicitly, and by_id still rejects ambiguous lookups.
    pub(crate) fn for_edit(workspace: &Workspace) -> Result<Self> {
        Self::load_index(workspace, false)
    }

    fn load_index(workspace: &Workspace, unique_ids: bool) -> Result<Self> {
        let mut all = Vec::new();
        let mut managed = vec![Vec::new(); MANAGED.len()];
        workspace.visit_documents(MANAGED, |path, _| {
            if let Some(group) = MANAGED
                .iter()
                .position(|root| std::path::Path::new(&path).starts_with(root))
            {
                managed[group].push(path.clone());
            } else {
                // Unmanaged authored documents still have to pass their ordinary parser.
                workspace.load_document(path.clone())?;
            }
            all.push(path);
            Ok(())
        })?;
        all.sort_unstable();
        let mut active = Vec::new();
        let mut invalid = Vec::new();
        for mut paths in managed {
            paths.sort_unstable();
            for path in paths {
                let text = workspace.read(&path)?;
                let parsed = parse_document(&path, &text).and_then(|d| {
                    record_shape(&d)?;
                    Ok(d)
                });
                let d = match parsed {
                    Ok(d) => d,
                    Err(error) => {
                        let yaml = parse_note(&text);
                        if (unique_ids && !yaml.as_ref().is_ok_and(|(m, _)| execution_claim(m)))
                            || path == SETTINGS
                            || path == "00_Governance/Project.md"
                        {
                            return Err(error);
                        }
                        // General YAML can identify a note even when its flat Properties are invalid.
                        // Keep its identity and edges for scope checks, never as a usable record.
                        let (meta, body) = yaml.with_context(|| {
                            format!("Cannot establish record scope for {path}: {error:#}")
                        })?;
                        ensure!(
                            (meta["type"].is_string() || execution_claim(&meta))
                                && meta["type"] != "question"
                                && meta.get("clarification_schema").is_none()
                                && meta["type"] != crate::reviews::KIND
                                && meta["workflow_schema"] != crate::reviews::PROFILE
                                && meta["decision_type"] != "baseline_approval",
                            "Cannot establish governed record scope for {path}: {error:#}"
                        );
                        invalid.push((
                            document(&path, &text, meta, body),
                            format!("{path}: {error:#}"),
                        ));
                        continue;
                    }
                };
                if !execution_claim(&d.metadata) && !truth(&d.metadata["id"]) {
                    continue;
                }
                active.push(d);
            }
        }
        let mut records = Self {
            workspace: workspace.clone(),
            active,
            all,
            invalid,
            candidate_path: None,
        };
        records.index_executions();
        if unique_ids {
            records.ensure_unique_ids()?;
        }
        Ok(records)
    }
    // An execution can be evidence against a pass even when it cannot
    // be addressed by ID. Preserve its document and error for selection,
    // without exposing it as an active record or a usable link target.
    pub(crate) fn index_executions(&mut self) {
        let mut ids = BTreeSet::new();
        let mut duplicates = BTreeSet::new();
        for id in self
            .active
            .iter()
            .chain(self.invalid.iter().map(|(d, _)| d))
            .filter_map(|d| d.id.as_ref())
        {
            if !ids.insert(id.clone()) {
                duplicates.insert(id.clone());
            }
        }
        for d in std::mem::take(&mut self.active) {
            if execution_claim(&d.metadata) {
                let error = match d.id.as_deref() {
                    _ if d.kind != "test_run" => Some("Invalid execution record type".to_owned()),
                    Some(id) if identifier(id).is_ok() => duplicates
                        .contains(id)
                        .then(|| format!("Duplicate document ID: {id}")),
                    _ => Some("Test run requires a valid ID".to_string()),
                };
                if let Some(reason) = error {
                    let error = format!("{}: {reason}", d.path);
                    self.invalid.push((d, error));
                    continue;
                }
            }
            self.active.push(d);
        }
    }

    pub(crate) fn execution_inventory(&self) -> impl Iterator<Item = &Document> {
        self.execution_claims_from(&self.active)
    }

    pub(crate) fn execution_claims_from<'a>(
        &'a self,
        selected: &'a [Document],
    ) -> impl Iterator<Item = &'a Document> {
        selected
            .iter()
            .chain(self.invalid.iter().map(|(d, _)| d))
            .filter(|d| execution_claim(&d.metadata))
    }

    pub(crate) fn ensure_unique_ids(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        for id in self.active.iter().filter_map(|d| d.id.as_ref()) {
            ensure!(ids.insert(id), "Duplicate document ID: {id}");
        }
        Ok(())
    }
    pub fn by_id(&self, id: &str) -> Result<&Document> {
        if let Some((_, error)) = self
            .invalid
            .iter()
            .find(|(d, _)| d.id.as_deref() == Some(id))
        {
            bail!("{error}");
        }
        let found: Vec<_> = self
            .active
            .iter()
            .filter(|d| d.id.as_deref() == Some(id))
            .collect();
        ensure!(
            found.len() == 1,
            "Expected exactly one note with ID {id}, got {}",
            found.len()
        );
        Ok(found[0])
    }
    pub(crate) fn for_validation(
        workspace: &Workspace,
        active: Vec<Document>,
        paths: Vec<String>,
    ) -> Self {
        Self {
            workspace: workspace.clone(),
            active,
            all: paths,
            invalid: Vec::new(),
            candidate_path: None,
        }
    }
    pub(crate) fn overlay(&mut self, candidate: &Document) {
        self.active.retain(|d| d.path != candidate.path);
        if !self.all.contains(&candidate.path) {
            self.all.push(candidate.path.clone());
        }
        self.candidate_path = Some(candidate.path.clone());
        if candidate.id.is_some() {
            self.active.push(candidate.clone());
        }
    }

    /// A published decision can retain its old scope when the target is
    /// revised. It no longer authorizes work on a missing block.
    pub(crate) fn retired_block(&self, owner: &Document, path: &str, raw: &str) -> bool {
        if owner.path == path || self.candidate_path.as_deref() == Some(&owner.path) {
            return false;
        }
        let typed = format!("[[{raw}]]");
        let declared = |field: &str| {
            owner.metadata[field]
                .as_array()
                .is_some_and(|v| v.iter().any(|link| link == &typed))
        };
        let historical = owner.kind == "decision"
            && owner.metadata["workflow_status"] == "accepted"
            && declared("affected_records");
        let pinned = crate::traceability::relations(
            &owner.kind,
            crate::traceability::View::InspectionAndEditPaths,
        )
        .any(|rel| declared(rel.field()))
            && self
                .active
                .iter()
                .find(|target| target.path == path)
                .is_some_and(|target| {
                    owner.metadata["sources"].as_array().is_some_and(|pins| {
                        pins.iter().any(|row| {
                            row["resource"] == path
                                && crate::traceability::digest(row)
                                    .is_some_and(|h| h != target.hash)
                        })
                    })
                });
        if self.candidate_path.as_deref() == Some(path) {
            return (historical || pinned)
                && read(&self.workspace, path).is_ok_and(|prior| {
                    crate::traceability::validate_locator(&prior, &typed).is_ok()
                });
        }
        pinned
    }

    pub fn resolve_path(&self, reference: &str) -> Result<String> {
        resolve_file_in(
            &self.workspace,
            reference_target(reference),
            reference,
            self.all.iter().map(String::as_str),
            self.candidate_path.as_deref(),
        )
    }
    pub(crate) fn resolve_body_link(&self, source: &str, reference: &str) -> Result<String> {
        let (target, _) = split_wiki_alias(reference);
        let path = target.split_once('#').map_or(target, |(path, _)| path);
        if path.is_empty() && target.starts_with('#') {
            return Ok(source.into());
        }
        if path.starts_with('/') || path.starts_with("./") || path.starts_with("../") {
            return self.resolve_document_file(source, path);
        }
        self.resolve_path(reference)
    }

    /// Markdown paths are exact and relative to the containing note unless rooted.
    pub(crate) fn resolve_document_file(&self, source: &str, path: &str) -> Result<String> {
        if let Some(rooted) = path.strip_prefix('/') {
            return resolve_file_in(
                &self.workspace,
                rooted,
                path,
                std::iter::empty(),
                self.candidate_path.as_deref(),
            );
        }

        let parent = Path::new(source)
            .parent()
            .context("Link source needs a parent")?;
        let normalized = crate::okf::normalized(&parent.join(path))
            .with_context(|| format!("Invalid relative link: {path}"))?;
        resolve_file_in(
            &self.workspace,
            &normalized.to_string_lossy(),
            path,
            std::iter::empty(),
            self.candidate_path.as_deref(),
        )
    }
    /// Use the same relative spelling as the index after ordinary Vault path checks.
    pub(crate) fn scope_path(&self, path: &str) -> Result<String> {
        let checked = self.workspace.path(path)?;
        Ok(checked
            .strip_prefix(&self.workspace.root)?
            .to_str()
            .context("Non-UTF-8 record path")?
            .to_owned())
    }
    /// Identity only. A valid target conveys no permission to read, edit or approve.
    pub(crate) fn brd_target<'a>(&'a self, path: &'a str) -> Result<&'a str> {
        let (kind, id) = self.draft_target(path).context(BRD_TARGET)?;
        ensure!(kind == "brd", "{BRD_TARGET}");
        Ok(id)
    }

    pub(crate) fn draft_target<'a>(&'a self, path: &'a str) -> Result<(&'a str, &'a str)> {
        use crate::draft_lifecycle::{accepts, planned_kind};
        let message = "Select a unique managed draft in its own section or use an unused BRD-, PRD-, REQ-, PBI-, TC- or PLAN- filename stem";
        ensure!(
            path.ends_with(".md")
                && !path.contains(['\\', '#', '|', '[', ']'])
                && !path.chars().any(char::is_control)
                && self.scope_path(path)? == path
                && !Path::new(path)
                    .iter()
                    .any(|part| crate::vault_paths::excluded_document_component(part)
                        || part.to_string_lossy().starts_with('.')),
            "{message}"
        );
        self.require_usable(path)?;
        if self.workspace.path(path)?.try_exists()? {
            let d = self
                .active
                .iter()
                .find(|d| d.path == path)
                .context(message)?;
            let id = d.id.as_deref().context(message)?;
            ensure!(
                id != "REPORT-PLAN"
                    && accepts(path, &d.kind, Some(&d.metadata))
                    && self.by_id(id)?.path == path,
                "{message}"
            );
            return Ok((&d.kind, id));
        }
        let id = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .context(message)?;
        identifier(id).context(message)?;
        let kind = planned_kind(path).context(message)?;
        ensure!(
            accepts(path, kind, None)
                && !self
                    .active
                    .iter()
                    .chain(self.invalid.iter().map(|(d, _)| d))
                    .any(|d| d.id.as_deref() == Some(id)),
            "{message}"
        );
        Ok((kind, id))
    }

    pub(crate) fn require_usable(&self, path: &str) -> Result<()> {
        if let Some((_, error)) = self.invalid.iter().find(|(d, _)| d.path == path) {
            bail!("{error}");
        }
        Ok(())
    }
    /// Only typed values adopt IDs. Explicit file/wiki links keep path semantics.
    pub(crate) fn dependency_path(&self, reference: &str) -> Result<String> {
        let id = reference_target(reference);
        if !reference.starts_with("[[")
            && !id.contains('/')
            && !id.ends_with(".md")
            && (self
                .active
                .iter()
                .chain(self.invalid.iter().map(|(d, _)| d))
                .any(|d| d.id.as_deref() == Some(id))
                || id.contains('-') && identifier(id).is_ok())
        {
            return Ok(self.by_id(id)?.path.clone());
        }
        self.resolve_path(reference)
    }
    pub fn resolve(&self, reference: &str) -> Result<Document> {
        let path = self.dependency_path(reference)?;
        self.require_usable(&path)?;
        if let Some(document) = self.active.iter().find(|d| d.path == path) {
            return Ok(document.clone());
        }
        // Links may also name notes outside the active record set.
        read(&self.workspace, &path)
    }
    /// Suggest only a unique record of the requested type. A suggestion is
    /// never a successful link resolution.
    pub(crate) fn target_hint(&self, reference: &str, expected: &[&str]) -> Option<&Document> {
        let record = self.by_id(reference).ok()?;
        (expected.is_empty() || expected.contains(&record.kind.as_str())).then_some(record)
    }
    pub fn targets(&self, refs: Option<&Value>, expected: &[&str]) -> Result<Vec<Document>> {
        let Some(refs) = refs else {
            return Ok(vec![]);
        };
        refs.as_array()
            .context("References must be a list")?
            .iter()
            .map(|r| {
                let reference = r.as_str().context("Reference must be a string")?;
                let d = self.resolve(reference).map_err(|error| {
                    if let Some(record) = self.target_hint(reference, expected) {
                        return anyhow::anyhow!(
                            "{error:#}. Use the canonical Vault path {} for record ID {reference}.",
                            record.path
                        );
                    }
                    error
                })?;
                ensure!(
                    d.id.as_ref().is_some_and(|s| !s.is_empty())
                        && (expected.is_empty() || expected.contains(&d.kind.as_str())),
                    "Invalid reference type: {reference}"
                );
                Ok(d)
            })
            .collect()
    }
}

pub(crate) fn resolve_reference_path<'a>(
    workspace: &Workspace,
    reference: &str,
    paths: impl Iterator<Item = &'a str>,
) -> Result<String> {
    resolve_file(workspace, reference_target(reference), reference, paths)
}

fn reference_target(reference: &str) -> &str {
    let path = reference.strip_prefix("[[").unwrap_or(reference);
    let path = path.strip_suffix("]]").unwrap_or(path);
    let (target, _) = split_wiki_alias(path);
    target.split_once('#').map_or(target, |(path, _)| path)
}

pub(crate) fn resolve_file<'a>(
    workspace: &Workspace,
    path: &str,
    reference: &str,
    paths: impl Iterator<Item = &'a str>,
) -> Result<String> {
    resolve_file_in(workspace, path, reference, paths, None)
}

fn resolve_file_in<'a>(
    workspace: &Workspace,
    path: &str,
    reference: &str,
    paths: impl Iterator<Item = &'a str>,
    candidate: Option<&str>,
) -> Result<String> {
    let direct = workspace.path(path)?;
    if direct.is_file() || candidate == Some(path) {
        return Ok(path.into());
    }
    let markdown = format!("{path}.md");
    if !path.ends_with(".md")
        && (workspace.path(&markdown)?.is_file() || candidate == Some(markdown.as_str()))
    {
        return Ok(markdown);
    }
    let mut exact = vec![];
    let mut implicit_extension = vec![];
    for candidate in paths {
        let candidate_path = Path::new(candidate);
        if candidate_path.ends_with(path) {
            exact.push(candidate);
        } else if candidate_path.ends_with(&markdown) {
            implicit_extension.push(candidate);
        }
    }
    let matches = if exact.is_empty() {
        implicit_extension
    } else {
        exact
    };
    ensure!(
        matches.len() == 1,
        "Unresolved or ambiguous link: {reference}"
    );
    ensure!(
        workspace.path(matches[0])?.is_file() || candidate == Some(matches[0]),
        "Link target is not a file: {reference}"
    );
    Ok(matches[0].to_owned())
}

/// Python's original sorted JSON representation is part of persisted baseline identity.
/// Retain spaces, Unicode and float spelling rather than replacing it with compact JSON.
pub fn canonical_json(value: &Value) -> Result<String> {
    match value {
        Value::Array(values) => Ok(format!(
            "[{}]",
            values
                .iter()
                .map(canonical_json)
                .collect::<Result<Vec<_>>>()?
                .join(", ")
        )),
        Value::Object(values) => {
            let mut keys: Vec<_> = values.keys().collect();
            keys.sort();
            Ok(format!(
                "{{{}}}",
                keys.into_iter()
                    .map(|k| Ok(format!(
                        "{}: {}",
                        serde_json::to_string(k)?,
                        canonical_json(&values[k])?
                    )))
                    .collect::<Result<Vec<_>>>()?
                    .join(", ")
            ))
        }
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().context("Invalid number")?;
            ensure!(f.is_finite(), "Semantic hashes require finite numbers");
            let text = format!("{f:?}");
            if let Some((mantissa, exp)) = text.split_once('e') {
                let exp: i32 = exp.parse()?;
                Ok(format!(
                    "{mantissa}e{}{exp:02}",
                    if exp < 0 { "-" } else { "+" },
                    exp = exp.abs()
                ))
            } else {
                Ok(text)
            }
        }
        _ => Ok(serde_json::to_string(value)?),
    }
}
pub fn content_hash(meta: &Value, body: &str) -> Result<String> {
    let mut properties = meta
        .as_object()
        .context("Properties must be an object")?
        .clone();
    for key in [
        "doc_status",
        "baseline_id",
        "reviewed_by",
        "reviewed_at",
        "decision",
    ] {
        properties.remove(key);
    }
    Ok(hash(
        canonical_json(&json!({"properties":properties,"body":body.trim()}))?.as_bytes(),
    ))
}
pub fn fingerprint(d: &Document) -> Result<String> {
    let id = d.id.as_deref().context("Document needs an id")?;
    let version = match &d.metadata["version"] {
        Value::Null => "None".into(),
        Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    Ok(format!(
        "{id}@{version}:{}",
        content_hash(&d.metadata, &d.body)?
    ))
}
pub fn timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}
pub fn write_report(workspace: &Workspace, path: &str, id: &str, body: &str) -> Result<Value> {
    let title = body
        .lines()
        .find_map(|s| s.strip_prefix("# "))
        .context("Report needs a title")?;
    let content = note(
        json!({"id":id,"type":"report","title":title,"language":"en","generated_at":timestamp()}),
        body,
    )?;
    atomic_write(&workspace.path(path)?, content.as_bytes())?;
    Ok(json!({"path":path,"sha256":hash(content.as_bytes()),"content":content}))
}
pub(crate) fn split_wiki_alias(reference: &str) -> (&str, Option<&str>) {
    // Markdown tables escape the alias separator so it stays in the same cell.
    reference
        .split_once('|')
        .map_or((reference, None), |(target, alias)| {
            (target.strip_suffix('\\').unwrap_or(target), Some(alias))
        })
}

pub fn wiki_refs(text: &str) -> Vec<&str> {
    let mut refs = vec![];
    let mut rest = text;
    while let Some((_, tail)) = rest.split_once("[[") {
        let Some((reference, tail)) = tail.split_once("]]") else {
            break;
        };
        if !reference.is_empty() {
            refs.push(reference);
        }
        rest = tail;
    }
    refs
}
pub fn string(value: &Value, key: &str) -> Result<String> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .with_context(|| format!("Missing string: {key}"))
}
pub fn positive_version(meta: &Value) -> Result<i64> {
    let version = meta["version"]
        .as_i64()
        .context("Positive integer document version required")?;
    ensure!(version > 0, "Positive integer document version required");
    Ok(version)
}

#[cfg(test)]
mod execution_inventory_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frozen_claim_survives_every_outer_field_subset() {
        let case = json!({"version":1,"sha256":"1".repeat(64),"criteria":{},"requirements":[format!("REQ-1@1:{}", "2".repeat(64))]});
        let full = json!({"schema":1,"cases":{"TC-1":case},"build":"v1","evidence":{"proof.md":"3".repeat(64)}});
        let fields = [
            "id",
            "cases",
            "executed_by",
            "environment",
            "build",
            "requirement_versions",
            "result",
            "executed_at",
            "evidence",
        ];
        for scope in [
            full,
            json!({"cases":{"TC-1":case}}),
            json!({"schema":1,"build":"v1","cases":{"TC-1":false}}),
            json!({"cases":{"TC-1":false},"build":"v1","evidence":{}}),
        ] {
            for kind in [
                None,
                Some(json!("test_run")),
                Some(json!("testcase")),
                Some(json!("Reference")),
                Some(json!(false)),
                Some(Value::Null),
            ] {
                for mask in 0..(1 << fields.len()) {
                    for malformed in [json!(false), Value::Null, json!({}), json!(" ")] {
                        let mut event = json!({"execution_scope":scope});
                        if let Some(k) = &kind {
                            event["type"] = k.clone();
                        }
                        for (i, key) in fields.iter().enumerate() {
                            if mask & (1 << i) != 0 {
                                event[*key] = malformed.clone();
                            }
                        }
                        assert!(execution_claim(&event), "{event}");
                    }
                }
            }
        }
    }

    #[test]
    fn distinguish_execution_evidence_from_unrelated_properties() {
        for m in [
            json!({"type":"test_run"}),
            json!({"cases":["TC-1"],"requirement_versions":[],"result":"failed"}),
            json!({"type":"Reference","executed_at":"bad","result":"failed","cases":["TC-1"]}),
            json!({"type":"testcase","requirement_versions":[],"result":"failed","executed_by":"QA"}),
        ] {
            assert!(execution_claim(&m), "{m}");
        }
        for m in [
            json!({"type":"testcase","id":"TC-1","requirements":["REQ-1"]}),
            json!({"type":"Reference","execution_scope":{"cases":{"example":"notes"}}}),
            json!({"type":"uat","cases":["TC-1"],"result":"accepted","evidence":[]}),
            json!({"type":"Reference","execution_scope":{"schema":1,"build":"x"},"result":"failed"}),
            json!({"type":"Reference","executed_by":"QA","executed_at":"yesterday","result":"failed"}),
        ] {
            assert!(!execution_claim(&m), "{m}");
        }
    }
}
