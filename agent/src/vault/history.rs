//! Verified baselines embedded in the executable. Reuse current managed assets by digest.
use super::starter::{ASSETS, Release};
use crate::workspace::hash;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const BLOBS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/vault_history.rs"));

#[derive(Deserialize, Serialize)]
pub(super) struct Baseline {
    revision: String,
    pub release: Release,
}

fn verify(entries: &[Baseline], blobs: &BTreeMap<String, &[u8]>) -> Result<()> {
    ensure!(entries.len() <= 10, "Too many historical versions");
    for entry in entries {
        let release = &entry.release;
        let digest = Release::digest(&release.managed);
        ensure!(
            release.format == 2 && release.content_sha256.as_ref() == Some(&digest),
            "Historical managed manifest digest mismatch for {}",
            release.version
        );
        for (path, sha) in &release.managed {
            ensure!(
                blobs.contains_key(sha),
                "Missing verified bytes for {} {path}",
                release.version
            );
        }
    }
    Ok(())
}

pub(super) fn blobs() -> Result<BTreeMap<String, &'static [u8]>> {
    let mut blobs: BTreeMap<_, _> = ASSETS
        .iter()
        .filter(|a| a.managed)
        .map(|a| (hash(a.bytes), a.bytes))
        .collect();
    for &(digest, bytes) in BLOBS {
        ensure!(hash(bytes) == digest, "Invalid historical blob {digest}");
        blobs.insert(digest.to_owned(), bytes);
    }
    Ok(blobs)
}

pub(super) fn verified() -> Result<Vec<Baseline>> {
    let entries =
        serde_json::from_str::<Vec<Baseline>>(include_str!("../../framework/history/index.json"))?;
    verify(&entries, &blobs()?)?;
    Ok(entries)
}

pub(super) fn report(file: Option<(&str, &str)>) -> Result<Value> {
    let current = Release::bundled();
    let previous = verified()?;
    if let Some((version, path)) = file {
        let release = std::iter::once(&current)
            .chain(previous.iter().map(|e| &e.release))
            .find(|r| r.version == version)
            .context("No verified managed baseline for this version")?;
        let sha = release
            .managed
            .get(path)
            .context("Path is outside this baseline's managed inventory")?;
        let bytes = blobs()?;
        return Ok(
            json!({"version":version,"path":path,"sha256":sha,"base64":STANDARD.encode(bytes[sha])}),
        );
    }
    Ok(json!({"current":current,"previous":previous}))
}
