//! Operator-only recovery. Private runtime configuration is outside the archived scope.
use crate::retention::archive as retained;
use crate::storage::{check_database, snapshot_database};
use crate::vault_paths::Category;
use crate::workspace::{Workspace, WorkspaceLock, hash};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions as FileOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const FORMAT: &str = "pm-vault-backup-v1";
const RETENTION_FORMAT: &str = "pm-vault-backup-v2";
const SCOPE: &str = "project-knowledge-v1";
const MANIFEST: &str = "manifest.json";
const RUNTIME: &str = ".pm-agent/runtime.sqlite3";
const MAX_FILES: usize = 20_000;
const MAX_FILE: u64 = 50 * 1024 * 1024;
const MAX_TOTAL: u64 = 1024 * 1024 * 1024;
const MAX_MANIFEST: u64 = 8 * 1024 * 1024;
const REQUIRED: &[&str] = &["00_Governance/Project.md", "00_Governance/Settings.md"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: String,
    pub scope: String,
    pub app_version: String,
    pub created_at: String,
    pub includes_sessions: bool,
    pub files: Vec<Entry>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub path: PathBuf,
    pub files: usize,
    pub bytes: u64,
    pub includes_sessions: bool,
    pub format: String,
    pub manifest_sha256: String,
}
fn cancelled(cancel: &CancellationToken) -> Result<()> {
    ensure!(
        !cancel.is_cancelled(),
        msg!(backup.recovery_operation_cancelled_before_publication)
    );
    Ok(())
}

fn private(path: &Path, directory: bool) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            path,
            fs::Permissions::from_mode(if directory { 0o700 } else { 0o600 }),
        )?;
    }
    Ok(())
}
fn safe_path(path: &str) -> Result<()> {
    ensure!(
        !path.is_empty() && path.len() <= 4096,
        msg!(backup.invalid_backup_path_length)
    );
    ensure!(
        !path.contains(['\\', ':'])
            && !path.chars().any(char::is_control)
            && path
                .split('/')
                .all(|c| !c.is_empty() && c != "." && c != ".."),
        format!(msg!(fmt backup.unsafe_backup_path), path = path)
    );
    Ok(())
}
fn inventory(workspace: &Workspace, sessions: bool) -> Result<Vec<String>> {
    let mut paths = vec![];
    for entry in WalkDir::new(&workspace.root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            let Ok(path) = e.path().strip_prefix(&workspace.root) else {
                return false;
            };
            let Some(path) = path.to_str() else {
                return true;
            };
            let category = Category::of(Path::new(path));
            category.in_project_backup() || category == Category::Parent
        })
    {
        let entry = entry?;
        if entry.depth() == 0 {
            continue;
        }
        let path = entry
            .path()
            .strip_prefix(&workspace.root)?
            .to_str()
            .context(msg!(backup.backup_requires_utf_paths))?;
        safe_path(path)?;
        ensure!(
            !entry.file_type().is_symlink(),
            format!(msg!(fmt backup.backup_cannot_include_symlinks), path = path)
        );
        if entry.file_type().is_dir() {
            continue;
        }
        ensure!(
            entry.file_type().is_file(),
            format!(msg!(fmt backup.backup_requires_regular_files), path = path)
        );
        if Category::of(Path::new(path)).in_project_backup() {
            paths.push(path.to_string());
        }
        ensure!(
            paths.len() <= MAX_FILES,
            msg!(backup.backup_exceeds_the_file_count_limit)
        );
    }
    if sessions {
        paths.extend(retained::private_files(workspace)?);
    }
    paths.sort();
    ensure!(
        REQUIRED.iter().all(|p| paths.iter().any(|v| v == p)),
        msg!(backup.backup_requires_project_md_and_settings)
    );
    Ok(paths)
}
fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        format!(msg!(fmt backup.expected_a_regular_file), path.display())
    );
    ensure!(
        meta.len() <= limit,
        format!(
            msg!(fmt backup.backup_file_exceeds_its_size_limit),
            path.display()
        )
    );
    let mut bytes = vec![];
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        msg!(backup.backup_file_grew_beyond_its_size)
    );
    Ok(bytes)
}
fn private_record(path: &str) -> bool {
    path == RUNTIME || retained::private_path(path)
}

fn report(path: PathBuf, manifest: &Manifest, sessions: bool) -> Report {
    Report {
        path,
        files: manifest
            .files
            .iter()
            .filter(|e| sessions || !private_record(&e.path))
            .count(),
        bytes: manifest
            .files
            .iter()
            .filter(|e| sessions || !private_record(&e.path))
            .map(|e| e.bytes)
            .sum(),
        includes_sessions: sessions,
        format: manifest.format.clone(),
        manifest_sha256: hash(
            &serde_json::to_vec(manifest).expect("Manifest contains serializable scalar fields"),
        ),
    }
}
/// Create a new archive outside the Vault. Close TUI/Chat first; other PM Agent writers are locked out.
pub fn create(workspace: &Workspace, output: &Path, include_sessions: bool) -> Result<Report> {
    let lock = WorkspaceLock::acquire(workspace)?;
    create_locked(
        workspace,
        output,
        include_sessions,
        &lock,
        &CancellationToken::new(),
    )
}
pub(crate) fn create_locked(
    workspace: &Workspace,
    output: &Path,
    include_sessions: bool,
    lock: &WorkspaceLock,
    cancel: &CancellationToken,
) -> Result<Report> {
    lock.verify(workspace)?;
    crate::scenarios::require_no_pending_apply(workspace)?;
    cancelled(cancel)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    ensure!(
        !parent.starts_with(&workspace.root),
        msg!(backup.store_backups_outside_the_source_vault)
    );
    let output = parent.join(
        output
            .file_name()
            .context(msg!(backup.backup_output_needs_a_filename))?,
    );
    ensure!(
        !output.try_exists()? && fs::symlink_metadata(&output).is_err(),
        msg!(backup.backup_output_already_exists)
    );
    let paths = inventory(workspace, include_sessions)?;
    let temporary = NamedTempFile::new_in(&parent)?;
    private(temporary.path(), false)?;
    let mut zip = ZipWriter::new(temporary.reopen()?);
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o600);
    let mut manifest = Manifest {
        format: if paths.iter().any(|p| retained::private_path(p)) {
            RETENTION_FORMAT
        } else {
            FORMAT
        }
        .into(),
        scope: SCOPE.into(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        created_at: chrono::Utc::now().to_rfc3339(),
        includes_sessions: include_sessions,
        files: vec![],
    };
    let mut total = 0;
    let mut append = |path: &str, bytes: &[u8]| -> Result<()> {
        total += bytes.len() as u64;
        ensure!(
            bytes.len() as u64 <= MAX_FILE && total <= MAX_TOTAL,
            msg!(backup.backup_exceeds_its_byte_limit)
        );
        ensure!(
            manifest.files.len() < MAX_FILES,
            msg!(backup.backup_exceeds_the_file_count_limit)
        );
        zip.start_file(format!("vault/{path}"), options)?;
        zip.write_all(bytes)?;
        manifest.files.push(Entry {
            path: path.into(),
            bytes: bytes.len() as u64,
            sha256: hash(bytes),
        });
        Ok(())
    };
    for path in &paths {
        cancelled(cancel)?;
        append(path, &read_file(&workspace.path(path)?, MAX_FILE)?)?;
    }
    if include_sessions {
        for suffix in ["-wal", "-shm", "-journal"] {
            workspace.path(&format!("{RUNTIME}{suffix}"))?;
        }
        let snapshot = tempfile::tempdir_in(&parent)?;
        let db = snapshot.path().join("runtime.sqlite3");
        snapshot_database(&workspace.path(RUNTIME)?, &db, Some(MAX_FILE), cancel)?;
        append(RUNTIME, &read_file(&db, MAX_FILE)?)?;
    }
    let data = serde_json::to_vec_pretty(&manifest)?;
    ensure!(
        data.len() as u64 <= MAX_MANIFEST,
        msg!(backup.backup_manifest_exceeds_its_size_limit)
    );
    zip.start_file(MANIFEST, options)?;
    zip.write_all(&data)?;
    zip.finish()?.sync_all()?;
    // External editors do not honor the process lock. Detect changed bytes and inventory before publishing.
    ensure!(
        paths == inventory(workspace, include_sessions)?,
        msg!(backup.project_files_changed_during_backup_retry)
    );
    for entry in manifest.files.iter().filter(|e| e.path != RUNTIME) {
        cancelled(cancel)?;
        ensure!(
            hash(&read_file(&workspace.path(&entry.path)?, MAX_FILE)?) == entry.sha256,
            format!(
                msg!(fmt backup.project_file_changed_during_backup),
                entry.path
            )
        );
    }
    check_cancellable(temporary.path(), cancel)?;
    cancelled(cancel)?;
    temporary
        .persist_noclobber(&output)
        .context(msg!(backup.cannot_publish_backup_without_overwriting_an))?;
    Ok(report(output, &manifest, include_sessions))
}

fn archive(path: &Path) -> Result<ZipArchive<File>> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        msg!(backup.backup_must_be_a_regular_archive)
    );
    ensure!(
        meta.len() <= MAX_TOTAL + MAX_MANIFEST + 32 * 1024 * 1024,
        msg!(backup.backup_archive_exceeds_its_size_limit)
    );
    // Our bounded format needs neither ZIP64 nor multipart archives/comments. Inspect the
    // fixed trailer before the ZIP reader allocates its directory (which deduplicates names).
    let mut file = File::open(path)?;
    ensure!(meta.len() >= 22, msg!(backup.truncated_backup_archive));
    file.seek(SeekFrom::End(-22))?;
    let mut trailer = [0u8; 22];
    file.read_exact(&mut trailer)?;
    ensure!(
        &trailer[..4] == b"PK\x05\x06" && trailer[4..8] == [0; 4] && trailer[20..22] == [0; 2],
        msg!(backup.unsupported_backup_zip_trailer)
    );
    let count = u16::from_le_bytes(trailer[10..12].try_into()?) as usize;
    ensure!(
        trailer[8..10] == trailer[10..12] && count <= MAX_FILES + 1,
        msg!(backup.invalid_backup_entry_count)
    );
    let size = u32::from_le_bytes(trailer[12..16].try_into()?) as u64;
    let start = u32::from_le_bytes(trailer[16..20].try_into()?) as u64;
    ensure!(
        size <= 16 * 1024 * 1024 && start + size == meta.len() - 22,
        msg!(backup.invalid_or_oversized_backup_directory)
    );
    file.rewind()?;
    let zip = ZipArchive::new(file)?;
    ensure!(
        zip.len() == count && zip.offset() == 0,
        msg!(backup.duplicate_entries_or_unsupported_archive_prefix)
    );
    Ok(zip)
}
fn read_entry(zip: &mut ZipArchive<File>, name: &str, limit: u64) -> Result<Vec<u8>> {
    let file = zip.by_name(name)?;
    ensure!(
        file.is_file() && !file.encrypted(),
        format!(msg!(fmt backup.unsupported_backup_entry), name = name)
    );
    if let Some(mode) = file.unix_mode() {
        ensure!(
            mode & 0o170000 == 0 || mode & 0o170000 == 0o100000,
            format!(msg!(fmt backup.backup_entry_is_not_a_regular), name = name)
        );
    }
    ensure!(
        file.size() <= limit,
        format!(
            msg!(fmt backup.backup_entry_exceeds_its_declared_limit),
            name = name
        )
    );
    let mut bytes = vec![];
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        format!(
            msg!(fmt backup.backup_entry_expands_beyond_its_limit),
            name = name
        )
    );
    Ok(bytes)
}
fn manifest(zip: &mut ZipArchive<File>) -> Result<Manifest> {
    let mut names = BTreeSet::new();
    let mut folded = BTreeSet::new();
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        let name =
            std::str::from_utf8(entry.name_raw()).context(msg!(backup.backup_paths_must_be_utf))?;
        safe_path(name)?;
        ensure!(
            names.insert(name.to_string()) && folded.insert(name.to_lowercase()),
            format!(
                msg!(fmt backup.duplicate_or_case_colliding_backup_path),
                name = name
            )
        );
    }
    let manifest: Manifest = serde_json::from_slice(&read_entry(zip, MANIFEST, MAX_MANIFEST)?)?;
    ensure!(
        (manifest.format == FORMAT || manifest.format == RETENTION_FORMAT)
            && manifest.scope == SCOPE,
        msg!(backup.unsupported_backup_format_or_scope_no)
    );
    ensure!(
        !manifest.app_version.is_empty() && manifest.app_version.len() < 100,
        msg!(backup.missing_or_invalid_backup_application_version)
    );
    chrono::DateTime::parse_from_rfc3339(&manifest.created_at)
        .context(msg!(backup.invalid_backup_creation_time))?;
    let mut expected = BTreeSet::from([MANIFEST.to_string()]);
    let mut total = 0u64;
    for entry in &manifest.files {
        safe_path(&entry.path)?;
        ensure!(
            Category::of(Path::new(&entry.path)).in_project_backup()
                || (manifest.includes_sessions
                    && (entry.path == RUNTIME
                        || manifest.format == RETENTION_FORMAT
                            && retained::private_path(&entry.path))),
            format!(
                msg!(fmt backup.path_is_outside_the_backup_scope),
                entry.path
            )
        );
        ensure!(
            expected.insert(format!("vault/{}", entry.path)),
            msg!(backup.duplicate_manifest_entry)
        );
        ensure!(
            entry.bytes <= MAX_FILE,
            msg!(backup.backup_file_exceeds_the_mib_limit)
        );
        total = total
            .checked_add(entry.bytes)
            .context(msg!(backup.backup_size_overflow))?;
        ensure!(
            total <= MAX_TOTAL,
            msg!(backup.backup_exceeds_the_gib_total_limit)
        );
        ensure!(
            entry.sha256.len() == 64
                && entry
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            msg!(backup.invalid_backup_sha)
        );
    }
    ensure!(
        names == expected,
        msg!(backup.backup_contains_missing_or_unexpected_entries)
    );
    ensure!(
        REQUIRED
            .iter()
            .all(|p| expected.contains(&format!("vault/{p}"))),
        msg!(backup.backup_is_missing_project_md_or)
    );
    ensure!(
        manifest.includes_sessions == expected.contains(&format!("vault/{RUNTIME}")),
        msg!(backup.runtime_inclusion_does_not_match_the)
    );
    Ok(manifest)
}
fn verify(
    zip: &mut ZipArchive<File>,
    manifest: &Manifest,
    destination: Option<(&Path, bool)>,
    cancel: &CancellationToken,
) -> Result<()> {
    for entry in &manifest.files {
        cancelled(cancel)?;
        let bytes = read_entry(zip, &format!("vault/{}", entry.path), entry.bytes)?;
        ensure!(
            bytes.len() as u64 == entry.bytes && hash(&bytes) == entry.sha256,
            format!(msg!(fmt backup.backup_integrity_mismatch), entry.path)
        );
        if retained::private_path(&entry.path) {
            retained::verify(&entry.path, &bytes, true)?;
        } else if entry
            .path
            .starts_with(&format!("{}/", crate::vault_paths::RUN_ARCHIVE))
        {
            retained::verify(&entry.path, &bytes, false)?;
        }
        if let Some((root, sessions)) = destination {
            if private_record(&entry.path) && !sessions {
                continue;
            }
            let path = root.join(&entry.path);
            let parent = path.parent().context(msg!(backup.missing_restore_parent))?;
            fs::create_dir_all(parent)?;
            for ancestor in parent.ancestors().take_while(|p| p.starts_with(root)) {
                private(ancestor, true)?;
            }
            let mut file = FileOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            private(&path, false)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
    }
    Ok(())
}
/// Read-only archive integrity verification; no Vault, config, model, or database writer is opened.
pub fn check(path: &Path) -> Result<Report> {
    check_cancellable(path, &CancellationToken::new())
}
pub(crate) fn check_cancellable(path: &Path, cancel: &CancellationToken) -> Result<Report> {
    cancelled(cancel)?;
    let mut zip = archive(path)?;
    let manifest = manifest(&mut zip)?;
    verify(&mut zip, &manifest, None, cancel)?;
    cancelled(cancel)?;
    Ok(report(
        path.to_path_buf(),
        &manifest,
        manifest.includes_sessions,
    ))
}
/// Restore into a unique, private child of an existing parent. Failed staging is discarded.
pub fn restore(path: &Path, parent: &Path, include_sessions: bool) -> Result<Report> {
    restore_cancellable(
        path,
        parent,
        include_sessions,
        None,
        &CancellationToken::new(),
    )
}
pub(crate) fn restore_cancellable(
    path: &Path,
    parent: &Path,
    include_sessions: bool,
    expected_manifest: Option<&str>,
    cancel: &CancellationToken,
) -> Result<Report> {
    cancelled(cancel)?;
    let parent = parent
        .canonicalize()
        .context(msg!(backup.restore_parent_must_already_exist))?;
    ensure!(
        parent.is_dir(),
        msg!(backup.restore_parent_must_be_a_directory)
    );
    ensure!(
        !parent
            .ancestors()
            .any(|p| p.join("00_Governance/Project.md").is_file()),
        msg!(backup.restore_outside_existing_project_vaults)
    );
    let mut zip = archive(path)?;
    let manifest = manifest(&mut zip)?;
    if let Some(expected) = expected_manifest {
        ensure!(
            report(path.into(), &manifest, manifest.includes_sessions).manifest_sha256 == expected,
            msg!(backup.backup_changed_after_review_check_it)
        );
    }
    ensure!(
        !include_sessions || manifest.includes_sessions,
        msg!(backup.this_backup_does_not_contain_sessions)
    );
    let staging = tempfile::Builder::new()
        .prefix("pm-restored-")
        .tempdir_in(&parent)?;
    private(staging.path(), true)?;
    verify(
        &mut zip,
        &manifest,
        Some((staging.path(), include_sessions)),
        cancel,
    )?;
    Workspace::open(staging.path())?;
    if include_sessions {
        check_database(&staging.path().join(RUNTIME))?;
    }
    cancelled(cancel)?;
    let path = staging.keep();
    Ok(report(path, &manifest, include_sessions))
}
