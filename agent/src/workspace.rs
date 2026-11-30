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
// Explicit knowledge documents outside the project folders. Never grant access
// to application code, build outputs, configuration or arbitrary sibling files.
pub(crate) const GUIDES: &[&str] = &[
    "agent/README.md",
    "agent/Implementation.md",
    "agent/Interaction.md",
    "agent/Troubleshooting.md",
    "agent/Skills.md",
    "agent/Editing.md",
    "agent/Planning-View.md",
    "agent/Clarification.md",
    "agent/Inspection.md",
    "agent/Materials.md",
    "agent/Material-Reviews.md",
    "agent/Delivery-Workflows.md",
    "agent/Automatic-Refresh.md",
    "agent/Provider-Probes.md",
    "agent/Session-Limits.md",
    "agent/Backup-and-Restore.md",
    "agent/Storage-Migrations.md",
    "agent/Installation.md",
    "agent/Evaluation.md",
    "agent/Grounding.md",
    "tests/README.md",
];
const FOLDERS: &[&str] = &[
    "00_Governance",
    "01_Sources",
    "02_Domain",
    "03_Systems",
    "04_Requirements",
    "05_Backlog",
    "06_Delivery",
    "07_Decisions",
    "08_Verification",
    "09_Operations",
    "80_Templates",
    "90_Agent",
    ".agents",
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
        let lock = Self::retention(workspace)?;
        ensure!(
            !workspace
                .path(crate::retention::archive::PENDING)?
                .try_exists()?,
            "Interrupted retention operation; run retention recover"
        );
        Ok(lock)
    }
    pub(crate) fn retention(workspace: &Workspace) -> Result<Self> {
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
pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn parse_note(text: &str) -> Result<(Value, String)> {
    let normalized = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let rest = normalized
        .strip_prefix("---\n")
        .context("Knowledge document requires YAML frontmatter")?;
    let (head, body) = rest
        .split_once("\n---\n")
        .or_else(|| rest.strip_suffix("\n---").map(|head| (head, "")))
        .context("Unclosed YAML frontmatter")?;
    let yaml: serde_yaml::Value =
        serde_yaml::from_str(head).context("Invalid or duplicate YAML properties")?;
    let meta: Value = serde_json::to_value(yaml)?;
    ensure!(meta.is_object(), "Properties must be an object");
    Ok((meta, body.trim_start().to_string()))
}
pub fn note(meta: Value, body: &str) -> Result<String> {
    // JSON scalar syntax matches the existing Python/Obsidian property contract.
    let object = meta.as_object().context("Properties must be an object")?;
    let mut text = String::from("---\n");
    for (key, value) in object {
        text.push_str(&format!("{key}: {}\n", serde_json::to_string(value)?));
    }
    text.push_str("---\n\n");
    text.push_str(body.trim());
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
    pub fn read(&self, relative: &str) -> Result<String> {
        #[cfg(test)]
        tests::OBSERVED_READS.with_borrow_mut(|reads| {
            if let Some(reads) = reads {
                reads.push(relative.to_owned());
            }
        });
        let first = relative.split('/').next().unwrap_or("");
        ensure!(
            FOLDERS.contains(&first)
                || GUIDES.contains(&relative)
                || matches!(
                    relative,
                    "AGENTS.md"
                        | "README.md"
                        | "HOME.md"
                        | "References.md"
                        | "tools/README.md"
                        | "CONTEXT-MAP.md"
                        | "index.md"
                        | "log.md"
                ),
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
        let excluded = |name: &std::ffi::OsStr| {
            matches!(
                name.to_str(),
                Some("Assets" | "Snapshots" | "Baselines" | "Inbox" | "Extracted" | "__pycache__")
            )
        };
        #[cfg(test)]
        tests::DOCUMENT_SCANS.set(tests::DOCUMENT_SCANS.get() + 1);
        for entry in WalkDir::new(&self.root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                let name = e.file_name().to_string_lossy();
                e.depth() == 0
                    || if e.depth() == 1 {
                        FOLDERS.contains(&name.as_ref())
                            || matches!(name.as_ref(), "agent" | "tests")
                            || e.file_type().is_file()
                    } else {
                        let relative = e.path().strip_prefix(&self.root).unwrap();
                        if relative == Path::new(crate::retention::archive::PUBLIC) {
                            return false;
                        }
                        if relative.starts_with("agent") || relative.starts_with("tests") {
                            GUIDES.contains(&relative.to_string_lossy().as_ref())
                        } else {
                            !excluded(e.file_name())
                                || (name != "Baselines" && check_links(relative))
                        }
                    }
            })
        {
            let e = entry?;
            let relative = e.path().strip_prefix(&self.root)?;
            if check_links(relative) {
                ensure!(
                    !e.file_type().is_symlink(),
                    "Active project records cannot contain symlinks"
                );
                if relative.iter().any(excluded) {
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
                match parse_note(&text) {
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
            id: metadata["id"].as_str().map(String::from),
            hash: hash(text.as_bytes()),
            metadata,
            body,
            path: relative,
        })
    }
    pub fn language(&self) -> Result<String> {
        let path = "00_Governance/Settings.md";
        let (m, _) = parse_note(&self.read(path)?).with_context(|| {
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
        let output = self.prepare_draft(relative, content, expected_hash, citations)?;
        atomic_write(&self.path(relative)?, output.as_bytes())?;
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
        ensure!(
            DRAFT_ROOTS.iter().any(|p| relative.starts_with(p))
                && !Path::new(relative).starts_with(crate::consolidation::ROOT),
            "Agent writes are restricted to project drafts under: {}. Choose a permitted Markdown path; use PM tools for controlled operations.",
            DRAFT_ROOTS.join(", ")
        );
        ensure!(
            relative.ends_with(".md") && content.len() <= MAX_FILE as usize,
            "Expected a Markdown draft under 2 MiB"
        );
        let (m, body) = parse_note(content)?;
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
            m.get("workflow_status")
                .is_none_or(|v| v.is_null() || v == "draft" || v == "open"),
            "Agent drafts cannot approve workflow outcomes"
        );
        ensure!(
            !citations.is_empty(),
            "At least one traceable source is required; ask for missing information"
        );
        for citation in citations {
            let path = citation["path"].as_str().context("Citation needs path")?;
            let current = self.read(path)?;
            ensure!(
                citation["sha256"] == hash(current.as_bytes()),
                "Source changed or hash missing: {path}; reread and review the draft"
            );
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
            if meta["type"] == "prd" || m["type"] == "prd" {
                ensure!(
                    meta["type"] == m["type"] && meta["id"] == m["id"],
                    "A PRD draft update must preserve its record type and ID"
                );
            }
            ensure!(
                meta.get("baseline_id").is_none_or(Value::is_null),
                "Pinned content requires a new versioned draft"
            );
            ensure!(
                expected_hash == Some(hash(old.as_bytes()).as_str()),
                "Document changed; refresh and reconcile before writing"
            );
        } else {
            ensure!(
                expected_hash.is_none(),
                "Expected document no longer exists"
            );
        }
        let id = m["id"].as_str().unwrap();
        ensure!(
            !self
                .documents()?
                .iter()
                .any(|d| d.path != relative && d.id.as_deref() == Some(id)),
            "Duplicate document ID: {id}"
        );
        let mut properties = m.as_object().unwrap().clone();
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
        let output = note(Value::Object(properties), &body)?;
        crate::clarification::ensure_draft(self, relative, &output, citations)?;
        Ok(output)
    }
}
pub(crate) fn atomic_create(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing parent directory")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)
        .context("Record already exists. Use a new ID to preserve history")?;
    Ok(())
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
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
    fn rejects_stale_source_and_overwriting_external_edit() {
        let (_d, w) = workspace();
        let source = w.read("00_Governance/Project.md").unwrap();
        let citation = json!({"path":"00_Governance/Project.md","sha256":hash(source.as_bytes())});
        let draft = note(
            json!({"type":"prd","title":"Draft","id":"PRD-1","language":"en","doc_status":"draft"}),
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
