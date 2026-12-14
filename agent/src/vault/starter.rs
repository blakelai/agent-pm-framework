use super::{access::Access, acl};
use crate::workspace::{Workspace, hash};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(crate) const MARKER: &str = "00_Governance/Framework-Version.json";
pub(super) const MAX_ASSET: u64 = 2 * 1024 * 1024;

pub(crate) struct Asset {
    pub path: &'static str,
    pub bytes: &'static [u8],
    pub managed: bool,
}
pub(crate) const ASSETS: &[Asset] = include!(concat!(env!("OUT_DIR"), "/vault_starter.rs"));

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Release {
    pub(super) format: u32,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
    pub managed: BTreeMap<String, String>,
}

impl Release {
    pub fn bundled() -> Self {
        let managed = ASSETS
            .iter()
            .filter(|asset| asset.managed)
            .map(|asset| (asset.path.into(), hash(asset.bytes)))
            .collect();
        Self {
            format: 2,
            version: env!("CARGO_PKG_VERSION").into(),
            content_sha256: Some(Self::digest(&managed)),
            managed,
        }
    }

    pub(super) fn digest(managed: &BTreeMap<String, String>) -> String {
        hash(&serde_json::to_vec(managed).expect("serialize managed inventory"))
    }

    pub fn bytes(&self) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

pub(super) fn releases() -> Result<Vec<Release>> {
    let history: Vec<Release> = serde_json::from_str(include_str!("../../framework/releases.json"))
        .expect("valid embedded release history");
    for release in &history {
        ensure!(
            release.format == 1
                && release.content_sha256.is_none()
                && release.version == format!("sha256:{}", Release::digest(&release.managed)),
            "Invalid hash-only marker inventory"
        );
        // Historical manifests keep their original hashes for version recognition.
        assert!(!release.managed.contains_key(MARKER));
    }
    let mut all = history;
    all.extend(
        super::history::verified()?
            .into_iter()
            .map(|entry| entry.release),
    );
    Ok(all)
}

pub(super) fn legacy() -> Vec<Release> {
    let mut rows = include_str!("../../framework/legacy.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'));
    let mut releases: Vec<_> = rows
        .next()
        .expect("legacy revision header")
        .split('\t')
        .skip(1)
        .map(|version| Release {
            format: 0,
            content_sha256: None,
            version: version.into(),
            managed: BTreeMap::new(),
        })
        .collect();
    for row in rows {
        let mut fields = row.split('\t');
        let path = fields.next().expect("legacy asset path");
        // A move from managed to seed-only transfers ownership to the project.
        if ASSETS
            .iter()
            .any(|asset| asset.path == path && !asset.managed)
        {
            continue;
        }
        let mut previous = "-";
        for release in &mut releases {
            let value = fields.next().expect("legacy asset digest");
            if value != "=" {
                previous = value;
            }
            if previous != "-" {
                release.managed.insert(path.into(), previous.into());
            }
        }
        assert!(fields.next().is_none());
    }
    releases
}

pub(crate) fn marker() -> Result<(&'static str, Vec<u8>)> {
    Ok((MARKER, Release::bundled().bytes()?))
}

pub(crate) fn version() -> String {
    env!("CARGO_PKG_VERSION").into()
}

fn destination(path: &Path) -> Result<(PathBuf, Option<Access>)> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                metadata.is_dir() && fs::read_dir(path)?.next().is_none(),
                "Vault initialization requires a missing or empty directory: {}",
                path.display()
            );
            let path = path.canonicalize()?;
            acl::verify_existing(&path)?;
            Ok((path, Some(Access::capture(&metadata))))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let name = path
                .file_name()
                .context("Name a Vault directory to create")?;
            let parent = path
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let parent = parent.canonicalize().context("Vault parent must exist")?;
            Ok((parent.join(name), None))
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) fn init(path: &Path) -> Result<PathBuf> {
    let path: PathBuf = path.components().collect();
    let (target, existing_access) = destination(&path)?;
    ensure!(
        target != std::env::current_dir()?.canonicalize()?,
        "Initialize this directory from its parent; publishing the Vault replaces the empty directory"
    );
    let parent = target
        .parent()
        .context("Vault destination requires a parent")?;
    if existing_access.is_some() {
        acl::verify_inheritance(&target)?;
    }
    let staging = tempfile::Builder::new()
        .prefix(".pm-vault-init-")
        .tempdir_in(parent)?;
    let workspace = Workspace::at(staging.path().into());
    if let Some(access) = existing_access {
        acl::verify_existing(staging.path())?;
        access
            .prepare_directory(staging.path())
            .context("Cannot stage the Vault with the existing directory group")?;
    }
    for asset in ASSETS {
        let path = workspace.path(asset.path)?;
        fs::create_dir_all(path.parent().expect("starter asset has parent"))?;
        let mut file = fs::File::create(path)?;
        file.write_all(asset.bytes)?;
        file.sync_all()?;
    }
    let (relative, bytes) = marker()?;
    crate::workspace::atomic_create(&workspace.path(relative)?, &bytes)?;
    Workspace::open(staging.path())?;
    let errors = crate::validation::inspect(&workspace)?;
    ensure!(
        errors.iter().all(|finding| finding.level != "ERROR"),
        "Embedded Vault validation failed: {:?}",
        errors
            .iter()
            .filter(|finding| finding.level == "ERROR")
            .collect::<Vec<_>>()
    );
    for entry in walkdir::WalkDir::new(staging.path()).contents_first(true) {
        let entry = entry?;
        if entry.file_type().is_dir() {
            super::sync_directory(entry.path())?;
        }
    }
    if let Some(access) = existing_access {
        access
            .apply_directory(staging.path())
            .context("Cannot preserve access to the existing Vault directory")?;
        acl::verify_existing(staging.path())?;
    }
    ensure!(
        destination(&target)?.1 == existing_access,
        "Vault initialization destination changed while preparing the starter"
    );
    // A directory rename cannot replace a nonempty directory, even if another
    // process started writing after the destination check.
    fs::rename(staging.path(), &target)
        .with_context(|| format!("Cannot publish new Vault at {}", target.display()))?;
    super::sync_directory(parent)
        .context("Vault was created, but its parent could not be flushed")?;
    Ok(target)
}
