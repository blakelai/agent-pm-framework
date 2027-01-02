use crate::vault_paths;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};
use walkdir::WalkDir;

/// A draft may omit the workflow field. Open is a distinct workflow state.
pub(crate) fn draft_workflow(meta: &Value) -> bool {
    meta["workflow_status"].is_null() || meta["workflow_status"] == "draft"
}

pub(crate) const SETTINGS: &str = "00_Governance/Settings.md";
pub const MAX_FILE: u64 = 2 * 1024 * 1024;
pub(crate) const DRAFT_ROOTS: &[&str] = &[
    "02_Domain/",
    "03_Systems/Analysis/",
    "04_Requirements/",
    "05_Backlog/",
    "07_Decisions/",
    "08_Verification/Cases/",
    "09_Operations/",
];
#[derive(Clone, Debug)]
pub struct Workspace {
    pub root: PathBuf,
    pub(crate) catalog: std::sync::Arc<std::sync::Mutex<crate::retrieval::Catalog>>,
}
/// Shared ownership of one process-level writer lock, including background recovery work.
#[derive(Clone)]
pub struct WorkspaceLock {
    root: PathBuf,
    _file: std::sync::Arc<WriterLease>,
}
pub(crate) struct WriterLease(fs::File);
impl WriterLease {
    pub(crate) fn acquire(file: fs::File) -> Result<Self, fs::TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }
}
impl Drop for WriterLease {
    fn drop(&mut self) {
        // Release when the last guard finishes, even if a concurrently starting
        // subprocess temporarily retains a duplicate descriptor before exec.
        let _ = self.0.unlock();
    }
}
impl WorkspaceLock {
    pub fn acquire(workspace: &Workspace) -> Result<Self> {
        let lock = Self::vault_recovery(workspace)?;
        crate::vault::require_no_pending(workspace)?;
        Ok(lock)
    }
    pub(crate) fn vault_recovery(workspace: &Workspace) -> Result<Self> {
        let lock = Self::acquire_writer(workspace)?;
        ensure!(
            !workspace
                .path(crate::retention::archive::PENDING)?
                .try_exists()?,
            "Interrupted retention operation; run retention recover"
        );
        Ok(lock)
    }
    pub(crate) fn retention(workspace: &Workspace) -> Result<Self> {
        let lock = Self::acquire_writer(workspace)?;
        crate::vault::require_no_pending(workspace)?;
        Ok(lock)
    }
    fn acquire_writer(workspace: &Workspace) -> Result<Self> {
        let state = workspace.path(".pm-agent")?;
        fs::create_dir_all(&state)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&state, fs::Permissions::from_mode(0o700))?;
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(workspace.path(".pm-agent/workspace.lock")?)?;
        let lease = WriterLease::acquire(file)
            .context("Close other PM Agent processes before opening another writer")?;
        Ok(Self {
            root: workspace.root.clone(),
            _file: std::sync::Arc::new(lease),
        })
    }
    pub(crate) fn verify(&self, workspace: &Workspace) -> Result<()> {
        ensure!(
            self.root == workspace.root,
            "Workspace lock belongs to another Vault"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub path: String,
    pub title: String,
    pub kind: String,
    pub id: Option<String>,
    pub hash: String,
    pub metadata: Value,
    pub body: String,
}
/// Generated report labels are searchable, but only paths address these views.
/// The managed plan report under 06_Delivery retains its record identity.
pub(crate) fn report_view(path: &str, meta: &Value) -> bool {
    path.starts_with("90_Agent/Reports/") && meta["type"] == "report"
}

pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn trim_blank_body_lines(body: &str) -> &str {
    let skipped: usize = body
        .split_inclusive('\n')
        .take_while(|line| line.trim().is_empty())
        .map(str::len)
        .sum();
    &body[skipped..]
}

fn frontmatter(normalized: &str) -> Result<(&str, &str)> {
    let rest = normalized
        .strip_prefix("---\n")
        .context("Knowledge document requires YAML frontmatter")?;
    let (head, body) = rest
        .split_once("\n---\n")
        .or_else(|| rest.strip_suffix("\n---").map(|head| (head, "")))
        .context("Unclosed YAML frontmatter")?;
    Ok((head, trim_blank_body_lines(body)))
}

pub fn parse_note(text: &str) -> Result<(Value, String)> {
    let normalized = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let (head, body) = frontmatter(&normalized)?;
    let yaml: serde_yaml::Value =
        serde_yaml::from_str(head).context("Invalid or duplicate YAML properties")?;
    let meta: Value = serde_json::to_value(yaml)?;
    ensure!(meta.is_object(), "Properties must be an object");
    Ok((meta, body.to_owned()))
}
/// Settings are Obsidian YAML. Other managed records retain their flat-property
/// reader because their scalar spelling participates in legacy semantic hashes.
pub(crate) fn parse_settings(text: &str) -> Result<(Value, String)> {
    let normalized = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let (head, body) = frontmatter(&normalized)?;
    let properties: serde_yaml::Mapping = serde_yaml::from_str(head).map_err(|error| {
        if let Some(location) = error.location() {
            anyhow::anyhow!(
                "Invalid Settings YAML at file line {}, column {}. Check mapping indentation and duplicate keys: {error}",
                location.line() + 1, location.column()
            )
        } else {
            anyhow::anyhow!("Invalid Settings YAML. Use one mapping with unique property names: {error}")
        }
    })?;
    let mut metadata = serde_json::Map::new();
    for (key, yaml) in properties {
        let key = key
            .as_str()
            .context("Settings property names must be text; quote numeric or boolean keys")?;
        let value = serde_json::to_value(&yaml).with_context(|| {
            format!(
                "Settings property {key:?} needs JSON-compatible YAML values and text mapping keys"
            )
        })?;
        ensure!(
            serde_yaml::to_value(&value)? == yaml,
            "Settings property {key:?} cannot be preserved as JSON-compatible YAML. Use text mapping keys and finite, untagged values"
        );
        metadata.insert(key.into(), value);
    }
    Ok((Value::Object(metadata), body.into()))
}

pub fn note(meta: Value, body: &str) -> Result<String> {
    // JSON scalar syntax matches the existing Python/Obsidian property contract.
    let object = meta.as_object().context("Properties must be an object")?;
    let mut text = String::from("---\n");
    for (key, value) in object {
        text.push_str(&format!("{key}: {}\n", serde_json::to_string(value)?));
    }
    text.push_str("---\n\n");
    text.push_str(trim_blank_body_lines(body).trim_end());
    text.push('\n');
    Ok(text)
}

impl Workspace {
    /// Path guard for a staging directory or a synthetic workspace without a project marker.
    pub fn at(root: PathBuf) -> Self {
        Self {
            root,
            catalog: Default::default(),
        }
    }
    pub fn open(root: &Path) -> Result<Self> {
        let root = root.canonicalize().with_context(|| format!("Cannot resolve Vault directory\nPath: {}\nCheck --vault and the directory from which pm-agent was started.", root.display()))?;
        ensure!(
            root.join("00_Governance/Project.md").is_file(),
            "Expected an Agent PM workspace containing 00_Governance/Project.md\nVault: {}\nCheck --vault before changing project files.",
            root.display()
        );
        Ok(Self::at(root))
    }
    pub fn path(&self, relative: &str) -> Result<PathBuf> {
        let rel = Path::new(relative);
        ensure!(
            !relative.is_empty() && !rel.is_absolute(),
            "Use a nonempty workspace-relative path"
        );
        let mut p = self.root.clone();
        for component in rel.components() {
            match component {
                Component::Normal(x) => p.push(x),
                _ => bail!("Path traversal is not allowed"),
            }
            if let Ok(m) = fs::symlink_metadata(&p) {
                ensure!(
                    !m.file_type().is_symlink(),
                    "Symlinks are not permitted in workspace operations"
                );
            }
        }
        Ok(p)
    }
    // Resolve both names under the Vault policy before comparing identity.
    // Path components handle dot segments. File identity also catches hard
    // links and case aliases on case-insensitive filesystems.
    pub(crate) fn same_document(&self, target: &str, source: &str) -> Result<bool> {
        let target = self.path(target)?;
        let source = self.path(source)?;
        Ok(target == source
            || (target.try_exists()?
                && source.try_exists()?
                && same_file::is_same_file(target, source)?))
    }

    pub fn read(&self, relative: &str) -> Result<String> {
        #[cfg(test)]
        tests::OBSERVED_READS.with_borrow_mut(|reads| {
            if let Some(reads) = reads {
                reads.push(relative.to_owned());
            }
        });
        ensure!(
            vault_paths::readable_knowledge(relative),
            "Path is outside project knowledge scope"
        );
        let path = self.path(relative).with_context(|| {
            format!(
                "Cannot resolve project file\nVault: {}\nRelative path: {relative}",
                self.root.display()
            )
        })?;
        let metadata = fs::metadata(&path).with_context(|| {
            format!(
                "Cannot inspect project file metadata\nPath: {}",
                path.display()
            )
        })?;
        ensure!(
            metadata.is_file(),
            "Expected a regular project file\nPath: {}",
            path.display()
        );
        ensure!(
            metadata.len() <= MAX_FILE,
            "File exceeds the 2 MiB text limit; select a smaller source excerpt\nPath: {}",
            path.display()
        );
        fs::read_to_string(&path).with_context(|| format!("Cannot read UTF-8 text\nPath: {}\nRequest a reviewed extraction for binary source material, or restore the correct text file.", path.display()))
    }
    /// Use the same Vault inventory for new native records and authored drafts.
    /// Only a revision can reserve the identity already at its own path.
    pub(crate) fn document_ids_except(
        &self,
        revision: Option<&str>,
    ) -> Result<std::collections::HashSet<String>> {
        let mut ids = std::collections::HashSet::new();
        self.visit_documents(crate::records::MANAGED, |path, _| {
            if revision == Some(path.as_str()) {
                return Ok(());
            }
            // Preserve the flat record parser's ID semantics (including numeric-looking
            // strings). Identifiable invalid notes still reserve their YAML identity.
            let id = if crate::records::MANAGED
                .iter()
                .any(|root| Path::new(&path).starts_with(root))
            {
                crate::records::read(self, &path)
                    .or_else(|_| self.load_document(path))?
                    .id
            } else {
                self.load_document(path)?.id
            };
            ids.extend(id);
            Ok(())
        })?;
        Ok(ids)
    }

    pub(crate) fn check_document_id(&self, id: &str, revision: Option<&str>) -> Result<()> {
        ensure!(
            !self.document_ids_except(revision)?.contains(id),
            "Duplicate document ID: {id}"
        );
        Ok(())
    }

    pub fn documents(&self) -> Result<Vec<Document>> {
        let mut documents = vec![];
        self.visit_documents(&[], |path, _| {
            documents.push(self.load_document(path)?);
            Ok(())
        })?;
        documents.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(documents)
    }
    /// In a project record scan, also reject symlinks under the supplied roots,
    /// including in excluded subdirectories. Historical Baselines are checked separately.
    pub(crate) fn visit_documents(
        &self,
        symlink_free_roots: &[&str],
        mut visit: impl FnMut(String, &walkdir::DirEntry) -> Result<()>,
    ) -> Result<()> {
        for root in symlink_free_roots {
            self.path(root)?; // Check ancestors even if a managed subtree is missing.
        }
        let check_links =
            |path: &Path| symlink_free_roots.iter().any(|root| path.starts_with(root));
        #[cfg(test)]
        tests::DOCUMENT_SCANS.set(tests::DOCUMENT_SCANS.get() + 1);
        for entry in WalkDir::new(&self.root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                let relative = e.path().strip_prefix(&self.root).unwrap();
                // Inbox originals are untrusted intake inputs, never active project records.
                if relative == Path::new("01_Sources/Inbox") && e.file_type().is_dir() {
                    return false;
                }
                vault_paths::visits_document_entry(relative, e.file_type().is_file())
                    || (check_links(relative) && e.file_name() != "Baselines")
            })
        {
            let e = entry?;
            let relative = e.path().strip_prefix(&self.root)?;
            if check_links(relative) {
                ensure!(
                    !e.file_type().is_symlink(),
                    "Active project records cannot contain symlinks"
                );
                if relative
                    .iter()
                    .any(vault_paths::excluded_document_component)
                {
                    continue;
                }
            }
            if !e.file_type().is_file() || e.path().extension().is_none_or(|x| x != "md") {
                continue;
            }
            let relative = relative.to_string_lossy().replace('\\', "/");
            visit(relative, &e)?;
        }
        Ok(())
    }
    pub(crate) fn load_document(&self, relative: String) -> Result<Document> {
        let text = self.read(&relative)?;
        let (metadata, body) =
            if matches!(relative.as_str(), "index.md" | "log.md") && !text.starts_with("---\n") {
                (json!({"type":"Navigation","title":relative}), text.clone())
            } else {
                let parsed = if relative == SETTINGS {
                    parse_settings(&text)
                } else {
                    parse_note(&text)
                };
                match parsed {
                    Ok(note) => note,
                    Err(error) if relative.starts_with(".agents/skills/") => (
                        json!({"type":"Invalid Skill","title":relative,"error":error.to_string()}),
                        text.clone(),
                    ),
                    Err(error) => return Err(error).with_context(|| relative.clone()),
                }
            };
        Ok(Document {
            title: metadata["title"]
                .as_str()
                .or(metadata["name"].as_str())
                .unwrap_or(&relative)
                .into(),
            kind: metadata["type"].as_str().unwrap_or("Skill").into(),
            id: if report_view(&relative, &metadata) {
                None
            } else {
                metadata["id"].as_str().map(String::from)
            },
            hash: hash(text.as_bytes()),
            metadata,
            body,
            path: relative,
        })
    }
    pub fn delivery_focused(&self) -> Result<bool> {
        let (meta, _) = parse_settings(&self.read(SETTINGS)?)?;
        match meta.get("clarification_mode") {
            None => Ok(false),
            Some(v) if v == "full" => Ok(false),
            Some(v) if v == "delivery-focused" => Ok(true),
            _ => anyhow::bail!("Settings clarification_mode must be full or delivery-focused"),
        }
    }
    pub fn language(&self) -> Result<String> {
        let path = SETTINGS;
        let (m, _) = parse_settings(&self.read(path)?).with_context(|| {
            format!(
                "Cannot parse project language settings\nPath: {}",
                self.root.join(path).display()
            )
        })?;
        ensure!(m["agent_language"] == "en", "Agent language must be en");
        Ok(m["document_language"]
            .as_str()
            .filter(|x| !x.trim().is_empty())
            .context("Missing document_language")?
            .into())
    }
    pub fn save_draft(
        &self,
        relative: &str,
        content: &str,
        expected_hash: Option<&str>,
        citations: &[Value],
    ) -> Result<String> {
        ensure!(
            parse_note(content)?.0.get("capacity_source").is_none(),
            "Capacity comparison requires a confirmed Chat preview"
        );
        let output = self.prepare_draft(relative, content, expected_hash, citations)?;
        ensure!(
            !crate::draft_lifecycle::changes_sprint(
                self,
                relative,
                expected_hash,
                &parse_note(&output)?.0
            )?,
            "Sprint assignment changes require a confirmed Chat preview"
        );
        if expected_hash != Some(hash(output.as_bytes()).as_str()) {
            let target = self.path(relative)?;
            let check = |_: &fs::File| {
                ensure!(
                    self.prepare_draft(relative, content, expected_hash, citations)? == output,
                    "Draft changed before commit"
                );
                Ok(())
            };
            if expected_hash.is_some() {
                atomic_write_with(&target, output.as_bytes(), |file| {
                    check(file)?;
                    crate::draft_lifecycle::before_replace(self, relative)
                })?;
            } else {
                atomic_create_with(&target, output.as_bytes(), check)?;
            }
        }
        Ok(hash(output.as_bytes()))
    }
    /// Check the complete write contract without changing a file.
    pub(crate) fn prepare_draft(
        &self,
        relative: &str,
        content: &str,
        expected_hash: Option<&str>,
        citations: &[Value],
    ) -> Result<String> {
        let output = self.prepare_review_candidate(relative, content, expected_hash, citations)?;
        crate::clarification::ensure_draft(self, relative, &output, citations)?;
        Ok(output)
    }

    /// Structural and provenance checks shared by ordinary and provisional review.
    /// This function only renders bytes. It never authorizes a write.
    pub(crate) fn prepare_review_candidate(
        &self,
        relative: &str,
        content: &str,
        expected_hash: Option<&str>,
        citations: &[Value],
    ) -> Result<String> {
        ensure!(
            DRAFT_ROOTS.iter().any(|p| relative.starts_with(p))
                && !Path::new(relative).starts_with(crate::consolidation::ROOT)
                && !Path::new(relative).starts_with(crate::vault_paths::WITHDRAWAL_ARCHIVE),
            "Agent writes are restricted to project drafts under: {}. Choose a permitted Markdown path; use PM tools for controlled operations.",
            DRAFT_ROOTS.join(", ")
        );
        ensure!(
            relative.ends_with(".md") && content.len() <= MAX_FILE as usize,
            "Expected a Markdown draft under 2 MiB"
        );
        let (m, body) = parse_note(content)?;
        ensure!(
            m["id"] != "REPORT-PLAN" && m["type"] != "report",
            "Use the computed report command for reports"
        );
        ensure!(
            m["type"] != "question" && m.get("clarification_schema").is_none(),
            "Use ask_clarification to surface questions to the user"
        );
        for key in ["type", "title", "id", "language"] {
            ensure!(
                m[key].as_str().is_some_and(|v| !v.trim().is_empty()),
                "Missing required property: {key}"
            );
        }
        ensure!(
            m["language"] == self.language()?,
            "Draft language must match project Settings"
        );
        if m["type"] == "brd" {
            let records = crate::records::Records::for_edit(self)?;
            ensure!(
                records.brd_target(relative)? == m["id"],
                "{}",
                crate::records::BRD_TARGET
            );
        }
        if m["type"] == "pbi" && m["work_type"] == "enabler" && !m["origins"].is_null() {
            crate::records::Records::load(self)?
                .targets(m.get("origins"), crate::validation::ENABLER_ORIGINS)
                .context("WORK_ORIGIN: enabler origins must reference existing system_analysis, design, decision, requirement or question records. Keep a PRD as evidence only. Do not invent a requirement.")?;
        }
        if m["type"] == "pbi" && !m["sprint"].is_null() {
            crate::planning::require_assignment(self, relative, &m, &body)?;
            crate::planning::estimates::initial(&m, &body).with_context(|| {
                format!("{}: check the original estimate before assignment", m["id"])
            })?;
        }
        ensure!(body.starts_with("# "), "Draft needs a readable heading");
        ensure!(
            m["doc_status"] == "draft",
            "Agent document writes must be drafts: set doc_status to draft. For PBIs, delivery_status proposed is a separate field."
        );
        for key in [
            "verified",
            "reviewed_by",
            "reviewed_at",
            "decision",
            "baseline_id",
        ] {
            ensure!(
                m.get(key).is_none_or(Value::is_null),
                "Use governed PM procedures for {key}"
            );
        }
        ensure!(
            m.get("delivery_status")
                .is_none_or(|v| v.is_null() || v == "proposed"),
            "Agent drafts cannot advance delivery status"
        );
        ensure!(
            draft_workflow(&m) || m["workflow_status"] == "open",
            "Agent drafts cannot approve workflow outcomes"
        );
        ensure!(
            !citations.is_empty(),
            "At least one traceable source is required; ask for missing information"
        );
        for (index, citation) in citations.iter().enumerate() {
            let path = citation["path"].as_str().context("Citation needs path")?;
            ensure!(
                !self.same_document(relative, path)?,
                "citations[{index}] points to the edit target {relative}. A draft cannot establish its own source support. Keep its hash only in expected_hash and cite independent evidence."
            );
            crate::clarification::correction::ensure_current_source(self, path)?;
            let current = crate::sources::citation_digest(self, path)?;
            ensure!(
                citation["sha256"] == current,
                "Source hash mismatch: {path}. Reread this source and review the draft against its current bytes."
            );
            if let Some((asset, digest)) =
                crate::source_navigation::extraction_origin(self, path, &current)?
            {
                ensure!(
                    citations
                        .iter()
                        .any(|c| c["path"] == asset && c["sha256"] == digest),
                    "Missing original pin for {path}"
                );
            }
            if crate::sources::document_archive(path) {
                let (text, sha) =
                    crate::source_navigation::archive_extraction(self, path, &current)?;
                ensure!(
                    citations
                        .iter()
                        .any(|c| c["path"] == text && c["sha256"] == sha),
                    "Pin the matching extraction {text} alongside the original"
                );
            }
        }
        let dest = self.path(relative)?;
        if dest.exists() {
            let old = fs::read_to_string(&dest)?;
            let (meta, _) = parse_note(&old)?;
            ensure!(
                meta["type"] != "question" && meta.get("clarification_schema").is_none(),
                "Question scope and responses cannot be overwritten through write_draft"
            );
            ensure!(
                meta["doc_status"] == "draft",
                "Only existing draft documents can be edited by the Agent"
            );
            ensure!(
                meta["id"] == m["id"],
                "Preserve the existing document ID so inbound references remain valid"
            );
            ensure!(
                meta.get("baseline_id").is_none_or(Value::is_null),
                "Pinned content requires a new versioned draft"
            );
            ensure!(
                expected_hash == Some(hash(old.as_bytes()).as_str()),
                "Document changed; refresh and reconcile before writing"
            );
            ensure!(
                meta["type"] == m["type"],
                "Preserve the existing document type"
            );
            crate::draft_lifecycle::check_decision(&meta)?;
            if crate::draft_lifecycle::managed(&meta) {
                ensure!(
                    crate::draft_lifecycle::editable(&meta),
                    "Protected document {relative}. Use the governed change procedure"
                );
            }
        } else {
            ensure!(
                expected_hash.is_none(),
                "Expected document no longer exists"
            );
        }
        let id = m["id"].as_str().unwrap();
        self.check_document_id(id, Some(relative))?;
        let mut body = body;
        ensure!(
            m.get("capacity_observation").is_none() || m["capacity_source"].is_string(),
            "capacity_observation requires a pinned capacity_source"
        );
        if let Some(src) = m.get("capacity_source") {
            let path = src
                .as_str()
                .context("Expected capacity_source asset path")?;
            ensure!(
                crate::grounding::standalone_discussion(&m, relative)
                    && !dest.exists()
                    && [
                        "owner",
                        "sprint",
                        "baseline_id",
                        "workflow_status",
                        "delivery_status",
                        "forecast_version",
                        "work_packages",
                        "pending_decisions"
                    ]
                    .iter()
                    .all(|k| m[*k].is_null()),
                "Capacity comparison requires a new unassigned advisory discussion draft"
            );
            ensure!(
                citations.iter().any(|c| c["path"] == path
                    && c["sha256"]
                        .as_str()
                        .is_some_and(|h| path == format!("01_Sources/Assets/{h}.md"))),
                "Pin the content-addressed discussion input"
            );
            let raw = self.read(path)?;
            let digest = hash(raw.as_bytes());
            ensure!(
                path == format!("01_Sources/Assets/{digest}.md")
                    && citations
                        .iter()
                        .any(|c| c["path"] == path && c["sha256"] == digest),
                "Pin the exact original capacity scenario asset"
            );
            let (condition, line, _, _) =
                crate::planning::discussion_input(&m, &raw, &self.language()?)?;
            let records = crate::records::Records::for_edit(self)?;
            let parents = records.targets(m.get("parents"), &["brd"])?;
            ensure!(
                parents.len() == 1
                    && parents[0].metadata["doc_status"] == "draft"
                    && parents[0].metadata["baseline_id"].is_null()
                    && citations
                        .iter()
                        .any(|c| c["path"] == parents[0].path && c["sha256"] == parents[0].hash),
                "Pin the current BRD draft for this comparison"
            );
            let question = m["capacity_question"]
                .as_str()
                .context("Pin capacity_question for this condition")?;
            ensure!(
                question.starts_with("07_Decisions/QUESTION-")
                    && citations.iter().any(|c| c["path"] == question),
                "Pin the condition question"
            );
            let q = crate::records::read(self, question)?;
            ensure!(
                q.kind == "question"
                    && q.metadata["workflow_status"] == "resolved"
                    && citations
                        .iter()
                        .any(|c| c["path"] == q.path && c["sha256"] == q.hash)
                    && crate::clarification::active_roots(&records, &q.metadata)?
                        .contains(&parents[0].path)
                    && crate::clarification::answer(self, &q)? == condition,
                "Expected an exact published condition for this BRD"
            );

            ensure!(
                !body.contains(&line),
                "Omit the generated comparison from authored prose"
            );
            body = format!("{}\n\n{line}", body.trim_end());
        }
        let output = crate::draft_lifecycle::prepare(
            self,
            relative,
            expected_hash,
            sourced_note(m, &body, citations)?,
        )?;
        let candidate = crate::records::parse_document(relative, &output)?;
        crate::validation::inspect_draft_links(
            &mut crate::records::Records::for_edit(self)?,
            &candidate,
            &output,
            citations,
        )?;
        Ok(output)
    }
}

// Ordinary BRD edits inherit an omitted version. Replay against the actual
// predecessor metadata, which may differ from the current file on disk.
pub(crate) fn normalize_brd_revision(m: &mut Value, meta: &Value) -> Result<i64> {
    if m["version"].is_null() {
        ensure!(
            !meta["version"].is_null(),
            "Existing BRD has no recorded version; supply the verified positive revision explicitly"
        );
        m["version"] = meta["version"].clone();
    }
    let proposed = crate::records::positive_version(m)?;
    if !meta["version"].is_null() {
        ensure!(
            proposed >= crate::records::positive_version(meta)?,
            "Cannot downgrade an existing BRD version"
        );
    }
    Ok(proposed)
}

pub(crate) fn sourced_note(mut m: Value, body: &str, citations: &[Value]) -> Result<String> {
    let properties = m.as_object_mut().context("Expected draft properties")?;
    properties.insert(
        "evidence_paths".into(),
        json!(
            citations
                .iter()
                .filter_map(|c| c["path"].as_str())
                .collect::<Vec<_>>()
        ),
    );
    properties.insert(
        "sources".into(),
        json!(
            citations
                .iter()
                .map(|c| json!({"resource": c["path"], "sha256": c["sha256"]}))
                .collect::<Vec<_>>()
        ),
    );
    note(m, body)
}
pub(crate) fn atomic_create(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_create_with(path, bytes, |_| Ok(()))
}
pub(crate) fn atomic_create_with(
    path: &Path,
    bytes: &[u8],
    prepare: impl FnOnce(&fs::File) -> Result<()>,
) -> Result<()> {
    let parent = path.parent().context("Missing parent directory")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    prepare(temp.as_file())?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)
        .context("Record already exists. Use a new ID to preserve history")?;
    Ok(())
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write_with(path, bytes, |_| Ok(()))
}
pub(crate) fn atomic_write_with(
    path: &Path,
    bytes: &[u8],
    prepare: impl FnOnce(&fs::File) -> Result<()>,
) -> Result<()> {
    let parent = path.parent().context("Missing parent")?;
    fs::create_dir_all(parent).with_context(|| {
        format!(
            "Cannot create output directory\nPath: {}\nIntended file: {}",
            parent.display(),
            path.display()
        )
    })?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).with_context(|| {
        format!(
            "Cannot prepare temporary output file\nDestination: {}",
            path.display()
        )
    })?;
    temp.write_all(bytes)
        .with_context(|| format!("Cannot write output bytes\nDestination: {}", path.display()))?;
    prepare(temp.as_file())?;
    temp.as_file()
        .sync_all()
        .with_context(|| format!("Cannot flush output file\nDestination: {}", path.display()))?;
    temp.persist(path)
        .map_err(|e| e.error)
        .with_context(|| format!("Cannot publish output file\nPath: {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    pub fn workspace() -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("00_Governance")).unwrap();
        fs::write(
            d.path().join("00_Governance/Project.md"),
            note(
                json!({"type":"project","title":"Test","language":"en"}),
                "# Test",
            )
            .unwrap(),
        )
        .unwrap();
        fs::write(d.path().join("00_Governance/Settings.md"), note(json!({"type":"settings","title":"Settings","document_language":"en","agent_language":"en"}), "# Settings").unwrap()).unwrap();
        let w = Workspace::open(d.path()).unwrap();
        (d, w)
    }
    thread_local! {
        pub(super) static DOCUMENT_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        pub(super) static OBSERVED_READS: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
    }

    #[test]
    fn pm_commands_share_their_initial_record_scan() {
        let (_dir, w) = workspace();
        let source = "01_Sources/Notes/SRC-1.md";
        fs::create_dir_all(w.root.join("01_Sources/Notes")).unwrap();
        fs::write(
            w.root.join(source),
            note(json!({"type":"source","id":"SRC-1"}), "# Source").unwrap(),
        )
        .unwrap();
        fs::create_dir_all(w.root.join("07_Decisions/Changes")).unwrap();
        let change = note(
            json!({"type":"change","id":"CHG-1","workflow_schema":"delivery-v1",
            "workflow_status":"draft","evidence":["[[01_Sources/Notes/SRC-1]]"]}),
            "# Change",
        )
        .unwrap();
        fs::write(w.root.join("07_Decisions/Changes/CHG-1.md"), change).unwrap();
        for (command, args, expected_scans) in [
            ("questions", vec![], 1),
            ("materials", vec![], 1),
            ("delivery", vec![], 1),
            ("materials", vec!["SRC-1".to_owned()], 2),
            ("inspect", vec!["SRC-1".to_owned()], 2),
        ] {
            DOCUMENT_SCANS.set(0);
            OBSERVED_READS.set(Some(Vec::new()));
            let result = crate::governance::run(&w, command, &args).unwrap();
            let reads = OBSERVED_READS.take().unwrap();
            assert_eq!(result["successful"], true, "{result}");
            let count = reads.iter().filter(|p| p.as_str() == source).count();
            assert_eq!(DOCUMENT_SCANS.get(), expected_scans, "{command} {args:?}");
            assert_eq!(
                count, expected_scans,
                "Reads of {source} in {command} {args:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn record_scan_checks_links_in_excluded_subtrees_without_importing_their_notes() {
        let (_dir, w) = workspace();
        let excluded = w.root.join("05_Backlog/Assets");
        fs::create_dir_all(&excluded).unwrap();
        fs::write(excluded.join("raw.md"), "unparsed material").unwrap();
        let baselines = w.root.join("00_Governance/Baselines/old");
        fs::create_dir_all(&baselines).unwrap();
        std::os::unix::fs::symlink("missing", baselines.join("old-link")).unwrap();
        crate::records::Records::load(&w).unwrap();

        std::os::unix::fs::symlink("missing", excluded.join("broken")).unwrap();
        assert!(w.documents().is_ok());
        let error = crate::records::Records::load(&w)
            .err()
            .expect("managed symlink");
        assert!(error.to_string().contains("cannot contain symlinks"));
    }

    #[test]
    fn material_detail_rechecks_a_changed_source_after_using_the_initial_records() {
        let (_dir, w) = workspace();
        let source = w.root.join("01_Sources/Notes/SRC-1.md");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        let meta = json!({"type":"source","id":"SRC-1","title":"Test"});
        fs::write(&source, note(meta.clone(), "# Original").unwrap()).unwrap();
        let records = crate::records::Records::load(&w).unwrap();
        fs::write(&source, note(meta, "# Edited").unwrap()).unwrap();
        let linked = records.resolve("[[SRC-1]]").unwrap();
        assert_eq!(linked.body.trim(), "# Original");
        let error = crate::materials::inspect_records(&records, "SRC-1").unwrap_err();
        assert!(error.to_string().contains("Source record changed"));
        assert!(crate::materials::inspect(&w, "SRC-1").is_ok());
    }

    #[test]
    fn writer_lock_release_follows_guard_ownership_even_with_a_duplicate_descriptor() {
        let (_dir, w) = workspace();
        let lock = WorkspaceLock::acquire(&w).unwrap();
        // A subprocess starting on another thread can briefly inherit this open file.
        let descriptor = lock._file.0.try_clone().unwrap();
        let worker = lock.clone();
        drop(lock);
        assert!(WorkspaceLock::acquire(&w).is_err());
        drop(worker);
        let next = WorkspaceLock::acquire(&w).unwrap();
        drop(descriptor);
        assert!(WorkspaceLock::acquire(&w).is_err());
        drop(next);
        assert!(WorkspaceLock::acquire(&w).is_ok());
    }
    #[test]
    fn rejects_escape_and_symlinks() {
        let (_d, w) = workspace();
        assert!(w.path("../secret").is_err());
        assert!(w.path("/tmp/secret").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/tmp", w.root.join("escape")).unwrap();
            assert!(w.path("escape/x").is_err());
        }
        assert!(w.read(".pm-agent/config.toml").is_err());
    }
    #[test]
    fn controlled_drafts_repair_only_the_requested_legacy_record() {
        let (_dir, w) = workspace();
        let src = "00_Governance/Project.md";
        let pins = [json!({"path":src,"sha256":hash(w.read(src).unwrap().as_bytes())})];
        for kind in ["glossary", "design", "contract"] {
            let path = format!("02_Domain/{kind}/CONTEXT.md");
            let mut m = json!({"type":kind,"title":"Terms","id":format!("DOC-{kind}"),"language":"en","doc_status":"draft"});
            assert!(!crate::draft_lifecycle::managed(&m));
            let draft = note(m.clone(), "# Terms").unwrap();
            let dest = w.path(&path).unwrap();
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            let first = w.save_draft(&path, &draft, None, &pins).unwrap();
            let (mut prior, body) = parse_note(&w.read(&path).unwrap()).unwrap();
            assert_eq!(prior["version"], 1);
            prior.as_object_mut().unwrap().remove("version");
            let legacy = note(prior, &body).unwrap();
            atomic_write(&dest, legacy.as_bytes()).unwrap();
            let old = hash(legacy.as_bytes());
            assert!(w.save_draft(&path, &draft, Some(&first), &pins).is_err());
            let prepared = w.prepare_draft(&path, &draft, Some(&old), &pins).unwrap();
            assert_eq!(w.read(&path).unwrap(), legacy);
            assert_eq!(
                w.save_draft(&path, &draft, Some(&old), &pins).unwrap(),
                first
            );
            assert_eq!(w.read(&path).unwrap(), prepared);
            #[cfg(unix)]
            let inode = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&dest).unwrap());
            assert_eq!(
                w.save_draft(&path, &draft, Some(&first), &pins).unwrap(),
                first
            );
            #[cfg(unix)]
            assert_eq!(
                inode,
                std::os::unix::fs::MetadataExt::ino(&fs::metadata(&dest).unwrap())
            );
            for bad in [json!(0), json!(-1), json!("1")] {
                m["version"] = bad;
                assert!(
                    w.save_draft(
                        &path,
                        &note(m.clone(), "# Terms").unwrap(),
                        Some(&first),
                        &pins
                    )
                    .is_err()
                );
            }
            m["version"] = json!(1);
            m["doc_status"] = json!("approved");
            assert!(
                w.save_draft(&path, &note(m, "# Terms").unwrap(), Some(&first), &pins)
                    .is_err()
            );
            assert_eq!(w.read(&path).unwrap(), prepared);
        }
        for kind in [
            "decision",
            "system_analysis",
            "risk",
            "action",
            "change",
            "issue",
            "benefit",
        ] {
            assert!(crate::draft_lifecycle::versioned(kind));
        }
        for kind in ["question", "report", "evidence"] {
            assert!(!crate::draft_lifecycle::versioned(kind));
        }
    }
    #[test]
    fn native_revisions_track_content_and_effective_pins() {
        let (_dir, w) = workspace();
        let source = "00_Governance/Project.md";
        let other = "01_Sources/Assets/a.txt";
        atomic_write(&w.path(other).unwrap(), b"one").unwrap();
        let asset = "01_Sources/Assets/fixture.txt";
        atomic_write(&w.path(asset).unwrap(), b"Rule").unwrap();
        let evd = "01_Sources/Evidence/EVD-V.md";
        for (p, m) in [
            (
                "01_Sources/Notes/SRC-V.md",
                json!({"type":"source","id":"SRC-V","asset":asset,"sha256":hash(b"Rule")}),
            ),
            (
                evd,
                json!({"type":"evidence","id":"EVD-V","source_id":"SRC-V","locator":"line 1","source_sha256":hash(b"Rule")}),
            ),
        ] {
            atomic_write(&w.path(p).unwrap(), note(m, "# Rule").unwrap().as_bytes()).unwrap();
        }
        for (kind, root, id) in [
            ("glossary", "02_Domain", "LANG-V"),
            ("design", "03_Systems/Analysis", "DESIGN-V"),
            ("contract", "04_Requirements", "CONTRACT-V"),
            ("brd", "04_Requirements", "BRD-V"),
            ("prd", "04_Requirements", "PRD-V"),
            ("requirement", "04_Requirements", "REQ-V"),
            ("pbi", "05_Backlog", "PBI-V"),
            ("testcase", "08_Verification/Cases", "TC-V"),
            ("plan", "09_Operations", "PLAN-V"),
            ("delivery_plan", "09_Operations", "PLAN-D"),
        ] {
            let path = &format!("{root}/{id}.md");
            let mut meta = json!({"id":id,"type":kind,"title":"Test","doc_status":"draft","language":"en","version":88});
            let input = format!("01_Sources/Assets/{id}.txt");
            let other = input.as_str();
            atomic_write(&w.path(other).unwrap(), b"one").unwrap();
            let mut paths = vec![source, other];
            match kind {
                "prd" | "requirement" => {
                    let parent = if kind == "prd" {
                        "04_Requirements/BRD-V.md"
                    } else {
                        "04_Requirements/PRD-V.md"
                    };
                    paths.extend([parent, asset, evd]);
                    meta["parents"] = json!([parent]);
                    meta["evidence"] = json!([evd]);
                }
                "pbi" => {
                    paths.push("04_Requirements/REQ-V.md");
                    meta["satisfies"] = json!(["REQ-V"]);
                    meta["work_type"] = json!("feature");
                }
                _ => (),
            }
            let pins = || {
                paths
                    .iter()
                    .map(|p| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())}))
                    .collect::<Vec<_>>()
            };
            let draft = note(meta, "# First").unwrap();
            let saved = w.save_draft(path, &draft, None, &pins()).unwrap();
            let original = w.read(path).unwrap();
            assert_eq!(parse_note(&original).unwrap().0["version"], 1, "{kind}");
            let mut reversed = pins();
            reversed.reverse();
            assert_eq!(
                w.prepare_draft(path, &draft, Some(&saved), &reversed)
                    .unwrap(),
                original
            );
            let (mut metadata, body) = parse_note(&original).unwrap();
            for generated in [json!({}), json!({"at":"today"})] {
                metadata["generated"] = generated;
                let noop = note(metadata.clone(), &body).unwrap();
                assert_eq!(
                    w.prepare_draft(path, &noop, Some(&saved), &pins()).unwrap(),
                    original
                );
            }
            metadata["generated"]["by"] = json!("operator");
            let changed = note(metadata, &body).unwrap();
            let proposed = w
                .prepare_draft(path, &changed, Some(&saved), &pins())
                .unwrap();
            assert_eq!(parse_note(&proposed).unwrap().0["version"], 2);
            let edit = draft.replace("# First", "# Edit");
            let second = w.save_draft(path, &edit, Some(&saved), &pins()).unwrap();
            assert_eq!(parse_note(&w.read(path).unwrap()).unwrap().0["version"], 2);
            let stale = pins();
            atomic_write(&w.path(other).unwrap(), id.as_bytes()).unwrap();
            assert!(w.save_draft(path, &edit, Some(&second), &stale).is_err());
            assert_eq!(hash(w.read(path).unwrap().as_bytes()), second);
            w.save_draft(path, &edit, Some(&second), &pins()).unwrap();
            assert_eq!(parse_note(&w.read(path).unwrap()).unwrap().0["version"], 3);
        }
    }
    #[test]
    fn draft_metadata_only_changes_preserve_legacy_bytes_and_protected_targets() {
        let (_dir, w) = workspace();
        let path = "04_Requirements/BRD-PAPER.md";
        let source = "00_Governance/Project.md";
        let pins = [json!({"path":source,"sha256":hash(w.read(source).unwrap().as_bytes())})];
        let meta = json!({"type":"brd","id":"BRD-PAPER","doc_status":"draft","title":"Paper","language":"en","steps":["review","print"],"generated":{"by":"agent","at":"old"}});
        let original = sourced_note(meta.clone(), "# Paper", &pins).unwrap();
        let persist = |bytes: &str| {
            atomic_write(&w.path(path).unwrap(), bytes.as_bytes()).unwrap();
            hash(bytes.as_bytes())
        };
        let mut proposed = meta.clone();
        proposed["generated"]["at"] = json!("later");
        proposed["updated_at"] = json!("later");
        proposed["confirmed_at"] = json!("later");
        let prepare = |m: Value, digest: &str| {
            w.prepare_draft(path, &note(m, "# Paper").unwrap(), Some(digest), &pins)
        };
        let old = persist(&original);
        // A missing controlled version is not a valid no-op. Preparation alone never edits the legacy file.
        let repaired = prepare(proposed.clone(), &old).unwrap();
        assert_eq!(parse_note(&repaired).unwrap().0["version"], 1);
        assert_eq!(w.read(path).unwrap(), original);
        let valid = persist(&repaired);
        assert_eq!(prepare(proposed.clone(), &valid).unwrap(), repaired);
        persist(&original);
        proposed["steps"] = json!(["print", "review"]);
        let changed = prepare(proposed.clone(), &old).unwrap();
        assert_eq!(parse_note(&changed).unwrap().0["version"], 1);
        assert_eq!(w.read(path).unwrap(), original);
        for (key, value) in [
            ("version", json!(-1)),
            ("baseline_id", json!("BL-1")),
            ("doc_status", json!("approved")),
            ("workflow_status", json!("approved")),
            ("id", json!("PRD-OTHER")),
        ] {
            let mut invalid = meta.clone();
            invalid[key] = value;
            let bytes = note(invalid, "# Paper").unwrap();
            let error = prepare(proposed.clone(), &persist(&bytes))
                .unwrap_err()
                .to_string();
            if key == "version" {
                assert!(
                    error.contains(path) && error.contains("positive integer"),
                    "{error}"
                );
            }
            assert_eq!(w.read(path).unwrap(), bytes);
        }
        assert!(
            w.prepare_draft("05_Backlog/BRD-PAPER.md", &original, None, &pins)
                .is_err()
        );
    }
    #[test]
    fn brd_initial_version_uses_front_matter_and_preserves_legacy_state() {
        let (_dir, w) = workspace();
        let path = "04_Requirements/BRD-V.md";
        let source = "00_Governance/Project.md";
        let citations = [json!({"path":source,"sha256":hash(w.read(source).unwrap().as_bytes())})];
        let draft = |version: Value| {
            note(json!({"type":"brd","id":"BRD-V","language":"en","title":"Version fixture","doc_status":"draft","version":version}),"# Title\n\n> version: 9").unwrap()
        };
        let ready =
            |v, expected: Option<&str>| w.prepare_draft(path, &draft(v), expected, &citations);
        for invalid in [json!(0), json!(-1), json!("1"), json!(true), json!(1.5)] {
            assert!(ready(invalid, None).is_err());
        }
        for (v, n) in [(Value::Null, 1), (json!(6), 1)] {
            let (m, body) = parse_note(&ready(v, None).unwrap()).unwrap();
            assert_eq!(m["version"], n);
            assert!(body.contains("> version: 9"));
        }
        let old = draft(Value::Null);
        atomic_write(&w.path(path).unwrap(), old.as_bytes()).unwrap();
        let old_hash = hash(old.as_bytes());
        assert_eq!(
            parse_note(&ready(Value::Null, Some(&old_hash)).unwrap())
                .unwrap()
                .0["version"],
            1
        );
        assert!(ready(json!(4), Some("stale")).is_err());
        let saved = w
            .save_draft(path, &draft(json!(4)), Some(&old_hash), &citations)
            .unwrap();
        assert_eq!(
            ready(json!(1), Some(&saved)).unwrap(),
            w.read(path).unwrap()
        );
    }
    #[test]
    fn rejects_stale_source_and_overwriting_external_edit() {
        let (_d, w) = workspace();
        let source = w.read("00_Governance/Project.md").unwrap();
        let citation = json!({"path":"00_Governance/Project.md","sha256":hash(source.as_bytes())});
        let draft = note(
            json!({"type":"contract","title":"Draft","id":"PRD-1","language":"en","doc_status":"draft"}),
            "# Draft",
        )
        .unwrap();
        let h = w
            .save_draft(
                "04_Requirements/PRD/PRD-1.md",
                &draft,
                None,
                std::slice::from_ref(&citation),
            )
            .unwrap();
        assert!(
            w.save_draft(
                "04_Requirements/PRD/PRD-1.md",
                &draft,
                Some("old"),
                std::slice::from_ref(&citation)
            )
            .is_err()
        );
        assert!(
            w.save_draft(
                "04_Requirements/PRD/PRD-1.md",
                &draft,
                Some(&h),
                &[citation]
            )
            .is_ok()
        );
        assert!(
            w.save_draft(
                "04_Requirements/PRD/PRD-2.md",
                &draft,
                None,
                &[json!({"path":"00_Governance/Project.md","sha256":"old"})]
            )
            .is_err()
        );
    }
    #[test]
    fn duplicate_yaml_is_an_error() {
        assert!(parse_note("---\ntype: x\ntype: y\n---\n# X").is_err());
    }
}
