//! Discover registered evidence without walking live repositories or changing inputs.
use crate::{
    records::{self, Records},
    sources,
    workspace::{Document, MAX_FILE, Workspace, hash},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

fn page(mut rows: Vec<Value>, offset: usize, limit: usize, key: &str) -> Value {
    rows.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    let total = rows.len();
    let next = offset.saturating_add(limit);
    let mut value = json!({"total":total,"offset":offset,"next_offset":if next < total {Some(next)}else{None},"content_read":false,"trust":"source_data"});
    value[key] = json!(
        rows.into_iter()
            .skip(offset)
            .take(limit)
            .collect::<Vec<_>>()
    );
    value
}

fn file(w: &Workspace, path: &str, kind: &str, expected: Option<&str>) -> Result<Value> {
    let bytes = sources::bytes(&w.path(path)?, 50_000_000)?;
    let sha = hash(&bytes);
    if let Some(expected) = expected {
        ensure!(sha == expected, "Source hash mismatch: {path}");
    }
    Ok(
        json!({"path":path,"kind":kind,"sha256":sha,"bytes":bytes.len(),
        "can_read_document":bytes.len() as u64 <= MAX_FILE && std::str::from_utf8(&bytes).is_ok()}),
    )
}

pub(crate) fn material_asset(d: &Document) -> Result<(&str, &str)> {
    let asset = d.metadata["asset"]
        .as_str()
        .context("Source has no asset path")?;
    ensure!(
        asset.starts_with("01_Sources/Assets/"),
        "Original must be under 01_Sources/Assets"
    );
    let expected = d.metadata["sha256"]
        .as_str()
        .context("Source has no pinned hash")?;
    Ok((asset, expected))
}

pub(crate) fn visible(path: &str) -> bool {
    !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.'))
}

/// An arbitrary note outside the active records can also declare type evidence.
pub(crate) fn active_evidence<'a>(records: &'a Records, path: &str) -> Option<&'a Document> {
    records.active.iter().find(|d| {
        d.path == path
            && d.kind == "evidence"
            && visible(path)
            && d.id
                .as_deref()
                .is_some_and(|id| records::identifier(id).is_ok())
    })
}

#[derive(Clone, Copy, serde::Serialize)]
pub(crate) struct EvidencePin<'a> {
    pub path: &'a str,
    pub sha256: &'a str,
}

/// A known claim still needs a direct pin when its origin cannot be verified.
/// Resolve origins only after the caller's eligibility or duplicate checks.
pub(crate) struct EvidenceCitation<'a> {
    pub id: &'a str,
    pub pin: EvidencePin<'a>,
    pub document: &'a Document,
    records: &'a Records,
}

pub(crate) struct EvidenceOrigins {
    pub pins: Vec<(String, String)>,
    pub archive: Option<Value>,
}

pub(crate) fn evidence_citation<'a>(
    records: &'a Records,
    path: &str,
) -> Option<EvidenceCitation<'a>> {
    let claim = active_evidence(records, path)?;
    Some(EvidenceCitation {
        id: claim.id.as_deref()?,
        pin: EvidencePin {
            path: &claim.path,
            sha256: &claim.hash,
        },
        document: claim,
        records,
    })
}

impl EvidenceCitation<'_> {
    pub fn origins(&self, citations: &[Value]) -> Result<EvidenceOrigins> {
        let pins = evidence_originals(self.records, self.document, citations)?;
        let archive = match pins.as_slice() {
            [(asset, sha), (text, text_sha)] if sources::document_archive(asset) => Some(json!({
                "original": EvidencePin { path: asset, sha256: sha },
                "extraction": EvidencePin { path: text, sha256: text_sha },
                "locator": self.document.metadata["locator"],
            })),
            _ => None,
        };
        Ok(EvidenceOrigins { pins, archive })
    }
}

/// Verified captured bytes are independent of whether a consumer permits stale evidence.
pub(crate) struct RepositoryCapture {
    pub originals: Vec<(String, String)>,
    pub primary_text: String,
    pub stale: bool,
}

pub(crate) fn repository_capture(r: &Records, claim: &Document) -> Result<RepositoryCapture> {
    let m = &claim.metadata;
    let w = &r.workspace;
    ensure!(
        m["source_id"].is_null() && m["source"].is_null(),
        "Conflicting evidence origins"
    );
    let repo = records::string(m, "repo_id")?;
    let registration = r.repository(&repo)?;
    ensure!(visible(&registration.path), "Invalid repository");
    let snapshot = records::string(m, "snapshot_id")?;
    let capture = sources::manifest_index(w, &repo, &snapshot)?;
    let pins = sources::capture_pins(m, &capture)?;
    let latest = records::string(&registration.metadata, "latest_snapshot")?;
    let current = if latest == snapshot {
        &capture
    } else {
        &sources::manifest_index(w, &repo, &latest)?
    };
    let mut required = Vec::new();
    let mut primary = None;
    for (name, sha) in &pins {
        ensure!(visible(name), "Hidden capture");
        let path = sources::captured_path(&snapshot, name);
        let text = sources::checked_text(w, &path, sha)?;
        if m["source_path"] == *name {
            primary = Some(text);
        }
        required.push((path, sha.as_str().context("Invalid pin")?.to_owned()));
    }

    let stale =
        latest != snapshot && !sources::changed_capture_files(w, &pins, current)?.is_empty();
    Ok(RepositoryCapture {
        originals: required,
        primary_text: primary.context("Missing primary capture")?,
        stale,
    })
}

/// Return the exact pins required for the declared claim. Research notes
/// already carry their own recursive sources, checked by the packet builder.
pub(crate) fn evidence_originals(
    r: &Records,
    claim: &Document,
    citations: &[Value],
) -> Result<Vec<(String, String)>> {
    let m = &claim.metadata;
    let w = &r.workspace;
    let digest = records::string(m, "source_sha256")?;
    if !m["repo_id"].is_null() {
        let capture = repository_capture(r, claim)?;
        ensure!(!capture.stale, "Evidence differs from latest capture");
        return Ok(capture.originals);
    }
    let id = records::string(m, "source_id")?;
    records::identifier(&id)?;
    let source = r.by_id(&id)?;
    ensure!(
        source.kind == "source" && visible(&source.path),
        "Invalid source"
    );
    // Older material claims may have only the ID and digest.
    if !m["source"].is_null() {
        ensure!(
            r.resolve_path(&records::string(m, "source")?)? == source.path,
            "Inconsistent material link"
        );
    }
    let (asset, expected) = material_asset(source)?;
    ensure!(expected == digest, "Source version differs from evidence");
    ensure!(visible(asset), "Hidden input");
    crate::clarification::correction::ensure_current_source(w, asset)?;
    let raw = sources::bytes(&w.path(asset)?, 50_000_000)?;
    ensure!(hash(&raw) == digest, "Original source changed");
    let mut pins = vec![(asset.to_owned(), digest)];
    if sources::document_archive(asset)
        || citations
            .iter()
            .any(|c| c["path"] == format!("01_Sources/Extracted/{id}.md"))
    {
        pins.push(sources::verified_extraction(w, source, &raw)?);
    } else {
        ensure!(
            raw.len() as u64 <= MAX_FILE && std::str::from_utf8(&raw).is_ok(),
            "Original requires review"
        );
    }
    Ok(pins)
}

/// An extraction has no independent identity. Resolve it through its unique
/// intake record, re-render the bytes and return the integrity dependency.
pub(crate) fn extraction_origin(
    w: &Workspace,
    path: &str,
    sha: &str,
) -> Result<Option<(String, String)>> {
    Ok(passages(w, path, sha)?.map(|origin| (origin.asset, origin.digest)))
}

/// Intersect a selected physical interval with each source chunk separately.
/// Never bridge generated rows, even when adjacent chunks are both selected.
pub(crate) fn intersect(
    spans: &[[usize; 2]],
    lo: usize,
    hi: usize,
) -> impl Iterator<Item = [usize; 2]> + '_ {
    spans.iter().filter_map(move |[a, b]| {
        let range = [lo.max(*a), hi.min(*b)];
        (range[0] <= range[1]).then_some(range)
    })
}
pub(crate) fn covers(spans: &[[usize; 2]], lo: usize, hi: usize) -> bool {
    intersect(spans, lo, hi).any(|r| r == [lo, hi])
}
pub(crate) fn require_passage(spans: &[[usize; 2]], row: &Value) -> Result<()> {
    let lo = row["start_line"]
        .as_u64()
        .context("Missing extraction start")? as usize;
    let hi = row["end_line"].as_u64().context("Missing extraction end")? as usize;
    ensure!(
        lo > 0 && intersect(spans, lo, hi).next().is_some(),
        "Select original extraction text within {:?}, excluding generated headings and placeholders",
        spans.iter().take(12).collect::<Vec<_>>()
    );
    Ok(())
}

pub(crate) fn check_extracted_ranges(w: &Workspace, m: &Value) -> Result<()> {
    let mut origins = std::collections::BTreeMap::new();
    let pinned = |path: &str, sha: &str| {
        m["sources"].as_array().is_some_and(|a| {
            a.iter()
                .any(|s| s["resource"] == path && s["sha256"] == sha)
        })
    };
    for row in m["evidence_ranges"].as_array().into_iter().flatten() {
        let Some(path) = row["path"]
            .as_str()
            .filter(|p| p.starts_with("01_Sources/Extracted/"))
        else {
            continue;
        };
        let sha = row["sha256"]
            .as_str()
            .context("Missing extraction digest")?;
        if let std::collections::btree_map::Entry::Vacant(slot) = origins.entry((path, sha)) {
            let origin = passages(w, path, sha)?.context("Missing extraction provenance")?;
            ensure!(
                pinned(path, sha) && pinned(&origin.asset, &origin.digest),
                "Pin extracted text and archived source for {path}"
            );
            slot.insert(origin.lines);
        }
        require_passage(&origins[&(path, sha)], row)?;
    }
    Ok(())
}

pub(crate) struct Passages {
    pub asset: String,
    pub digest: String,
    pub lines: Vec<[usize; 2]>,
}
pub(crate) fn passages(w: &Workspace, path: &str, sha: &str) -> Result<Option<Passages>> {
    let Some(file) = path.strip_prefix("01_Sources/Extracted/") else {
        return Ok(None);
    };
    let id = file.strip_suffix(".md").context("Invalid extraction")?;
    let r = Records::for_edit(w)?;
    let source = r.by_id(id)?;
    ensure!(
        source.kind == "source" && visible(&source.path),
        "Invalid extraction owner"
    );
    let (asset, digest) = material_asset(source)?;
    ensure!(
        visible(asset)
            && digest.len() == 64
            && digest.bytes().all(|b| b.is_ascii_hexdigit())
            && id == format!("SRC-{}", &digest[..16]),
        "Unverified extraction identity"
    );
    crate::clarification::correction::ensure_current_source(w, asset)?;
    let verified = if sources::document_archive(asset) {
        archive_passages(w, asset, digest)?
    } else {
        let raw = sources::bytes(&w.path(asset)?, 50_000_000)?;
        ensure!(hash(&raw) == digest, "Original source changed");
        sources::verified_passages(w, source, &raw)?
    };
    ensure!(
        verified.0 == path && verified.1 == sha,
        "Extraction is stale"
    );
    Ok(Some(Passages {
        asset: asset.into(),
        digest: digest.into(),
        lines: verified.2,
    }))
}

/// The original is an integrity pin only. Require an unambiguous registered
/// source and the current intake extraction before it can enter a draft.
pub(crate) fn archive_extraction(
    w: &Workspace,
    asset: &str,
    digest: &str,
) -> Result<(String, String)> {
    let (path, sha, _) = archive_passages(w, asset, digest)?;
    Ok((path, sha))
}
fn archive_passages(
    w: &Workspace,
    asset: &str,
    digest: &str,
) -> Result<(String, String, Vec<[usize; 2]>)> {
    ensure!(
        visible(asset) && sources::document_archive(asset),
        "Invalid archive"
    );
    let r = Records::for_edit(w)?;
    let mut matches = r
        .active
        .iter()
        .filter(|d| d.kind == "source" && d.metadata["asset"] == asset);
    let source = matches.next().context("Unregistered archive")?;
    ensure!(
        matches.next().is_none() && visible(&source.path) && source.metadata["sha256"] == digest,
        "Ambiguous or stale archive"
    );
    let raw = sources::bytes(&w.path(asset)?, 50_000_000)?;
    ensure!(hash(&raw) == digest, "Source hash mismatch: {asset}");
    sources::verified_passages(w, source, &raw)
}

pub fn list(w: &Workspace, args: &Value) -> Result<Value> {
    let offset = args
        .get("offset")
        .map(|v| v.as_u64().context("offset must be a nonnegative integer"))
        .transpose()?
        .unwrap_or(0);
    let limit = args
        .get("limit")
        .map(|v| v.as_u64().context("limit must be an integer"))
        .transpose()?
        .unwrap_or(50);
    ensure!(
        offset <= 100_000 && (1..=100).contains(&limit),
        "Use offset <= 100000 and limit 1 through 100"
    );
    let source = args
        .get("source_id")
        .filter(|v| !v.is_null())
        .map(|v| v.as_str().context("source_id must be a string"))
        .transpose()?;
    let snapshot = args
        .get("snapshot_id")
        .filter(|v| !v.is_null())
        .map(|v| v.as_str().context("snapshot_id must be a string"))
        .transpose()?;
    let prefix = args
        .get("prefix")
        .map(|v| v.as_str().context("prefix must be a string"))
        .transpose()?
        .unwrap_or("");
    let r = Records::load(w)?;
    let Some(id) = source else {
        ensure!(
            snapshot.is_none() && prefix.is_empty(),
            "Choose source_id before snapshot_id or prefix"
        );
        return Ok(page(r.active.iter().filter(|d|d.kind=="source" || records::repository_key(d).is_ok())
            .map(|d|json!({"id":d.id,"kind":d.kind,"path":d.path,"title":d.title,"latest_snapshot":d.metadata.get("latest_snapshot"),"content_read":false})).collect(),offset as usize,limit as usize,"sources"));
    };
    records::lookup_id(id)?;
    let d = r.by_id(id)?;
    let mut files = vec![];
    let mut problems = vec![];
    let mut selected_snapshot = None;
    let mut repo_id = None;
    let mut capture = Value::Null;
    match d.kind.as_str() {
        "source" => {
            ensure!(
                snapshot.is_none(),
                "snapshot_id applies only to repository records"
            );
            let (asset, expected) = material_asset(d)?;
            files.push(file(w, asset, "original", Some(expected))?);
            let extracted = format!("01_Sources/Extracted/{id}.md");
            // A missing extraction is an explicit gap, not permission to hide
            // a linked path or publish a preview of an unverified original.
            let safe = w.path(&extracted)?;
            if safe.exists() {
                files.push(file(w, &extracted, "extraction", None)?);
            } else {
                problems.push(format!("Extraction unavailable: {extracted}"));
            }
            if d.metadata["extraction_status"] != "text_extracted" {
                problems.push("Review the original for missing visual/layout content and the recorded extraction status.".into());
            }
        }
        "repository" => {
            let rid = records::repository_key(d)?;
            let sid = snapshot
                .or_else(|| d.metadata["latest_snapshot"].as_str())
                .context("No captured snapshot; run pm sync with the registered repo_id first")?;
            let m = sources::manifest(w, rid, sid)?;
            selected_snapshot = Some(sid);
            repo_id = Some(rid);
            capture = json!({"manifest_path":format!("03_Systems/Snapshots/{sid}/manifest.json"),
                "revision":m["revision"],"dirty":m["dirty"],"captured_at":m["captured_at"],
                "skipped_count":m["skipped"].as_array().map(Vec::len),
                "missing_root_count":m["missing_roots"].as_array().map(Vec::len),
                "openwiki_active_run":m["openwiki_active_run"],"claims_validation":"not_performed"});
            if m["skipped"].as_array().is_some_and(|a| !a.is_empty())
                || m["missing_roots"].as_array().is_some_and(|a| !a.is_empty())
                || m["openwiki_active_run"] == true
            {
                problems.push("Captured scope has skipped/missing files or an active OpenWiki run; inspect the returned manifest_path before claiming completeness.".into());
            }
            for (path, sha) in m["files"]
                .as_object()
                .context("Snapshot file mapping missing")?
            {
                // Manifest verification covers all captured files, including
                // paths outside the selected page or prefix.
                files.push(json!({"path":format!("03_Systems/Snapshots/{sid}/files/{path}"),"source_path":path,"kind":"snapshot_file","sha256":sha}));
            }
        }
        _ => anyhow::bail!("Choose a registered source or repository ID from the source inventory"),
    }
    files.retain(|f| {
        f["source_path"]
            .as_str()
            .or_else(|| f["path"].as_str())
            .is_some_and(|p| p.starts_with(prefix))
    });
    let mut result = page(files, offset as usize, limit as usize, "files");
    result["source_id"] = json!(id);
    result["source_note"] = json!(d.path);
    result["repo_id"] = json!(repo_id);
    result["snapshot_id"] = json!(selected_snapshot);
    result["snapshot"] = capture;
    result["extraction_status"] = d
        .metadata
        .get("extraction_status")
        .cloned()
        .unwrap_or(Value::Null);
    result["problems"] = json!(problems);
    result["next_step"] = json!(
        "Read relevant returned paths with read_document; listing or reading a source note does not inspect source content. Request missing material when it is unavailable."
    );
    Ok(result)
}
