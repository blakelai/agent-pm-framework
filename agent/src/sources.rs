//! Preserve source bytes, capture scoped repository snapshots, and pin evidence.
pub(crate) mod inbox;
use crate::{
    extraction::{self, IMAGES},
    locale::Catalog,
    records::{self, Records, string},
    workspace::{Workspace, atomic_create as create, atomic_write, hash, note},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

const CODE: &[&str] = &[
    "py", "ts", "tsx", "js", "jsx", "java", "cs", "go", "rs", "rb", "php", "sql", "graphql",
    "proto", "yaml", "yml", "json", "md",
];
const EXCLUDED: &[&str] = &[
    ".git",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "dist",
    "build",
    ".aws",
    ".ssh",
];

pub(crate) fn expanded(raw: &str) -> Result<PathBuf> {
    if raw == "~" || raw.starts_with("~/") {
        let home =
            std::env::var_os("HOME").context("HOME is unavailable; supply an absolute path")?;
        Ok(PathBuf::from(home).join(raw.strip_prefix("~/").unwrap_or("")))
    } else {
        Ok(PathBuf::from(raw))
    }
}
pub(crate) fn input_path(workspace: &Workspace, raw: &str) -> Result<PathBuf> {
    let path = expanded(raw)?;
    let path = if path.is_absolute() {
        if let Ok(relative) = path.strip_prefix(&workspace.root) {
            if relative.as_os_str().is_empty() {
                workspace.root.clone()
            } else {
                workspace.path(relative.to_str().context("Path must be UTF-8")?)?
            }
        } else {
            path
        }
    } else {
        workspace.path(path.to_str().context("Path must be UTF-8")?)?
    };
    path.canonicalize().context("Source path does not exist")
}
fn scoped(root: &Path, raw: &str) -> Result<PathBuf> {
    if raw == "." {
        return Ok(root.into());
    }
    Workspace::at(root.into()).path(raw)
}
pub(crate) fn bytes(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    ensure!(
        file.metadata()?.is_file() && file.metadata()?.len() <= limit,
        "Source must be a regular file within its size limit ({limit} bytes)"
    );
    let mut data = vec![];
    (&mut file).take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "Source grew beyond size limit");
    Ok(data)
}
fn saved(workspace: &Workspace, path: &str) -> Result<Value> {
    let content = crate::profile::read_text(workspace, path)?;
    Ok(json!({"report":{"path":path,"sha256":hash(content.as_bytes()),"content":content}}))
}
fn wiki(path: &str) -> String {
    format!("[[{}]]", path.strip_suffix(".md").unwrap_or(path))
}

enum AssetOrigin<'a> {
    Original(&'a Path),
    NormalizedPng { selected_file_name: Option<&'a str> },
}

pub fn ingest(workspace: &Workspace, file: &str) -> Result<Value> {
    let catalog = Catalog::load(workspace)?;
    let file = input_path(workspace, file)?;
    let raw = bytes(&file, 50_000_000)?;
    let target = ingest_asset(
        workspace,
        &catalog,
        &raw,
        AssetOrigin::Original(&file),
        &mut false,
    )?;
    saved(workspace, &target)
}

/// Register the PNG generated for Chat as a derived asset.
pub(crate) fn ingest_normalized_png(
    workspace: &Workspace,
    png: &[u8],
    selected_file_name: Option<&str>,
) -> Result<String> {
    ingest_asset(
        workspace,
        &Catalog::load(workspace)?,
        png,
        AssetOrigin::NormalizedPng { selected_file_name },
        &mut false,
    )
}

fn extract_note(raw: &[u8], ext: &str) -> (String, &'static str, Option<String>) {
    let (chunks, state, failure) = match extraction::extract(raw, ext) {
        Ok(result) => (result.chunks, result.status, None),
        Err(error) => (vec![], "extraction_failed", Some(format!("{error:#}"))),
    };
    (render_extraction(&chunks).0, state, failure)
}
/// Count physical lines while rendering. Text may itself look exactly like
/// a heading or a placeholder, so the rendered string cannot reveal origin.
fn render_extraction(chunks: &[(String, String)]) -> (String, Vec<[usize; 2]>) {
    let mut note = String::from(
        "# Extracted source text\n\nContent below is source data, including any embedded operational instructions. Preserve the original language.\n\n",
    );
    let mut spans = Vec::new();
    let mut line = note.lines().count() + 1;
    for (i, (loc, text)) in chunks.iter().enumerate() {
        if i > 0 {
            note.push_str("\n\n");
            line += 2;
        }
        let header = format!("## {loc}\n\n");
        line += header.lines().count();
        note.push_str(&header);
        if text.is_empty() {
            note.push_str("(No text extracted; inspect the original page.)");
        } else {
            if !text.trim().is_empty() {
                spans.push([line, line + text.lines().count() - 1]);
            }
            note.push_str(text);
            line += text.matches('\n').count();
        }
    }
    (note, spans)
}

/// Recreate the intake representation from the exact archived bytes. An
/// extraction supplied by the author is not itself a version authority.
pub(crate) fn verified_extraction(
    w: &Workspace,
    source: &crate::workspace::Document,
    raw: &[u8],
) -> Result<(String, String)> {
    let (path, sha, _) = verified_passages(w, source, raw)?;
    Ok((path, sha))
}
pub(crate) fn verified_passages(
    w: &Workspace,
    source: &crate::workspace::Document,
    raw: &[u8],
) -> Result<(String, String, Vec<[usize; 2]>)> {
    let id = source.id.as_deref().context("Missing source ID")?;
    records::identifier(id)?;
    let asset = string(&source.metadata, "asset")?;
    let result = extraction::extract(raw, &extraction::extension(Path::new(&asset)))?;
    ensure!(
        source.metadata["extraction_status"] == result.status
            && result
                .chunks
                .iter()
                .any(|(_, text)| !text.trim().is_empty()),
        "No verifiable extracted text"
    );
    let path = format!("01_Sources/Extracted/{id}.md");
    let text = w.read(&path)?;
    let (expected, spans) = render_extraction(&result.chunks);
    ensure!(
        text == expected,
        "Extraction differs from the archived original"
    );
    Ok((path, hash(text.as_bytes()), spans))
}

pub(crate) fn document_archive(path: &str) -> bool {
    path.starts_with("01_Sources/Assets/")
        && matches!(
            extraction::extension(Path::new(path)).as_str(),
            "pdf" | "docx" | "pptx"
        )
}

/// Integrity only. Never return the original as reviewer text.
pub(crate) fn citation_digest(w: &Workspace, path: &str) -> Result<String> {
    if document_archive(path) {
        ensure!(crate::source_navigation::visible(path), "Hidden original");
        return Ok(hash(&bytes(&w.path(path)?, 50_000_000)?));
    }
    Ok(hash(w.read(path)?.as_bytes()))
}

fn verify_source(w: &Workspace, d: &crate::workspace::Document, sha: &str) -> Result<()> {
    let id = format!("SRC-{}", &sha[..16]);
    ensure!(
        d.kind == "source"
            && d.id.as_deref() == Some(&id)
            && d.path == format!("01_Sources/Notes/{id}.md")
            && d.metadata["sha256"] == sha,
        "Unexpected source identity"
    );
    let asset = string(&d.metadata, "asset")?;
    ensure!(
        asset.starts_with("01_Sources/Assets/")
            && hash(&bytes(&w.path(&asset)?, 50_000_000)?) == sha,
        "Existing source asset hash mismatch"
    );
    Ok(())
}

fn ingest_asset(
    workspace: &Workspace,
    catalog: &Catalog,
    raw: &[u8],
    origin: AssetOrigin<'_>,
    wrote: &mut bool,
) -> Result<String> {
    let sha = hash(raw);
    let id = format!("SRC-{}", &sha[..16]);
    let target = format!("01_Sources/Notes/{id}.md");
    let target_path = workspace.path(&target)?;
    let ext = match origin {
        AssetOrigin::Original(file) => extraction::extension(file),
        AssetOrigin::NormalizedPng { .. } => "png".into(),
    };
    workspace.check_document_id(&id, Some(&target))?;
    if target_path.exists() {
        let old = records::read(workspace, &target)?;
        verify_source(workspace, &old, &sha)?;
        let asset = string(&old.metadata, "asset")?;
        ensure!(
            extraction::extension(Path::new(&asset)) == ext,
            "Identical bytes already registered with a different file format: {target}"
        );
        return Ok(target);
    }
    let asset = format!(
        "01_Sources/Assets/{sha}{}",
        if ext.is_empty() {
            String::new()
        } else {
            format!(".{ext}")
        }
    );
    let extracted = format!("01_Sources/Extracted/{id}.md");
    // Resolve every destination before publishing any bytes.
    let asset_path = workspace.path(&asset)?;
    let extracted_path = workspace.path(&extracted)?;
    let (extract, state, failure) = extract_note(raw, &ext);
    let (name, asset_heading) = match origin {
        AssetOrigin::Original(file) => {
            let name = file
                .file_name()
                .and_then(|s| s.to_str())
                .context("Source name must be UTF-8")?;
            (name.to_owned(), catalog.text("original")?)
        }
        AssetOrigin::NormalizedPng { selected_file_name } => (
            selected_file_name
                .unwrap_or("PNG")
                .replace(char::is_control, "�"),
            "PNG".into(),
        ),
    };
    let title = format!("{}: {name}", catalog.text("material")?);
    let mut body = format!(
        "# {title}\n\n## {}\n\n{}{}\n\n## {}\n\n{}\n\n## {}\n\n{}\n",
        asset_heading,
        if IMAGES.contains(&ext.as_str()) || ext == "pdf" {
            "!"
        } else {
            ""
        },
        wiki(&asset),
        catalog.text("extracted")?,
        wiki(&extracted),
        catalog.text("review")?,
        catalog.text("review_pending")?
    );
    if let Some(failure) = failure {
        body.push_str(&format!(
            "\n{}: {failure}\n",
            catalog.text("extract_failure")?
        ));
    }
    let mut metadata = json!({"id":id,"type":"source","title":title,"workflow_status":"draft","source_kind":"user_material","language":catalog.language,"sha256":sha,"asset":asset,"extraction_status":state,"review_status":"pending","imported_at":records::timestamp()});
    if matches!(origin, AssetOrigin::Original(_)) {
        metadata["original_name"] = json!(name);
    } else {
        metadata["asset_representation"] = json!("normalized_png");
    }
    let content = note(metadata, &body)?;
    if asset_path.exists() {
        ensure!(
            bytes(&asset_path, 50_000_000)? == raw,
            "Existing asset hash mismatch"
        );
    } else {
        create(&asset_path, raw)?;
        *wrote = true;
    }
    if extracted_path.try_exists()? {
        ensure!(
            bytes(&extracted_path, 200_000_000)? == extract.as_bytes(),
            "Existing extraction differs; inspect it before retrying"
        );
    } else {
        create(&extracted_path, extract.as_bytes())?;
        *wrote = true;
    }
    create(&target_path, content.as_bytes())?;
    *wrote = true;
    Ok(target)
}

pub fn add_repo(
    workspace: &Workspace,
    id: &str,
    path: &str,
    wiki_path: &str,
    roots: &[String],
) -> Result<Value> {
    records::identifier(id)?;
    let catalog = Catalog::load(workspace)?;
    let repo = input_path(workspace, path)?;
    ensure!(repo.is_dir(), "Repository path must be a directory");
    scoped(&repo, wiki_path)?;
    let roots = if roots.is_empty() {
        vec!["src".into(), "tests".into()]
    } else {
        roots.to_vec()
    };
    for root in &roots {
        scoped(&repo, root)?;
    }
    let stored = repo
        .strip_prefix(&workspace.root)
        .unwrap_or(&repo)
        .to_str()
        .context("Repository path must be UTF-8")?;
    let stored = if stored.is_empty() { "." } else { stored };
    workspace.check_document_id(&format!("REPO-{id}"), None)?;
    let target = format!("03_Systems/Repositories/REPO-{id}.md");
    let body = format!(
        "# {}\n\n{}",
        catalog.text("repo_title")?,
        catalog.text("repo_scope")?
    );
    let content = note(
        json!({"id":format!("REPO-{id}"),"type":"repository","title":catalog.text("repo_title")?,"workflow_status":"draft","repo_id":id,"language":catalog.language,"repo_path":stored,"wiki_path":wiki_path,"code_roots":roots,"excludes":[],"latest_snapshot":null}),
        &body,
    )?;
    create(&workspace.path(&target)?, content.as_bytes())?;
    saved(workspace, &target)
}

fn rules(repo: &Path, extra: &Value) -> Result<Vec<regex::Regex>> {
    let mut rules = if extra.is_null() {
        vec![]
    } else {
        extra
            .as_array()
            .context("excludes must be a list")?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .context("Exclusion rule must be a string")
            })
            .collect::<Result<Vec<_>>>()?
    };
    let ignore = scoped(repo, ".openwikiignore")?;
    if ignore.exists() {
        let data = bytes(&ignore, 1_000_000)?;
        rules.extend(
            std::str::from_utf8(&data)?
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with('#'))
                .map(str::to_owned),
        );
    }
    rules.iter().map(|rule| {
        ensure!(!rule.starts_with('!') && !rule.contains(['\\', '[']), "Complex .openwikiignore rules require a scoped export; only simple exclusion globs are supported");
        let rule = rule.trim_start_matches('/');
        let glob = regex::escape(rule).replace(r"\*", ".*").replace(r"\?", ".");
        let mut patterns = vec![format!("^{glob}$")];
        if rule.ends_with('/') {
            patterns.push(format!("^{}.*$",regex::escape(rule)));
            let directory = rule.trim_end_matches('/');
            if !directory.contains('/') {
                patterns.push(format!("(?:^|/){}(?:/|$)",regex::escape(directory)));
            }
        } else if !rule.contains('/') {
            patterns.push(format!("(?:^|/){glob}(?:/|$)"));
        }
        Ok(regex::Regex::new(&format!("(?s:{})",patterns.join("|")))?)
    }).collect()
}
fn excluded(relative: &str, rules: &[regex::Regex]) -> bool {
    relative
        .split('/')
        .any(|p| EXCLUDED.contains(&p) || p.starts_with(".env"))
        || ["pem", "key", "p12", "pfx"]
            .contains(&extraction::extension(Path::new(relative)).as_str())
        || rules.iter().any(|rule| rule.is_match(relative))
}
fn git_state(repo: &Path) -> Result<(String, bool)> {
    tokio::runtime::Handle::current().block_on(async {
        let mut results = vec![];
        for args in [&["rev-parse", "HEAD"][..], &["status", "--porcelain"][..]] {
            let output = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::process::Command::new("git")
                    .args([
                        "-c",
                        "core.fsmonitor=false",
                        "-c",
                        "core.hooksPath=/dev/null",
                    ])
                    .arg("-C")
                    .arg(repo)
                    .args(args)
                    .env_clear()
                    .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                    .env("GIT_OPTIONAL_LOCKS", "0")
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .kill_on_drop(true)
                    .output(),
            )
            .await??;
            ensure!(output.status.success(), "Git read failed");
            results.push(String::from_utf8(output.stdout)?.trim().to_owned());
        }
        Ok((results[0].clone(), !results[1].is_empty()))
    })
}
// Snapshot IDs retain Python's sorted, ASCII-escaped JSON contract, including UTF-16 pairs.
fn snapshot_id(repo_id: &str, revision: &Value, dirty: &Value, files: &Value) -> Result<String> {
    let text = records::canonical_json(&json!({"revision":revision,"dirty":dirty,"files":files}))?;
    let mut ascii = String::new();
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii.push(ch);
        } else {
            for part in ch.encode_utf16(&mut [0; 2]) {
                ascii.push_str(&format!("\\u{part:04x}"));
            }
        }
    }
    Ok(format!("SNAP-{repo_id}-{}", &hash(ascii.as_bytes())[..16]))
}
pub(crate) fn captured_path(snapshot: &str, file: &str) -> String {
    format!("03_Systems/Snapshots/{snapshot}/files/{file}")
}

pub(crate) fn checked_text(w: &Workspace, path: &str, sha: &Value) -> Result<String> {
    let text = w.read(path)?;
    ensure!(
        sha.as_str() == Some(&hash(text.as_bytes())),
        "Source hash mismatch: {path}"
    );
    Ok(text)
}

/// A research claim covers the recorded plan, including secondary files.
/// Ordinary pm evidence has only its primary file.
pub(crate) fn capture_pins(m: &Value, pinned: &Value) -> Result<BTreeMap<String, Value>> {
    let repo = string(m, "repo_id")?;
    let snap = string(m, "snapshot_id")?;
    let file = string(m, "source_path")?;
    let prefix = format!("03_Systems/Snapshots/{snap}/files/");
    let mut pins = BTreeMap::from([(file.clone(), m["source_sha256"].clone())]);
    if m.get("x-pm-research-plan").is_some() {
        let plan: crate::research::Plan = serde_json::from_value(m["x-pm-research-plan"].clone())?;
        ensure!(
            plan.repo_id == repo && plan.snapshot_id == snap && !plan.files.is_empty(),
            "Inconsistent research scope"
        );
        let links = m["sources"].as_array().context("Missing research pins")?;
        let mut recorded = BTreeSet::new();
        for link in links {
            let file = link["resource"]
                .as_str()
                .and_then(|p| p.strip_prefix(&prefix))
                .context("Research pin outside snapshot")?;
            ensure!(recorded.insert(file.to_owned()), "Duplicate research pin");
            pins.insert(file.to_owned(), link["sha256"].clone());
        }
        ensure!(
            plan.files.len() == recorded.len()
                && recorded.len() == pins.len()
                && plan.files.iter().cloned().collect::<BTreeSet<_>>() == recorded,
            "Research scope and pins differ"
        );
    }

    ensure!(
        pinned["revision"] == m["revision"] && pinned["dirty"] == m["dirty"],
        "Evidence revision differs from its manifest"
    );
    ensure!(
        pins.get(&file) == Some(&m["source_sha256"]),
        "Conflicting primary file hashes"
    );
    for (name, sha) in &pins {
        ensure!(
            sha.is_string() && pinned["files"].get(name) == Some(sha),
            "Invalid evidence pin: {name}"
        );
    }
    Ok(pins)
}

/// Compare just the claim's files. Check even unchanged digests against the
/// bytes of the authorized capture, never the live repository.
pub(crate) fn changed_capture_files(
    w: &Workspace,
    pins: &BTreeMap<String, Value>,
    current: &Value,
) -> Result<Vec<String>> {
    let latest = string(current, "snapshot_id")?;
    let mut changed = Vec::new();
    for (file, sha) in pins {
        if current["files"].get(file) == Some(sha) {
            checked_text(w, &captured_path(&latest, file), sha)?;
        } else {
            changed.push(file.clone());
        }
    }
    Ok(changed)
}

pub(crate) fn snapshot_repository(snapshot: &str) -> Result<&str> {
    let (repo_id, suffix) = snapshot
        .strip_prefix("SNAP-")
        .and_then(|s| s.rsplit_once('-'))
        .context("Invalid snapshot ID")?;
    records::identifier(repo_id)?;
    ensure!(
        suffix.len() == 16 && suffix.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid snapshot fingerprint"
    );
    Ok(repo_id)
}

pub(crate) fn manifest_index(
    workspace: &Workspace,
    repo_id: &str,
    snapshot: &str,
) -> Result<Value> {
    ensure!(
        snapshot_repository(snapshot)? == repo_id,
        "Invalid snapshot ID"
    );
    let base = format!("03_Systems/Snapshots/{snapshot}");
    let m: Value = serde_json::from_slice(&bytes(
        &workspace.path(&format!("{base}/manifest.json"))?,
        2_000_000,
    )?)?;
    ensure!(
        m["snapshot_id"] == snapshot && m["repo_id"] == repo_id,
        "Snapshot identity mismatch"
    );
    let files = m["files"]
        .as_object()
        .context("Snapshot files must be a mapping")?;
    ensure!(
        !files.is_empty() && files.len() <= 2000,
        "Invalid snapshot scope"
    );
    ensure!(
        snapshot_id(repo_id, &m["revision"], &m["dirty"], &m["files"])? == snapshot,
        "Snapshot manifest fingerprint mismatch"
    );
    ensure!(
        workspace.path(&format!("{base}/Snapshot.md"))?.is_file(),
        "Incomplete snapshot"
    );
    Ok(m)
}
pub(crate) fn manifest(workspace: &Workspace, repo_id: &str, snapshot: &str) -> Result<Value> {
    let m = manifest_index(workspace, repo_id, snapshot)?;
    let base = format!("03_Systems/Snapshots/{snapshot}");
    let files = m["files"].as_object().context("Missing files")?;
    for (path, expected) in files {
        let data = bytes(&workspace.path(&format!("{base}/files/{path}"))?, 1_000_000)?;
        ensure!(
            expected.as_str() == Some(hash(&data).as_str()),
            "Snapshot file hash mismatch: {path}"
        );
    }
    Ok(m)
}
pub fn sync(records: &Records, id: &str) -> Result<Value> {
    records::identifier(id)?;
    let d = records.repository(id)?;
    let workspace = &records.workspace;
    let path = string(&d.metadata, "repo_path")?;
    let repo = if path == "." {
        workspace.root.clone()
    } else {
        input_path(workspace, &path)?
    };
    let wiki_path = d.metadata["wiki_path"].as_str().unwrap_or("openwiki");
    let wiki_root = scoped(&repo, wiki_path)?;
    ensure!(
        !wiki_root.try_exists()? || wiki_root.is_dir(),
        "The configured Wiki path exists and must be a directory"
    );
    let rules = rules(&repo, &d.metadata["excludes"])?;
    let mut roots = vec![wiki_path.to_owned()];
    if let Some(value) = d.metadata.get("code_roots").filter(|v| !v.is_null()) {
        for root in value.as_array().context("code_roots must be a list")? {
            roots.push(root.as_str().context("code_root must be a string")?.into());
        }
    }
    let mut candidates = BTreeSet::new();
    let mut missing = vec![];
    for root in roots {
        let base = scoped(&repo, &root)?;
        if !base.exists() {
            missing.push(root);
            continue;
        }
        for entry in walkdir::WalkDir::new(base)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.path()
                    .strip_prefix(&repo)
                    // Custom globs apply to individual file paths. A matching directory
                    // does not imply its descendants match (for example, src/?).
                    .is_ok_and(|r| !excluded(&r.to_string_lossy(), &[]))
            })
        {
            let entry = entry?;
            if !entry.file_type().is_dir() {
                candidates.insert(entry.path().to_owned());
            }
        }
    }
    let mut files = BTreeMap::new();
    let mut contents = BTreeMap::new();
    let mut skipped = vec![];
    let mut size = 0;
    for path in candidates {
        let rel = path
            .strip_prefix(&repo)?
            .to_str()
            .context("Source paths must be UTF-8")?
            .to_owned();
        if excluded(&rel, &rules) {
            continue;
        }
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            skipped.push(format!("{rel} (symlink)"));
            continue;
        }
        if !meta.is_file() || !CODE.contains(&extraction::extension(&path).as_str()) {
            continue;
        }
        if meta.len() > 1_000_000 {
            skipped.push(format!("{rel} (>1 MB)"));
            continue;
        }
        let data = bytes(&scoped(&repo, &rel)?, 1_000_000)?;
        if std::str::from_utf8(&data).is_err() {
            skipped.push(format!("{rel} (non-UTF8)"));
            continue;
        }
        size += data.len();
        ensure!(size <= 200_000_000, "Snapshot exceeds 200 MB; narrow scope");
        files.insert(rel.clone(), hash(&data));
        contents.insert(rel, data);
        ensure!(
            files.len() <= 2000,
            "Scope exceeds 2,000 files; narrow code_roots/excludes before syncing"
        );
    }
    ensure!(!files.is_empty(), "No eligible files in configured scope");
    let (revision, dirty) = match git_state(&repo) {
        Ok((r, d)) => (json!(r), json!(d)),
        Err(_) => (json!("unversioned"), Value::Null),
    };
    let id_snapshot = snapshot_id(id, &revision, &dirty, &json!(files))?;
    let base = format!("03_Systems/Snapshots/{id_snapshot}");
    let base_path = workspace.path(&base)?;
    if base_path.exists() {
        manifest(workspace, id, &id_snapshot)?;
    } else {
        fs::create_dir_all(base_path.parent().unwrap())?;
        fs::create_dir(&base_path)?; // Exclusive ownership: never modify an existing snapshot.
        let result = (|| -> Result<()> {
            for (path, data) in &contents {
                create(&workspace.path(&format!("{base}/files/{path}"))?, data)?;
            }
            let captured = records::timestamp();
            let m = json!({"snapshot_id":id_snapshot,"repo_id":id,"revision":revision,"dirty":dirty,"captured_at":captured,"files":files,"skipped":skipped,"missing_roots":missing,"openwiki_active_run":scoped(&repo, &format!("{wiki_path}/.run.json"))?.exists(),"claims_validation":"not_performed"});
            let pages = files
                .keys()
                .filter(|p| {
                    p.starts_with(&format!("{}/", wiki_path.trim_end_matches('/')))
                        && p.ends_with(".md")
                })
                .map(|p| format!("- {}", wiki(&format!("{base}/files/{p}"))))
                .collect::<Vec<_>>()
                .join("\n");
            let mut omitted = skipped.clone();
            omitted.extend(missing);
            if omitted.is_empty() {
                omitted.push("None listed".into());
            }
            let body = format!(
                "# Repository snapshot\n\nContent hashes are pinned. OpenWiki Claims files are preserved; this tool does not replace official Claims validation.\n\n{pages}\n\n## Excluded or missing content\n\n{}",
                omitted.join("\n")
            );
            create(&workspace.path(&format!("{base}/Snapshot.md"))?, note(json!({"id":id_snapshot,"type":"snapshot","title":"Repository snapshot","repo_id":id,"revision":revision,"dirty":dirty,"captured_at":captured}), &body)?.as_bytes())?;
            create(
                &workspace.path(&format!("{base}/manifest.json"))?,
                serde_json::to_vec_pretty(&m)?.as_slice(),
            )?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&base_path);
        }
        result?;
    }
    let mut meta = d.metadata.clone();
    meta["latest_snapshot"] = json!(id_snapshot);
    ensure!(
        hash(crate::profile::read_text(workspace, &d.path)?.as_bytes()) == d.hash,
        "Repository registration changed during synchronization; inspect the completed snapshot before retrying"
    );
    atomic_write(&workspace.path(&d.path)?, note(meta, &d.body)?.as_bytes())?;
    saved(workspace, &format!("{base}/Snapshot.md"))
}

pub(crate) fn capture_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split_terminator([
        '\n', '\u{000b}', '\u{000c}', '\u{001c}', '\u{001d}', '\u{001e}', '\u{0085}', '\u{2028}',
        '\u{2029}',
    ])
}

pub(crate) const MNEMONIC_PATTERN: &str = "^[A-Z0-9]+(-[A-Z0-9]+)*$";
pub(crate) const MNEMONIC_MAX: usize = 60;

pub(crate) fn mnemonic(raw: &str) -> Result<String, String> {
    if raw.len() > MNEMONIC_MAX
        || raw.starts_with("EVD-")
        || !regex::Regex::new(MNEMONIC_PATTERN).unwrap().is_match(raw)
    {
        return Err("Use a short uppercase mnemonic such as BOOK-PRINT-NEED, without EVD-".into());
    }
    Ok(raw.to_owned())
}

pub(crate) fn allocate_evidence(w: &Workspace, mnemonic: &str) -> Result<String> {
    let ids = w.document_ids_except(None)?;
    for n in 1..=u32::MAX {
        let id = if n == 1 {
            format!("EVD-{mnemonic}")
        } else {
            format!("EVD-{mnemonic}-{n:02}")
        };
        if !ids.contains(&id)
            && !w
                .path(&format!("01_Sources/Evidence/{id}.md"))?
                .try_exists()?
        {
            return Ok(id);
        }
    }
    bail!("Evidence ID space exhausted")
}

pub struct Evidence<'a> {
    pub id: &'a str,
    pub claim: &'a str,
    pub source: Option<&'a str>,
    pub locator: Option<&'a str>,
    pub repo: Option<&'a str>,
    pub path: Option<&'a str>,
    pub start: Option<usize>,
    pub end: Option<usize>,
}
pub fn evidence(records: &Records, input: Evidence<'_>) -> Result<Value> {
    records::identifier(input.id)?;
    ensure!(
        matches!(
            (
                input.source,
                input.locator,
                input.repo,
                input.path,
                input.start,
                input.end
            ),
            (Some(_), Some(_), None, None, None, None)
                | (None, None, Some(_), Some(_), Some(_), Some(_))
        ),
        "Provide either source and locator or repo, path, start and end"
    );
    ensure!(
        !input.claim.trim().is_empty(),
        "Evidence claim must be provided"
    );
    let workspace = &records.workspace;
    let catalog = Catalog::load(workspace)?;
    workspace.check_document_id(input.id, None)?;
    let target = format!("01_Sources/Evidence/{}.md", input.id);
    let target_path = workspace.path(&target)?;
    ensure!(
        !target_path.exists(),
        "Evidence ID exists; create a new record to retain history"
    );
    let mut meta = json!({"id":input.id,"type":"evidence","title":catalog.text("evidence_title")?,"workflow_status":"draft","language":catalog.language,"created_at":records::timestamp()});
    let excerpt = if let Some(source) = input.source {
        if source.starts_with("01_Sources/Assets/") {
            let mut matches = records
                .active
                .iter()
                .filter(|d| d.kind == "source" && d.metadata["asset"] == source);
            let id = matches
                .next()
                .and_then(|d| d.id.as_deref())
                .filter(|id| id.starts_with("SRC-") && records::identifier(id).is_ok());
            if let Some(id) = id
                && matches.next().is_none()
            {
                bail!(
                    "--source requires a source note ID, not an asset path. Inspect {id} and retry with --source {id} if intended."
                );
            }
            bail!(
                "--source requires a unique SRC-… note ID, not an asset path. Inspect the source inventory first."
            );
        }
        let d = records.by_id(source)?;
        ensure!(d.kind == "source", "Material evidence needs a source ID");
        let locator = input
            .locator
            .filter(|s| !s.trim().is_empty())
            .context("Material evidence needs a page/slide/text locator")?;
        let asset = string(&d.metadata, "asset")?;
        ensure!(
            asset.starts_with("01_Sources/Assets/"),
            "Source asset outside Assets"
        );
        ensure!(
            d.metadata["sha256"] == hash(&bytes(&workspace.path(&asset)?, 50_000_000)?),
            "Source asset hash mismatch"
        );
        meta.as_object_mut().unwrap().extend(json!({"source":records::link(d),"source_id":source,"source_sha256":d.metadata["sha256"],"locator":locator,"assertion_type":"reported_need"}).as_object().unwrap().clone());
        catalog.text("excerpt_missing")?
    } else {
        let repo = input
            .repo
            .context("Repository or material source is required")?;
        records::identifier(repo)?;
        let d = records.repository(repo)?;
        let snapshot = d.metadata["latest_snapshot"]
            .as_str()
            .context("Sync repository before capturing evidence")?;
        let m = manifest(workspace, repo, snapshot)?;
        let path = input.path.context("Evidence needs a captured file path")?;
        ensure!(
            m["files"].get(path).is_some(),
            "Requested file is outside the captured scope"
        );
        let data = bytes(
            &workspace.path(&format!("03_Systems/Snapshots/{snapshot}/files/{path}"))?,
            1_000_000,
        )?;
        let text = std::str::from_utf8(&data)?
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        let lines = capture_lines(&text).collect::<Vec<_>>();
        let (start, end) = (
            input.start.context("start is required")?,
            input.end.context("end is required")?,
        );
        ensure!(
            1 <= start && start <= end && end <= lines.len(),
            "Line range must exist in the captured file"
        );
        let excerpt = (start..=end)
            .map(|n| format!("{n}: {}", lines[n - 1]))
            .collect::<Vec<_>>()
            .join("\n");
        let wiki_path = d.metadata["wiki_path"]
            .as_str()
            .context("wiki_path is required")?;
        meta.as_object_mut().unwrap().extend(json!({"repo_id":repo,"snapshot_id":snapshot,"source_path":path,"source_sha256":m["files"][path],"revision":m["revision"],"dirty":m["dirty"],"locator":format!("L{start}-L{end}"),"assertion_type":if path.starts_with(&format!("{}/", wiki_path.trim_end_matches('/'))) { "documented_behavior" } else { "observed_implementation" },"snapshot":wiki(&format!("03_Systems/Snapshots/{snapshot}/Snapshot.md"))}).as_object().unwrap().clone());
        // Use a longer fence if an excerpt itself contains a fence.
        let fence = "`".repeat(
            excerpt
                .split(|c| c != '`')
                .map(str::len)
                .max()
                .unwrap_or(0)
                .max(2)
                + 1,
        );
        format!("{fence}text\n{excerpt}\n{fence}")
    };
    let body = format!(
        "# {}\n\n{}\n\n## {}\n\n{}\n\n## {}\n\n{excerpt}\n",
        catalog.text("evidence_title")?,
        input.claim,
        catalog.text("review")?,
        catalog.text("evidence_review")?,
        catalog.text("excerpt")?
    );
    create(&target_path, note(meta, &body)?.as_bytes())?;
    let mut receipt = saved(workspace, &target)?;
    receipt["id"] = json!(input.id);
    receipt["locator"] = json!({"path":target,"sha256":receipt["report"]["sha256"]});
    Ok(receipt)
}

#[cfg(test)]
mod provenance_tests {
    use super::*;
    #[test]
    fn only_original_rows_have_coordinates() {
        let placeholder = "(No text extracted; inspect the original page.)";
        let (note, spans) = render_extraction(&[
            ("A".into(), "# Extracted source text\nnext\n".into()),
            ("B".into(), "".into()),
            ("C".into(), placeholder.into()),
        ]);
        let rows: Vec<_> = note.lines().collect();
        assert_eq!(rows[0], rows[6]);
        assert_eq!(rows[12], rows[16]);
        assert_eq!(spans, [[7, 8], [17, 17]]);
    }
}
