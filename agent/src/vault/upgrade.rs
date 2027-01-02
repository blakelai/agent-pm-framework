mod content;
use super::{
    access::Access,
    acl,
    starter::{self, ASSETS, MARKER, MAX_ASSET, Release},
};
use crate::workspace::{Workspace, WorkspaceLock, atomic_create_with, atomic_write_with, hash};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead, ErrorKind, IsTerminal, Read, Write},
    path::Path,
};
use uuid::Uuid;

const PENDING: &str = ".pm-agent/vault-upgrade.json";
const MAX_JOURNAL: u64 = 64 * 1024 * 1024;
const JOURNAL_FORMAT: u32 = 3;

pub(crate) fn require_no_pending(workspace: &Workspace) -> Result<()> {
    ensure!(
        !workspace.path(PENDING)?.try_exists()?,
        msg!(upgrade.interrupted_vault_upgrade_run_vault_recover)
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Add,
    Update,
    Remove,
    Preserve,
    Conflict,
    Unchanged,
}

impl Action {
    fn writes(self) -> bool {
        matches!(self, Self::Add | Self::Update | Self::Remove)
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct Entry {
    #[serde(skip)]
    conflict_draft: Option<content::ConflictDraft>,
    #[serde(skip)]
    staged: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<String>,
    path: String,
    action: Action,
    current_sha256: Option<String>,
    current_access: Option<Access>,
    upstream_sha256: Option<String>,
    target_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Plan {
    reset_managed: bool,
    vault: std::path::PathBuf,
    source_version: Option<String>,
    target_version: String,
    target_content_sha256: Option<String>,
    current_inventory: bool,
    marker_sha256: Option<String>,
    marker_access: Option<Access>,
    legacy_candidates: Vec<String>,
    matching_legacy_files: usize,
    files: Vec<Entry>,
    acl_blockers: BTreeMap<String, String>,
}

#[derive(Serialize)]
pub(super) struct Preview {
    #[serde(flatten)]
    plan: Plan,
    plan_sha256: String,
    can_apply: bool,
}

struct Loaded {
    reset_managed: bool,
    target: Release,
    marker: Option<Snapshot>,
    base: Option<Release>,
    legacy: Vec<Release>,
}

// Unreleased PR inventories, never advertised as released baselines.
// Require the digest of the entire inventory as well as the declared digest.
// Missing merge bytes leave a local conflict for normal explicit review.
fn known_preview(release: &Release) -> bool {
    release.format == 2
        && release.version == "0.2.10"
        && matches!(
            release.content_sha256.as_deref(),
            Some(
                "6f667b4a48792d0027621dd06f4e93c65fad8f20a52e6851559549dd18e99cd8"
                    | "a339749168da0f4662ed57c0adb8612e5068f4bf5e10cff3f78f8dcf5f78ea60"
                    | "6fec40d1d82b9f20eb36beca2d1119cd416075bd707bc068a202d6430d998d70"
                    | "608fc5a1df0d13248aaeb7fd241b7cea6624c075189a0d4aa657bd1e004f162a"
                    | "309a18c5a82a7b34ff015faf9664b4c3751e7fb275f571e78472b035e49b775b"
                    | "970dee06d25e157eec05abb7e73333032c6848d3f96c4fd3518e137521463640"
                    | "1f5a615f9c81f9a2cf7e75cce9833ed958b0e168b3ce054b70ffb015c5c262c7"
                    | "04cac954a3ffcb8163489d74a831b3c8e9368c25e0743d4ece7df906626865d2"
            )
        )
        && release.content_sha256.as_ref() == Some(&Release::digest(&release.managed))
}

impl Loaded {
    fn from_vault(workspace: &Workspace) -> Result<Self> {
        Self::load(workspace, false)
    }
    fn load(workspace: &Workspace, reset_managed: bool) -> Result<Self> {
        let target = Release::bundled();
        let marker = read(workspace, MARKER, MAX_ASSET)?;
        let (base, legacy) = match &marker {
            Some(marker) => {
                let release: Release = serde_json::from_slice(&marker.bytes)
                    .context(msg!(upgrade.invalid_vault_version_marker))?;
                if reset_managed {
                    content::reset_source(&release, &target)?;
                } else {
                    ensure!(
                        release == target
                            || known_preview(&release)
                            || starter::releases()?.contains(&release),
                        format!(
                            msg!(fmt upgrade.unsupported_vault_framework_version_inspect_vault),
                            release.version
                        )
                    );
                }
                (Some(release), Vec::new())
            }
            None => (None, starter::legacy()),
        };
        Ok(Self {
            reset_managed,
            target,
            marker,
            base,
            legacy,
        })
    }

    fn tracked_paths(&self) -> BTreeSet<&str> {
        if self.reset_managed {
            return self.target.managed.keys().map(String::as_str).collect();
        }
        self.target
            .managed
            .keys()
            .chain(
                self.base
                    .iter()
                    .chain(&self.legacy)
                    .flat_map(|release| release.managed.keys()),
            )
            .map(String::as_str)
            .filter(|path| {
                !ASSETS
                    .iter()
                    .any(|asset| asset.path == *path && !asset.managed)
            })
            .collect()
    }
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
struct Snapshot {
    bytes: Vec<u8>,
    access: Access,
}

fn read(workspace: &Workspace, relative: &str, limit: u64) -> Result<Option<Snapshot>> {
    let path = workspace.path(relative)?;
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!(msg!(fmt upgrade.cannot_inspect), relative = relative));
        }
    };
    ensure!(
        metadata.is_file() && metadata.len() <= limit,
        format!(
            msg!(fmt upgrade.expected_a_bounded_regular_file_at),
            relative = relative
        )
    );
    let mut bytes = Vec::new();
    let file = fs::File::open(&path)?;
    let access = Access::capture(&file.metadata()?);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        format!(
            msg!(fmt upgrade.file_grew_while_reading),
            relative = relative
        )
    );
    Ok(Some(Snapshot { bytes, access }))
}

fn digest(snapshot: Option<&Snapshot>) -> Option<String> {
    snapshot.map(|file| hash(&file.bytes))
}

fn access(snapshot: Option<&Snapshot>) -> Option<Access> {
    snapshot.map(|file| file.access)
}

fn matches(snapshot: Option<&Snapshot>, sha256: Option<&str>, permissions: Option<Access>) -> bool {
    digest(snapshot).as_deref() == sha256
        && permissions.is_none_or(|permissions| access(snapshot) == Some(permissions))
}

fn action(current: Option<&str>, target: Option<&str>) -> Action {
    match (current, target) {
        (None, Some(_)) => Action::Add,
        (Some(_), None) => Action::Remove,
        (Some(_), Some(_)) => Action::Update,
        (None, None) => Action::Unchanged,
    }
}

fn classify(
    current: Option<&str>,
    target: Option<&str>,
    base: Option<Option<&str>>,
    legacy: &[Option<&str>],
) -> (Action, Option<&'static str>) {
    if current == target {
        return (Action::Unchanged, None);
    }
    if let Some(base) = base {
        if base == current {
            return (action(current, target), None);
        }
        if base == target {
            return (Action::Preserve, Some("upstream_unchanged"));
        }
    } else if (current.is_some() && legacy.contains(&current))
        || (current.is_none() && legacy.iter().all(Option::is_none))
    {
        return (action(current, target), None);
    }
    (Action::Conflict, Some("local_content_needs_review"))
}

fn review(workspace: &Workspace, loaded: &Loaded, keep: &[String]) -> Result<Preview> {
    review_with_blobs(workspace, loaded, keep, &super::history::blobs()?)
}

fn review_with_blobs(
    workspace: &Workspace,
    loaded: &Loaded,
    keep: &[String],
    blobs: &BTreeMap<String, &[u8]>,
) -> Result<Preview> {
    let verified_base = match loaded.base.as_ref() {
        Some(base) if base.format == 1 => super::history::verified()?
            .iter()
            .any(|entry| entry.release.managed == base.managed),
        Some(base) => base.format == 2,
        None => false,
    };
    let mut kept: BTreeSet<_> = keep.iter().map(String::as_str).collect();
    ensure!(
        kept.len() == keep.len(),
        msg!(upgrade.specify_each_keep_path_once)
    );
    let mut legacy_candidates: BTreeSet<_> = loaded
        .legacy
        .iter()
        .map(|release| release.version.as_str())
        .collect();
    let mut matching_legacy_files = 0;
    let mut observed = BTreeMap::new();
    for path in loaded.tracked_paths() {
        let snapshot = read(workspace, path, MAX_ASSET)?;
        let current = digest(snapshot.as_ref());
        if let Some(current) = &current {
            let matches: BTreeSet<_> = loaded
                .legacy
                .iter()
                .filter(|release| release.managed.get(path) == Some(current))
                .map(|release| release.version.as_str())
                .collect();
            if !matches.is_empty() {
                matching_legacy_files += 1;
                legacy_candidates.retain(|version| matches.contains(version));
            }
        }
        observed.insert(path, (current, access(snapshot.as_ref())));
    }
    let mut files = Vec::new();
    for (path, (current, current_access)) in observed {
        let target = loaded.target.managed.get(path);
        let base = loaded
            .base
            .as_ref()
            .map(|release| release.managed.get(path).map(String::as_str));
        let legacy: Vec<_> = loaded
            .legacy
            .iter()
            .filter(|release| {
                current.is_some()
                    || legacy_candidates.is_empty()
                    || legacy_candidates.contains(release.version.as_str())
            })
            .map(|release| release.managed.get(path).map(String::as_str))
            .collect();
        let (mut disposition, mut reason) = classify(
            current.as_deref(),
            target.map(String::as_str),
            base,
            &legacy,
        );
        let snapshot = if current.as_ref() != target && current.is_some() {
            let snapshot = read(workspace, path, MAX_ASSET)?;
            ensure!(
                matches(snapshot.as_ref(), current.as_deref(), current_access),
                format!(msg!(fmt upgrade.file_changed_during_review), path = path)
            );
            snapshot
        } else {
            None
        };
        let local = snapshot.as_ref().map(|s| s.bytes.as_slice());
        let upstream = target
            .map(|sha| {
                blobs
                    .get(sha)
                    .copied()
                    .context(msg!(upgrade.missing_upstream_bytes))
            })
            .transpose()?;
        if base.is_none() && target.is_none() && !legacy.contains(&current.as_deref()) {
            disposition = Action::Preserve;
            reason = Some("unverified_removed_path");
        }
        let mut staged = None;
        let mut conflict_draft = None;
        if loaded.reset_managed {
            disposition = if current.as_ref() == target {
                Action::Unchanged
            } else {
                action(current.as_deref(), target.map(String::as_str))
            };
            reason = Some("explicit_managed_reset");
        } else if disposition == Action::Conflict
            && verified_base
            && let (Some(old), Some(local), Some(new)) =
                (base.flatten().and_then(|h| blobs.get(h)), local, upstream)
            && [*old, local, new]
                .iter()
                .all(|b| !b.contains(&0) && std::str::from_utf8(b).is_ok())
        {
            match diffy::merge_bytes(old, local, new) {
                Ok(bytes) if bytes.len() <= MAX_ASSET as usize => {
                    disposition = if bytes == local {
                        Action::Preserve
                    } else {
                        Action::Update
                    };
                    reason = Some("three_way_merge");
                    staged = Some(bytes);
                }
                Err(_) => conflict_draft = Some(content::conflict_draft(old, local, new)?),
                _ => {}
            }
        }
        let candidate = staged.as_deref().or(upstream);

        if kept.remove(path) {
            ensure!(
                disposition == Action::Conflict || disposition.writes(),
                format!(
                    msg!(fmt upgrade.keep_requires_a_proposed_change),
                    path = path
                )
            );
            disposition = Action::Preserve;
            reason = Some("operator_keep");
        }
        let diff = (disposition.writes() || disposition == Action::Conflict)
            .then(|| content::diff(local, candidate));
        let target_sha256 = if disposition == Action::Preserve {
            current.clone()
        } else {
            candidate.map(hash)
        };
        files.push(Entry {
            conflict_draft,
            path: path.into(),
            action: disposition,
            current_sha256: current,
            current_access,
            staged,
            upstream_sha256: target.cloned(),
            diff,
            target_sha256,
            reason: reason.map(str::to_owned),
        });
    }
    ensure!(
        kept.is_empty(),
        format!(msg!(fmt upgrade.unknown_keep_paths), kept = kept)
    );
    let plan = Plan {
        reset_managed: loaded.reset_managed,
        vault: workspace.root.clone(),
        source_version: loaded.base.as_ref().map(|release| release.version.clone()),
        target_version: loaded.target.version.clone(),
        target_content_sha256: loaded.target.content_sha256.clone(),
        current_inventory: loaded.base.as_ref() == Some(&loaded.target),
        marker_sha256: digest(loaded.marker.as_ref()),
        marker_access: access(loaded.marker.as_ref()),
        legacy_candidates: if matching_legacy_files != 0 {
            legacy_candidates.into_iter().map(str::to_owned).collect()
        } else {
            Vec::new()
        },
        matching_legacy_files,
        files,
        acl_blockers: BTreeMap::new(),
    };
    preview_plan(workspace, plan)
}

fn preview_plan(workspace: &Workspace, mut plan: Plan) -> Result<Preview> {
    plan.acl_blockers.clear();
    for entry in plan.files.iter().filter(|entry| entry.action.writes()) {
        let path = workspace.path(&entry.path)?;
        if let Err(error) = acl::verify_change(&path, entry.target_sha256.is_some()) {
            plan.acl_blockers
                .insert(entry.path.clone(), format!("{error:#}"));
        }
    }
    if !plan.current_inventory {
        for relative in [MARKER, PENDING] {
            if let Err(error) = acl::verify_change(&workspace.path(relative)?, true) {
                plan.acl_blockers
                    .insert(relative.into(), format!("{error:#}"));
            }
        }
        let state = workspace.path(".pm-agent")?;
        if let Err(error) = acl::verify_existing(&state) {
            plan.acl_blockers
                .insert(".pm-agent".into(), format!("{error:#}"));
        }
    }
    let can_apply =
        (plan.reset_managed || plan.source_version.is_some() || plan.matching_legacy_files > 0)
            && plan.acl_blockers.is_empty()
            && plan
                .files
                .iter()
                .all(|file| file.action != Action::Conflict);
    Ok(Preview {
        plan_sha256: hash(&serde_json::to_vec(&plan)?),
        plan,
        can_apply,
    })
}

#[cfg(test)]
pub(super) fn preview(workspace: &Workspace, keep: &[String]) -> Result<Preview> {
    preview_mode(workspace, keep, false)
}
pub(super) fn preview_mode(workspace: &Workspace, keep: &[String], reset: bool) -> Result<Preview> {
    require_no_pending(workspace)?;
    review(workspace, &Loaded::load(workspace, reset)?, keep)
}

pub(super) fn status(workspace: &Workspace) -> Result<Value> {
    if workspace.path(PENDING)?.try_exists()? {
        return Ok(json!({
            "status": "recovery_required",
            "vault": workspace.root,
            "available_version": starter::version(),
        }));
    }
    let loaded = match Loaded::from_vault(workspace) {
        Ok(loaded) => loaded,
        Err(error) => {
            return Ok(json!({
                "status": "version_unavailable",
                "vault": workspace.root,
                "available_version": starter::version(),
                "message": format!("{error:#}"),
            }));
        }
    };
    let preview = review(workspace, &loaded, &[])?;
    let plan = preview.plan;
    let status = match plan.source_version.as_ref() {
        Some(_) if loaded.base.as_ref() == Some(&loaded.target) => "current",
        Some(_) => "upgrade_available",
        None if plan.matching_legacy_files > 0 => "legacy",
        None => "unversioned",
    };
    Ok(json!({
        "status": status,
        "vault": plan.vault,
        "framework_version": plan.source_version,
        "available_version": plan.target_version,
        "legacy_candidates": plan.legacy_candidates,
        "matching_legacy_files": plan.matching_legacy_files,
        "can_apply": preview.can_apply,
        "acl_blockers": plan.acl_blockers,
        "conflicts": plan.files.iter().filter(|file| file.action == Action::Conflict).count(),
        "local_overrides": plan.files.iter().filter(|file| file.action == Action::Preserve).count(),
    }))
}

#[derive(Deserialize, Serialize)]
struct SavedFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staged: Option<Vec<u8>>,
    path: String,
    original: Option<Snapshot>,
    target_sha256: Option<String>,
}

impl SavedFile {
    fn candidate(&self) -> Option<&[u8]> {
        self.staged.as_deref().or_else(|| {
            ASSETS
                .iter()
                .find(|a| a.managed && a.path == self.path)
                .map(|a| a.bytes)
        })
    }

    fn installed_access(&self) -> Option<Access> {
        self.target_sha256
            .as_ref()
            .and(access(self.original.as_ref()))
    }
}

#[derive(Deserialize, Serialize)]
struct Journal {
    format: u32,
    id: Uuid,
    plan_sha256: String,
    target_version: String,
    #[serde(default)]
    target_content_sha256: Option<String>,
    old_marker: Option<Snapshot>,
    files: Vec<SavedFile>,
    new_directories: BTreeSet<String>,
}

impl Journal {
    fn prepare(workspace: &Workspace, loaded: Loaded, preview: &Preview) -> Result<Self> {
        acl::verify_change(&workspace.path(MARKER)?, true)?;
        ensure!(
            read(workspace, MARKER, MAX_ASSET)? == loaded.marker,
            msg!(upgrade.vault_version_marker_changed_since_review)
        );
        let mut files = Vec::new();
        let mut new_directories = BTreeSet::new();
        for entry in preview
            .plan
            .files
            .iter()
            .filter(|file| file.action.writes())
        {
            acl::verify_change(&workspace.path(&entry.path)?, entry.target_sha256.is_some())?;
            let original = read(workspace, &entry.path, MAX_ASSET)?;
            ensure!(
                matches(
                    original.as_ref(),
                    entry.current_sha256.as_deref(),
                    entry.current_access
                ),
                format!(msg!(fmt upgrade.reviewed_file_changed), entry.path)
            );
            for parent in Path::new(&entry.path)
                .ancestors()
                .skip(1)
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                let parent = parent.to_str().expect("UTF-8 ancestor of a starter path");
                if !workspace.path(parent)?.try_exists()? {
                    new_directories.insert(parent.to_owned());
                }
            }
            let file = SavedFile {
                staged: entry.staged.clone(),
                path: entry.path.clone(),
                original,
                target_sha256: entry.target_sha256.clone(),
            };
            ensure!(
                file.candidate().map(hash) == file.target_sha256,
                format!(
                    msg!(fmt upgrade.reviewed_candidate_bytes_changed),
                    file.path
                )
            );
            files.push(file);
        }
        Ok(Self {
            format: JOURNAL_FORMAT,
            id: Uuid::new_v4(),
            plan_sha256: preview.plan_sha256.clone(),
            target_version: loaded.target.version,
            target_content_sha256: loaded.target.content_sha256,
            old_marker: loaded.marker,
            files,
            new_directories,
        })
    }

    fn save(&self, workspace: &Workspace) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() as u64 <= MAX_JOURNAL,
            msg!(upgrade.vault_upgrade_journal_exceeds_its_recovery)
        );
        let pending = workspace.path(PENDING)?;
        acl::verify_change(&pending, true)?;
        atomic_create_with(&pending, &bytes, |staged| {
            acl::require_plain(staged, &pending)
        })?;
        sync_parent(&pending)?;
        sync_parent(pending.parent().expect("journal parent"))
    }

    fn check(&self, workspace: &Workspace, target: &Release) -> Result<()> {
        ensure!(
            (self.format == JOURNAL_FORMAT
                || (self.format == 2 && self.files.iter().all(|f| f.staged.is_none())))
                && self.target_version == target.version
                && self.target_content_sha256 == target.content_sha256,
            msg!(upgrade.use_the_pm_agent_binary_that)
        );
        let mut allowed = target.managed.clone();
        if let Some(marker) = &self.old_marker {
            let release: Release = serde_json::from_slice(&marker.bytes)?;
            if known_preview(&release) || starter::releases()?.contains(&release) {
                allowed.extend(release.managed);
            } else {
                content::reset_source(&release, target)?;
            }
        } else {
            for release in starter::legacy() {
                allowed.extend(release.managed);
            }
        }
        let mut seen = BTreeSet::new();
        for file in &self.files {
            ensure!(
                allowed.contains_key(&file.path)
                    && !ASSETS
                        .iter()
                        .any(|asset| asset.path == file.path && !asset.managed)
                    && seen.insert(file.path.as_str())
                    && match &file.staged {
                        Some(bytes) =>
                            bytes.len() <= MAX_ASSET as usize
                                && file.target_sha256 == Some(hash(bytes)),
                        None => file.target_sha256.as_ref() == target.managed.get(&file.path),
                    },
                format!(msg!(fmt upgrade.invalid_recovery_entry), file.path)
            );
            workspace.path(&file.path)?;
        }
        for directory in &self.new_directories {
            ensure!(
                self.files.iter().any(|file| {
                    let path = Path::new(&file.path);
                    path != Path::new(directory) && path.starts_with(directory)
                }),
                format!(
                    msg!(fmt upgrade.invalid_recovery_directory),
                    directory = directory
                )
            );
            workspace.path(directory)?;
        }
        Ok(())
    }
}

fn sync_parent(path: &Path) -> Result<()> {
    super::sync_directory(
        path.parent()
            .context(msg!(upgrade.missing_parent_directory))?,
    )
}

fn change(
    workspace: &Workspace,
    relative: &str,
    expected_sha256: Option<&str>,
    expected_access: Option<Access>,
    output: Option<(&[u8], Option<Access>)>,
) -> Result<()> {
    let path = workspace.path(relative)?;
    acl::verify_change(&path, output.is_some())?;
    ensure!(
        matches(
            read(workspace, relative, MAX_ASSET)?.as_ref(),
            expected_sha256,
            expected_access
        ),
        format!(
            msg!(fmt upgrade.file_changed_since_review),
            relative = relative
        )
    );
    match (expected_sha256, output) {
        (expected, Some((bytes, access))) => {
            let prepare = |file: &fs::File| {
                if let Some(access) = access {
                    access.apply(file).with_context(|| {
                        format!(
                            msg!(fmt upgrade.cannot_preserve_access_to),
                            relative = relative
                        )
                    })?;
                }
                acl::require_plain(file, &path)?;
                acl::verify_existing(&path)
            };
            if expected.is_some() {
                atomic_write_with(&path, bytes, prepare)?;
            } else {
                atomic_create_with(&path, bytes, prepare)?;
            }
        }
        (Some(_), None) => fs::remove_file(&path)?,
        (None, None) => return Ok(()),
    }
    sync_parent(&path)
}

fn error_findings(workspace: &Workspace) -> Result<BTreeSet<(String, &'static str, String)>> {
    Ok(crate::validation::inspect(workspace)?
        .into_iter()
        .filter(|finding| finding.level == "ERROR")
        .map(|finding| (finding.file, finding.code, finding.message))
        .collect())
}

fn save_backup(workspace: &Workspace, journal: &Journal) -> Result<String> {
    let relative = format!(".pm-agent/vault-upgrades/{}.json", journal.id);
    let path = workspace.path(&relative)?;
    let parent = path.parent().expect("upgrade backup parent");
    fs::create_dir_all(parent)?;
    let pending = workspace.path(PENDING)?;
    // The journal and retained copy have the same private, immutable bytes.
    match fs::hard_link(&pending, &path) {
        Ok(()) => (),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => ensure!(
            read(workspace, &relative, MAX_JOURNAL)? == read(workspace, PENDING, MAX_JOURNAL)?,
            format!(
                msg!(fmt upgrade.upgrade_backup_conflicts_with),
                relative = relative
            )
        ),
        Err(error) => return Err(error.into()),
    }
    sync_parent(&path)?;
    sync_parent(parent)?;
    Ok(relative)
}

fn clear_pending(workspace: &Workspace) -> Result<()> {
    let pending = workspace.path(PENDING)?;
    acl::verify_existing(&pending)?;
    fs::remove_file(&pending)?;
    sync_parent(&pending)
}

fn rollback(workspace: &Workspace, journal: &Journal) -> Result<()> {
    let current_marker = read(workspace, MARKER, MAX_ASSET)?;
    ensure!(
        current_marker == journal.old_marker,
        msg!(upgrade.vault_version_marker_changed_during_recovery)
    );
    let mut undo = Vec::new();
    for file in &journal.files {
        let live = read(workspace, &file.path, MAX_ASSET)?;
        if live != file.original {
            ensure!(
                matches(
                    live.as_ref(),
                    file.target_sha256.as_deref(),
                    file.installed_access()
                ),
                format!(
                    msg!(fmt upgrade.file_was_edited_during_the_upgrade),
                    file.path
                )
            );
            acl::verify_change(&workspace.path(&file.path)?, file.original.is_some())?;
            undo.push(file);
        }
    }
    for directory in &journal.new_directories {
        acl::verify_existing(&workspace.path(directory)?)?;
    }
    for file in undo.into_iter().rev() {
        change(
            workspace,
            &file.path,
            file.target_sha256.as_deref(),
            file.installed_access(),
            file.original
                .as_ref()
                .map(|original| (original.bytes.as_slice(), Some(original.access))),
        )?;
    }
    for directory in journal.new_directories.iter().rev() {
        let path = workspace.path(directory)?;
        acl::verify_existing(&path)?;
        match fs::remove_dir(&path) {
            Ok(()) => sync_parent(&path)?,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    clear_pending(workspace)
}

fn ensure_no_acl_blockers(preview: &Preview) -> Result<()> {
    ensure!(
        preview.plan.acl_blockers.is_empty(),
        format!(
            msg!(fmt upgrade.vault_upgrade_blocked_by_acls),
            preview.plan.acl_blockers
        )
    );
    Ok(())
}

fn ask_file_decisions(
    plan: &mut Plan,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<()> {
    let mut answer = String::new();
    for entry in &mut plan.files {
        if !matches!(
            entry.action,
            Action::Add | Action::Update | Action::Remove | Action::Conflict
        ) {
            continue;
        }
        let mut bundled_action = action(
            entry.current_sha256.as_deref(),
            entry.target_sha256.as_deref(),
        );
        let label = if entry.action == Action::Conflict {
            " (conflict)"
        } else {
            ""
        };
        let mut unresolved = false;
        loop {
            let question = match bundled_action {
                Action::Add => msg!(upgrade.add_the_reviewed_candidate),
                Action::Remove => msg!(upgrade.remove_this_file_from_the_vault),
                _ => msg!(upgrade.accept_the_reviewed_candidate),
            };
            if unresolved {
                write!(
                    output,
                    msg!(fmt upgrade.unresolved_merge_markers_remain_approval_is),
                    entry.path
                )?;
            } else {
                if let Some(diff) = &entry.diff {
                    writeln!(output, "{diff}")?;
                }
                write!(
                    output,
                    msg!(fmt upgrade.decision_prompt),
                    entry.path,
                    label = label,
                    question = question
                )?;
            }
            output.flush()?;
            answer.clear();
            ensure!(
                input.read_line(&mut answer)? != 0,
                msg!(upgrade.vault_upgrade_cancelled)
            );
            match answer.trim().to_ascii_lowercase().as_str() {
                "e" | "edit" => {
                    unresolved = matches!(
                        content::edit(&plan.vault, entry)?,
                        content::EditOutcome::Unresolved
                    );
                    bundled_action = action(
                        entry.current_sha256.as_deref(),
                        entry.target_sha256.as_deref(),
                    );
                    continue;
                }
                "y" | "yes" if unresolved => continue,
                "y" | "yes" => {
                    if entry.action == Action::Conflict && entry.staged.is_none() {
                        entry.reason = Some("operator_accept_bundled".into());
                    }
                    entry.action = bundled_action;
                }
                "" | "n" | "no" => {
                    entry.action = Action::Preserve;
                    entry.target_sha256.clone_from(&entry.current_sha256);
                    entry.staged = None;
                    entry.diff = None;
                    entry.reason = Some("operator_keep".into());
                }
                "q" | "quit" => bail!(msg!(upgrade.vault_upgrade_cancelled)),
                _ => continue,
            }
            break;
        }
    }
    Ok(())
}

pub(super) fn apply(
    workspace: &Workspace,
    keep: &[String],
    expected: Option<&str>,
    reset: bool,
) -> Result<Value> {
    let stdin = io::stdin();
    let stderr = io::stderr();
    let interactive = expected.is_none() && stdin.is_terminal() && stderr.is_terminal();
    ensure!(
        interactive || expected.is_some(),
        msg!(upgrade.use_apply_with_expect_outside_an)
    );
    require_no_pending(workspace)?;
    let mut preview = preview_mode(workspace, keep, reset)?;
    if let Some(expected) = expected {
        ensure_no_acl_blockers(&preview)?;
        ensure!(
            preview.plan_sha256 == expected,
            msg!(upgrade.vault_upgrade_plan_changed_preview_again)
        );
    }
    if preview.plan.current_inventory {
        return Ok(json!({"status": "current", "framework_version": preview.plan.target_version}));
    }
    ensure!(
        reset || preview.plan.source_version.is_some() || preview.plan.matching_legacy_files > 0,
        msg!(upgrade.no_verified_base_preview_an_explicit)
    );
    let reviewed_hash = preview.plan_sha256.clone();
    if interactive {
        ask_file_decisions(&mut preview.plan, &mut stdin.lock(), &mut stderr.lock())?;
        preview = preview_plan(workspace, preview.plan)?;
        ensure_no_acl_blockers(&preview)?;
        for entry in &preview.plan.files {
            if entry.action.writes() || entry.reason.as_deref() == Some("operator_keep") {
                eprintln!(
                    "{:?} {} {:?}",
                    entry.action,
                    entry.path,
                    if entry.action.writes() {
                        &entry.target_sha256
                    } else {
                        &entry.current_sha256
                    }
                );
            }
        }
        eprintln!(
            msg!(fmt upgrade.apply_reviewed_plan_yes_no),
            preview.plan_sha256
        );
        let mut answer = String::new();
        stdin.read_line(&mut answer)?;
        ensure!(
            answer.trim() == "yes",
            msg!(upgrade.vault_upgrade_cancelled)
        );
    }
    ensure!(
        preview.can_apply,
        msg!(upgrade.resolve_all_vault_upgrade_conflicts_before)
    );
    let _lock = WorkspaceLock::acquire(workspace)?;
    crate::scenarios::require_no_pending_apply(workspace)?;
    require_no_pending(workspace)?;
    let loaded = Loaded::load(workspace, reset)?;
    ensure!(
        review(workspace, &loaded, keep)?.plan_sha256 == reviewed_hash,
        msg!(upgrade.vault_upgrade_plan_changed_preview_again)
    );
    let approved = preview.plan_sha256;
    preview = preview_plan(workspace, preview.plan)?;
    ensure!(
        preview.can_apply && preview.plan_sha256 == approved,
        msg!(upgrade.reviewed_plan_changed_under_lock)
    );
    let marker = loaded.target.bytes()?;
    let before_errors = error_findings(workspace)?;
    let journal = Journal::prepare(workspace, loaded, &preview)?;
    journal.save(workspace)?;
    let install = || -> Result<String> {
        let backup = save_backup(workspace, &journal)?;
        for file in &journal.files {
            change(
                workspace,
                &file.path,
                digest(file.original.as_ref()).as_deref(),
                access(file.original.as_ref()),
                file.candidate().map(|b| (b, file.installed_access())),
            )?;
        }
        for directory in journal.new_directories.iter().rev() {
            sync_parent(&workspace.path(directory)?)?;
        }
        let after_errors = error_findings(workspace)?;
        let new_errors: Vec<_> = after_errors.difference(&before_errors).collect();
        ensure!(
            new_errors.is_empty(),
            format!(
                msg!(fmt upgrade.vault_upgrade_introduced_validation_errors),
                new_errors = new_errors
            )
        );
        for entry in &preview.plan.files {
            let expected = if entry.action.writes() {
                &entry.target_sha256
            } else {
                &entry.current_sha256
            };
            ensure!(
                matches(
                    read(workspace, &entry.path, MAX_ASSET)?.as_ref(),
                    expected.as_deref(),
                    expected.as_ref().and(entry.current_access)
                ),
                format!(
                    msg!(fmt upgrade.reviewed_file_changed_during_upgrade),
                    entry.path
                )
            );
        }
        change(
            workspace,
            MARKER,
            digest(journal.old_marker.as_ref()).as_deref(),
            access(journal.old_marker.as_ref()),
            Some((&marker, access(journal.old_marker.as_ref()))),
        )?;
        Ok(backup)
    };
    let backup = match install() {
        Ok(backup) => backup,
        Err(error) => {
            // The marker is published last. Failures flushing it after publication
            // leave recovery to inspect the commit marker before deciding.
            if read(workspace, MARKER, MAX_ASSET)? == journal.old_marker {
                rollback(workspace, &journal).with_context(|| {
                    format!(
                        msg!(fmt upgrade.recovery_pending_run_vault_recover),
                        error = error
                    )
                })?;
                return Err(error.context(msg!(upgrade.vault_upgrade_rolled_back)));
            }
            return Err(error.context(msg!(upgrade.vault_upgrade_recovery_pending_run_vault)));
        }
    };
    clear_pending(workspace).context(msg!(upgrade.vault_version_committed_run_vault_recover))?;
    Ok(json!({
        "status": "upgraded",
        "framework_version": preview.plan.target_version,
        "plan_sha256": preview.plan_sha256,
        "changed_files": journal.files.len(),
        "preexisting_validation_errors": before_errors.len(),
        "backup": backup,
    }))
}

pub(super) fn recover(workspace: &Workspace) -> Result<Value> {
    acl::verify_existing(&workspace.path(".pm-agent")?)?;
    let _lock = WorkspaceLock::vault_recovery(workspace)?;
    acl::verify_existing(&workspace.path(PENDING)?)?;
    let Some(pending) = read(workspace, PENDING, MAX_JOURNAL)? else {
        return Ok(json!({"status": "no_pending_upgrade"}));
    };
    let journal: Journal = serde_json::from_slice(&pending.bytes)
        .context(msg!(upgrade.invalid_vault_upgrade_journal))?;
    let target = Release::bundled();
    journal.check(workspace, &target)?;
    let marker = read(workspace, MARKER, MAX_ASSET)?;
    let target_marker = target.bytes()?;
    if marker
        .as_ref()
        .is_some_and(|marker| marker.bytes == target_marker)
    {
        let backup = save_backup(workspace, &journal)?;
        clear_pending(workspace)?;
        return Ok(
            json!({"status": "committed", "framework_version": target.version, "backup": backup}),
        );
    }
    rollback(workspace, &journal).map_err(|error| {
        anyhow!(format!(
            msg!(fmt upgrade.vault_upgrade_recovery_pending),
            error = error
        ))
    })?;
    Ok(json!({"status": "rolled_back", "plan_sha256": journal.plan_sha256}))
}

#[cfg(test)]
mod tests;
