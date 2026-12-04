use super::{Documents, excerpt, passage};
use crate::{
    records, sources,
    sources::{captured_path, checked_text},
    workspace::{Document, hash},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Captures<'a> {
    records: &'a Documents<'a>,
    manifests: BTreeMap<(String, String), Value>,
    baselines: BTreeMap<String, (Value, String)>,
}
impl<'a> Captures<'a> {
    pub(super) fn new(records: &'a Documents<'a>) -> Self {
        Self {
            records,
            manifests: BTreeMap::new(),
            baselines: BTreeMap::new(),
        }
    }

    pub(super) fn manifest(&mut self, repo: &str, snapshot: &str) -> Result<&Value> {
        let key = (repo.to_owned(), snapshot.to_owned());
        if !self.manifests.contains_key(&key) {
            let m = sources::manifest_index(self.records.workspace, repo, snapshot)?;
            self.manifests.insert(key.clone(), m);
        }
        Ok(&self.manifests[&key])
    }
    pub(super) fn baseline_member(
        &mut self,
        baseline: &str,
        reference: &str,
        query: &str,
    ) -> Result<Value> {
        let w = self.records.workspace;
        if !self.baselines.contains_key(baseline) {
            self.baselines
                .insert(baseline.to_owned(), crate::baselines::load(w, baseline)?);
        }
        let (manifest, manifest_sha) = &self.baselines[baseline];
        let name = reference
            .trim_start_matches("[[")
            .trim_end_matches("]]")
            .split(['|', '#'])
            .next()
            .unwrap_or("");
        let members = manifest["documents"]
            .as_object()
            .context("Missing baseline members")?;
        let mut matching = members.iter().filter(|(id, e)| {
            let path = e["path"].as_str().unwrap_or("");
            id.as_str() == name || path == name || path.strip_suffix(".md") == Some(name)
        });
        let (id, e) = matching
            .next()
            .context("Reference absent from execution baseline")?;
        ensure!(matching.next().is_none(), "Ambiguous baseline reference");
        let path = crate::baselines::snapshot_path(baseline, e)?;
        let text = checked_text(w, &path, &e["file_sha256"])?;
        let (meta, body) = crate::workspace::parse_note(&text)?;
        Ok(
            json!({"id":id,"type":meta["type"],"title":meta["title"],"version":e["version"],
            "path":path,"sha256":e["file_sha256"],"baseline_id":baseline,"manifest_sha256":manifest_sha,
            "line_basis":"body","excerpt":excerpt(&body,query)}),
        )
    }
    pub(super) fn raw_pin(&mut self, path: &str, sha: &Value, query: &str) -> Result<Value> {
        let w = self.records.workspace;
        let text = checked_text(w, path, sha)?;
        let snippet = excerpt(&text, query);
        let Some(capture) = path.strip_prefix("03_Systems/Snapshots/") else {
            return Ok(
                json!({"path":path,"sha256":sha,"state":"matches_cited_bytes","excerpt":snippet}),
            );
        };
        let (snap, file) = capture
            .split_once("/files/")
            .context("Expected a captured file path")?;
        let manifest: Value =
            serde_json::from_str(&w.read(&format!("03_Systems/Snapshots/{snap}/manifest.json"))?)?;
        let repo = records::string(&manifest, "repo_id")?;
        ensure!(
            self.manifest(&repo, snap)?["files"].get(file) == Some(sha),
            "Citation differs from snapshot manifest"
        );
        let registration = self.records.by_id(&format!("REPO-{repo}"))?;
        let latest = records::string(&registration.metadata, "latest_snapshot")?;
        let matches = self.manifest(&repo, &latest)?["files"].get(file) == Some(sha);
        if matches && latest != snap {
            checked_text(w, &captured_path(&latest, file), sha)?;
        }
        Ok(
            json!({"path":path,"sha256":sha,"pinned_snapshot":snap,"latest_snapshot":latest,
            "state":if matches {"matches_latest_capture"}else{"changed_or_missing"},"excerpt":snippet}),
        )
    }
    pub(super) fn repository_evidence(&mut self, d: &Document) -> Result<Value> {
        let m = &d.metadata;
        let repo = records::string(m, "repo_id")?;
        let registered = self.records.by_id(&format!("REPO-{repo}"))?;
        let latest = records::string(&registered.metadata, "latest_snapshot")?;
        let snap = records::string(m, "snapshot_id")?;
        let file = records::string(m, "source_path")?;
        let w = self.records.workspace;
        let prefix = format!("03_Systems/Snapshots/{snap}/files/");
        let mut pins = BTreeMap::from([(file.clone(), m["source_sha256"].clone())]);
        if m.get("x-pm-research-plan").is_some() {
            let plan: crate::research::Plan =
                serde_json::from_value(m["x-pm-research-plan"].clone())?;
            ensure!(
                plan.repo_id == repo && plan.snapshot_id == snap && !plan.files.is_empty(),
                "Inconsistent research scope"
            );
            for link in m["sources"].as_array().context("Missing research pins")? {
                let file = link["resource"]
                    .as_str()
                    .and_then(|p| p.strip_prefix(&prefix))
                    .context("Research pin outside snapshot")?;
                pins.insert(file.to_owned(), link["sha256"].clone());
            }
            ensure!(
                plan.files.iter().cloned().collect::<BTreeSet<_>>()
                    == pins.keys().cloned().collect(),
                "Research scope and pins differ"
            );
        }
        let pinned = self.manifest(&repo, &snap)?;
        ensure!(
            pinned["revision"] == m["revision"] && pinned["dirty"] == m["dirty"],
            "Evidence revision differs from its manifest"
        );
        ensure!(
            pins.get(&file) == Some(&m["source_sha256"]),
            "Conflicting primary file hashes"
        );
        let mut located = Value::Null;
        for (name, sha) in &pins {
            ensure!(
                sha.is_string() && pinned["files"].get(name) == Some(sha),
                "Invalid evidence pin: {name}"
            );
            let text = checked_text(w, &captured_path(&snap, name), sha)?;
            if name == &file {
                located =
                    line_excerpt(&text, m["locator"].as_str().unwrap_or("")).unwrap_or_default();
            }
        }
        let current = self.manifest(&repo, &latest)?;
        if latest != snap {
            for (file, sha) in &pins {
                if current["files"].get(file) == Some(sha) {
                    checked_text(w, &captured_path(&latest, file), sha)?;
                }
            }
        }
        let changed: Vec<_> = pins
            .iter()
            .filter(|(file, sha)| current["files"].get(file.as_str()) != Some(sha))
            .map(|(f, _)| f)
            .collect();
        Ok(
            json!({"state":if changed.is_empty() {"matches_latest_capture"}else{"changed_or_missing"},
            "pinned_snapshot":snap,"latest_snapshot":latest,"changed_files":changed,"locator":m["locator"],"path":captured_path(&snap,&file),"source_path":m["source_path"],"source_sha256":m["source_sha256"],"excerpt":located,"assertion_type":m["assertion_type"]}),
        )
    }
}

pub(super) fn material(records: &Documents, d: &Document) -> Result<Value> {
    let m = &d.metadata;
    let source = records.by_id(&records::string(m, "source_id")?)?;
    let asset = records::string(&source.metadata, "asset")?;
    ensure!(
        source.kind == "source" && asset.starts_with("01_Sources/Assets/"),
        "Invalid material source"
    );
    let bytes = sources::bytes(&records.workspace.path(&asset)?, 50_000_000)?;
    let sha = hash(&bytes);
    ensure!(
        m["source_sha256"] == sha && source.metadata["sha256"] == sha,
        "Material source version mismatch"
    );
    let locator = records::string(m, "locator")?;
    let mut result = json!({"asset":asset,"path":asset,"sha256":sha,"source_id":source.id,"review_status":source.metadata["review_status"],"assertion_type":m["assertion_type"],"locator":locator,"state":"locator_requires_review"});
    if let Ok(text) = std::str::from_utf8(&bytes)
        && let Some(excerpt) = line_excerpt(text, &locator)
    {
        result["state"] = json!("located");
        result["excerpt"] = excerpt;
    }
    if result["state"] == "locator_requires_review" && section_locator(&locator) {
        let path = format!(
            "01_Sources/Extracted/{}.md",
            source.id.as_deref().context("Missing source ID")?
        );
        let bytes = sources::bytes(&records.workspace.path(&path)?, 52_000_000)?;
        let extraction = std::str::from_utf8(&bytes)?;
        let heading = format!("## {locator}");
        let mut headings = extraction
            .lines()
            .enumerate()
            .filter(|(_, line)| *line == heading);
        if let Some((index, _)) = headings.next()
            && headings.next().is_none()
        {
            let section = extraction
                .lines()
                .skip(index + 1)
                .take_while(|line| !line.strip_prefix("## ").is_some_and(section_locator));
            let mut start = index + 2;
            let mut lines = section.peekable();
            while lines.peek().is_some_and(|line| line.trim().is_empty()) {
                lines.next();
                start += 1;
            }
            let sample = lines.by_ref().take(12).collect::<Vec<_>>().join("\n");
            if !sample.trim().is_empty()
                && !sample.contains("(No text extracted; inspect the original page.)")
            {
                let mut snippet = passage::window(&sample, 1, 1)?;
                snippet["start"] = json!(start);
                snippet["end"] = json!(start + snippet["end"].as_u64().unwrap() as usize - 1);
                // The coordinates identify this section inside the saved extraction.
                snippet.as_object_mut().unwrap().remove("next");
                snippet["truncated"] =
                    json!(snippet["truncated"] == true || lines.next().is_some());
                result["state"] = json!("located_in_extraction");
                result["original_sha256"] = json!(sha);
                result["path"] = json!(path);
                result["sha256"] = json!(hash(&bytes));
                result["extraction_status"] = source.metadata["extraction_status"].clone();
                result["excerpt"] = snippet;
            }
        }
    }
    Ok(result)
}

fn section_locator(label: &str) -> bool {
    label == "document-body"
        || label
            .strip_prefix("slide-")
            .or_else(|| label.strip_prefix("page-"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn line_excerpt(text: &str, locator: &str) -> Option<Value> {
    let (start, end) = locator
        .strip_prefix('L')
        .map(|s| s.split_once("-L").unwrap_or((s, s)))
        .or_else(|| {
            locator
                .strip_suffix('行')?
                .rsplit_once('第')
                .map(|(_, n)| (n, n))
        })?;
    let start = start.trim().parse::<usize>().ok()?;
    let end = end.trim().parse::<usize>().ok()?;
    if start == 0 || end < start || end - start >= 100 {
        return None;
    }
    let lines: Vec<_> = text.lines().skip(start - 1).take(end - start + 1).collect();
    if lines.len() != end - start + 1 {
        return None;
    }
    let joined = lines.join("\n");
    Some(
        json!({"start":start,"end":end,"text":joined.chars().take(1800).collect::<String>(),"truncated":joined.chars().count()>1800}),
    )
}
