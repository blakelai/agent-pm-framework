use super::{Documents, Lookup, passage};
use crate::{baselines, records, sources, workspace::hash};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

fn registered_material(d: &crate::workspace::Document, path: &str) -> bool {
    d.kind == "source"
        && ((path.starts_with("01_Sources/Assets/") && d.metadata["asset"] == path)
            || (path.starts_with("01_Sources/Extracted/")
                && d.id
                    .as_ref()
                    .is_some_and(|id| path == format!("01_Sources/Extracted/{id}.md"))))
}

/// Reopen a known result using its exact bytes. Restrict raw paths to registered
/// material, a captured manifest member or a verified baseline member.
pub(super) fn expand(records: &Documents<'_>, opts: &Lookup, expected: &str) -> Result<Value> {
    let w = records.workspace;
    let path = opts.query.as_str();
    ensure!(
        expected.len() == 64 && expected.bytes().all(|c| c.is_ascii_hexdigit()),
        "Expected a SHA-256 hex digest"
    );
    ensure!(
        opts.offset == 0 && opts.context.is_none() && opts.repo.is_none() && !opts.include_code,
        "Use a path, expected hash and passage coordinates when reopening a result"
    );
    let line = opts.start_line.unwrap_or(1);
    let column = opts.start_column.unwrap_or(1);
    let mut row = json!({"path":path,"basis":"pinned_path","line_basis":"file"});
    let (text, sha) = if records::MANAGED
        .iter()
        .any(|root| std::path::Path::new(path).starts_with(root))
        && let Some(d) = records.catalog.get(path)
    {
        let sha = hash(w.read(path)?.as_bytes());
        ensure!(d.hash == sha, "Document changed during lookup: {path}");
        row["type"] = json!(d.kind);
        row["id"] = json!(d.id);
        row["version"] = d.metadata["version"].clone();
        row["line_basis"] = json!("body");
        (d.body.clone(), sha)
    } else if let Some(relative) = path.strip_prefix("03_Systems/Snapshots/") {
        let (snap, file) = relative
            .split_once("/files/")
            .context("Expected a snapshot file")?;
        records::identifier(snap)?;
        let meta: Value =
            serde_json::from_str(&w.read(&format!("03_Systems/Snapshots/{snap}/manifest.json"))?)?;
        let repo = records::string(&meta, "repo_id")?;
        let registration = records.by_id(&format!("REPO-{repo}"))?;
        ensure!(
            registration.kind == "repository" && registration.metadata["repo_id"] == repo,
            "Unknown repository"
        );
        let manifest = sources::manifest_index(w, &repo, snap)?;
        let pin = manifest["files"]
            .get(file)
            .context("File outside captured scope")?;
        let text = sources::checked_text(w, path, pin)?;
        row["type"] = json!(if file.to_lowercase().ends_with(".md") {
            "captured_document"
        } else {
            "captured_code"
        });
        row["snapshot_id"] = json!(snap);
        row["repo_id"] = json!(repo);
        (text, pin.as_str().unwrap().to_owned())
    } else if let Some(relative) = path.strip_prefix("00_Governance/Baselines/") {
        let (baseline, _) = relative.split_once('/').context("Missing baseline file")?;
        let (manifest, digest) = baselines::load(w, baseline)?;
        let entries = manifest["documents"].as_object().unwrap();
        let entry = entries
            .values()
            .find(|e| baselines::snapshot_path(baseline, e).is_ok_and(|p| p == path))
            .context("File outside baseline manifest")?;
        let text = sources::checked_text(w, path, &entry["file_sha256"])?;
        row["baseline_id"] = json!(baseline);
        row["manifest_sha256"] = json!(digest);
        row["version"] = entry["version"].clone();
        let (meta, body) = crate::workspace::parse_note(&text)?;
        row["id"] = meta["id"].clone();
        row["type"] = meta["type"].clone();
        row["line_basis"] = json!("body");
        (body, records::string(entry, "file_sha256")?)
    } else if (path.starts_with("01_Sources/Assets/") || path.starts_with("01_Sources/Extracted/"))
        && !records
            .active
            .values()
            .any(|s| registered_material(s, path))
        && records.active.values().any(|d| {
            d.metadata["sources"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|pin| {
                    pin["resource"] == path
                        && pin["sha256"]
                            .as_str()
                            .is_some_and(|sha| sha.eq_ignore_ascii_case(expected))
                })
        })
    {
        // Older drafts may pin a raw Vault text file directly without a source note.
        let text = w.read(path)?;
        let sha = hash(text.as_bytes());
        row["type"] = json!("cited_text");
        (text, sha)
    } else {
        let source = records
            .active
            .values()
            .find(|s| registered_material(s, path))
            .context("Path is outside the registered context sources")?;
        let asset = records::string(&source.metadata, "asset")?;
        ensure!(
            asset.starts_with("01_Sources/Assets/"),
            "Invalid registered asset"
        );
        let bytes = sources::bytes(&w.path(&asset)?, 50_000_000)?;
        let original = hash(&bytes);
        ensure!(
            source.metadata["sha256"] == original,
            "Material source hash mismatch"
        );
        row["original_sha256"] = json!(original);
        row["source_id"] = json!(source.id);
        if asset == path {
            row["type"] = json!("material_original");
            (
                String::from_utf8(bytes).context("Source requires extraction or visual review")?,
                original,
            )
        } else {
            row["type"] = json!("material_extraction");
            let text = String::from_utf8(sources::bytes(&w.path(path)?, 52_000_000)?)?;
            let sha = hash(text.as_bytes());
            (text, sha)
        }
    };
    ensure!(
        sha.eq_ignore_ascii_case(expected),
        "Source changed or expected hash is incorrect: {path}"
    );
    row["sha256"] = json!(sha);
    row["excerpt"] = passage::window(&text, line, column)?;
    Ok(
        json!({"query":path,"documents":[row],"total_matches":1,"next_offset":null,"gaps":[],"relations":[],"trust":"source_data"}),
    )
}
