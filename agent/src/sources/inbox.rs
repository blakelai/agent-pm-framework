//! Operator placement receipts are separate from formal material reviews.
use super::{AssetOrigin, bytes, ingest_asset};
use crate::{
    locale::Catalog,
    records::{Records, string},
    workspace::{Document, Workspace, atomic_write, hash},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Component, Path},
};

const INBOX: &str = "01_Sources/Inbox";
const RECEIPTS: &str = "01_Sources/Intake";
const LIMIT: u64 = 50_000_000;

#[derive(Serialize, Deserialize)]
struct Version {
    sha256: String,
    source: String,
    note_sha256: String,
    extraction_sha256: String,
    imported_at: String,
}
#[derive(Serialize, Deserialize)]
struct Receipt {
    mechanism: String,
    path: String,
    versions: Vec<Version>,
}
fn receipt_path(path: &str) -> String {
    format!("{RECEIPTS}/{}.json", hash(path.as_bytes()))
}
fn load(w: &Workspace, file: &str) -> Result<Receipt> {
    let receipt: Receipt = serde_json::from_slice(&bytes(&w.path(file)?, 2_000_000)?)?;
    ensure!(
        receipt.mechanism == "inbox-placement-v1"
            && file == receipt_path(&receipt.path)
            && Path::new(&receipt.path).starts_with(INBOX),
        "Invalid Inbox receipt: {file}"
    );
    Ok(receipt)
}

// Open every component relative to its pinned parent. A rename to a symlink
// during enumeration must never import bytes from outside the selected Inbox.
#[cfg(unix)]
fn inbox_bytes(w: &Workspace, path: &str) -> Result<Vec<u8>> {
    use rustix::fs::{Mode, OFlags, openat};
    use std::os::unix::fs::MetadataExt;
    ensure!(
        Path::new(path).starts_with(INBOX),
        "Expected a path inside the project Inbox"
    );
    ensure!(Path::new(path).strip_prefix(INBOX)?.components().all(|part| matches!(part, Component::Normal(name) if !name.to_string_lossy().starts_with('.'))), "Hidden files and aliases are outside Inbox intake");
    let mut file = fs::File::open(&w.root)?;
    let mut parts = Path::new(path).components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            anyhow::bail!("Invalid Inbox path")
        };
        let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        if parts.peek().is_some() {
            flags |= OFlags::DIRECTORY;
        }
        file = openat(&file, name, flags, Mode::empty())?.into();
    }
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1 && meta.len() <= LIMIT,
        "Expected a regular, single-link Inbox file of at most 50 MB"
    );
    let mut data = vec![];
    file.take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "Inbox file grew beyond 50 MB");
    Ok(data)
}
#[cfg(not(unix))]
fn inbox_bytes(_: &Workspace, _: &str) -> Result<Vec<u8>> {
    anyhow::bail!("Bounded Inbox intake requires a supported Unix filesystem")
}

fn imported_version(w: &Workspace, d: &Document, sha: &str) -> Result<Version> {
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
        asset.starts_with("01_Sources/Assets/") && hash(&bytes(&w.path(&asset)?, LIMIT)?) == sha,
        "Archived source differs from Inbox bytes"
    );
    let extracted = bytes(
        &w.path(&format!("01_Sources/Extracted/{id}.md"))?,
        200_000_000,
    )?;
    Ok(Version {
        sha256: sha.into(),
        source: d.path.clone(),
        note_sha256: d.hash.clone(),
        extraction_sha256: hash(&extracted),
        imported_at: crate::records::timestamp(),
    })
}
fn same(a: &Version, b: &Version) -> bool {
    a.source == b.source
        && a.note_sha256 == b.note_sha256
        && a.extraction_sha256 == b.extraction_sha256
        && a.sha256 == b.sha256
}
fn process(w: &Workspace, catalog: &Catalog, path: &str, wrote: &mut bool) -> Result<Value> {
    let raw = inbox_bytes(w, path)?;
    ensure!(!raw.is_empty(), "Inbox file is empty");
    let sha = hash(&raw);
    let file = receipt_path(path);
    let dest = w.path(&file)?;
    let mut receipt = if dest.try_exists()? {
        load(w, &file)?
    } else {
        Receipt {
            mechanism: "inbox-placement-v1".into(),
            path: path.into(),
            versions: vec![],
        }
    };
    ensure!(receipt.path == path, "Inbox receipt path collision");
    let prior = receipt.versions.iter().find(|v| v.sha256 == sha);
    let canonical = format!("01_Sources/Notes/SRC-{}.md", &sha[..16]);
    let reused = prior.is_none() && w.path(&canonical)?.try_exists()?;
    let source = if prior.is_some() {
        canonical
    } else {
        ingest_asset(
            w,
            catalog,
            &raw,
            AssetOrigin::Original(Path::new(path)),
            wrote,
        )?
    };
    let doc = crate::records::read(w, &source)?;
    let status = string(&doc.metadata, "extraction_status")?;
    ensure!(
        matches!(status.as_str(), "text_extracted" | "visual_review_required"),
        "Source preserved at {source}; extraction status {status}. Inspect the original."
    );
    let asset = string(&doc.metadata, "asset")?;
    ensure!(
        crate::extraction::extension(Path::new(&asset))
            == crate::extraction::extension(Path::new(path)),
        "Identical bytes already registered with a different file format: {source}"
    );
    let version = imported_version(w, &doc, &sha)?;
    if reused {
        let ext = crate::extraction::extension(Path::new(path));
        let (expected, expected_status, _) = super::extract_note(&raw, &ext);
        ensure!(
            expected_status == status && hash(expected.as_bytes()) == version.extraction_sha256,
            "Previously archived extraction differs from the Inbox material; inspect {source}"
        );
    }
    if let Some(previous) = prior {
        ensure!(
            same(previous, &version),
            "Registered note or extraction changed since intake; inspect {source}"
        );
    }
    let unchanged = receipt
        .versions
        .last()
        .is_some_and(|last| same(last, &version));
    // Publish the lookup entry first. It grants nothing without a complete receipt.
    let index = w.path(&format!(
        "{RECEIPTS}/by-source/{}/{}",
        doc.id.as_deref().unwrap(),
        hash(path.as_bytes())
    ))?;
    if index.try_exists()? {
        ensure!(
            bytes(&index, 16_384)? == path.as_bytes(),
            "Conflicting Inbox path index"
        );
    } else {
        super::create(&index, path.as_bytes())?;
        *wrote = true;
    }
    if !unchanged {
        ensure!(
            hash(&inbox_bytes(w, path)?) == sha,
            "Inbox file changed during import; rerun intake"
        );
        receipt.versions.push(version);
        let data = serde_json::to_vec_pretty(&receipt)?;
        ensure!(
            data.len() <= 2_000_000,
            "Inbox path history exceeds 2 MB; history retained"
        );
        atomic_write(&dest, &data)?;
        *wrote = true;
    }
    Ok(
        json!({"path":path,"source":source,"sha256":sha,"extraction_status":status,"status":if unchanged {"unchanged"} else {"imported"}}),
    )
}

pub(crate) fn run(w: &Workspace) -> Result<Value> {
    let root = w.path(INBOX)?;
    ensure!(root.is_dir(), "Project Inbox missing: {INBOX}");
    let catalog = Catalog::load(w)?;
    let mut files = vec![];
    let mut failed = 0;
    let mut wrote = false;
    for entry in walkdir::WalkDir::new(root)
        .follow_root_links(false)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.'))
    {
        let result = (|| -> Result<Option<Value>> {
            let e = entry?;
            if e.file_type().is_dir() {
                return Ok(None);
            }
            let path = e
                .path()
                .strip_prefix(&w.root)?
                .to_str()
                .context("Non-UTF-8 Inbox path")?;
            process(w, &catalog, path, &mut wrote)
                .map(Some)
                .with_context(|| path.to_owned())
        })();
        match result {
            Ok(Some(item)) => files.push(item),
            Ok(None) => {}
            Err(error) => {
                failed += 1;
                files.push(json!({"status":"failed","error":format!("{error:#}")}));
            }
        }
    }
    let imported = files.iter().filter(|v| v["status"] == "imported").count();
    let unchanged = files.len() - imported - failed;
    let label = if catalog.language == "zh-TW" {
        format!("已匯入 {imported}，未變更 {unchanged}，失敗 {failed}")
    } else {
        format!("Imported {imported}, unchanged {unchanged}, failed {failed}")
    };
    Ok(
        json!({"inbox":INBOX,"project_written":wrote,"files":files,"imported":imported,"unchanged":unchanged,"failed":failed,"stdout":label,"exit_code":if failed>0 {1}else{0}}),
    )
}

pub(crate) fn accepted(r: &Records, d: &Document) -> Result<bool> {
    let w = &r.workspace;
    let sha = string(&d.metadata, "sha256")?;
    if sha.len() != 64 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Ok(false);
    }
    let root = w.path(&format!("{RECEIPTS}/by-source/SRC-{}", &sha[..16]))?;
    if !root.try_exists()? {
        return Ok(false);
    }
    let mut matched = false;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let index = entry.path();
        let index = w.path(
            index
                .strip_prefix(&w.root)?
                .to_str()
                .context("Invalid Inbox index path")?,
        )?;
        let path = String::from_utf8(bytes(&index, 16_384)?)?;
        ensure!(
            entry.file_name().to_str() == Some(hash(path.as_bytes()).as_str()),
            "Invalid Inbox path index"
        );
        let file = receipt_path(&path);
        if !w.path(&file)?.try_exists()? {
            continue;
        }
        let receipt = load(w, &file)?;
        let Some(position) = receipt
            .versions
            .iter()
            .rposition(|v| v.source == d.path && v.sha256 == sha)
        else {
            continue;
        };
        // Evaluate only earlier versions of this placement. A later revision
        // cannot retroactively change the assessment of an archived source.
        for previous in &receipt.versions[..position] {
            if previous.source != d.path
                && r.active.iter().any(|review| {
                    review.kind == crate::reviews::KIND
                        && review.metadata["workflow_status"] != "draft"
                        && review.metadata["target_id"].as_str().is_some_and(|id| {
                            previous.source == format!("01_Sources/Notes/{id}.md")
                        })
                })
            {
                let prior = crate::records::read(w, &previous.source)?;
                ensure!(
                    prior
                        .id
                        .as_deref()
                        .is_some_and(|id| previous.source == format!("01_Sources/Notes/{id}.md")),
                    "Prior reviewed source identity changed"
                );
                if !crate::reviews::summary(r, &prior).verified {
                    return Ok(false);
                }
            }
        }
        matched |= same(&receipt.versions[position], &imported_version(w, d, &sha)?);
    }
    Ok(matched)
}
