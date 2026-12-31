//! Shared read-only lookup for requirement, evidence and system questions.
use crate::sources::{captured_path, checked_text};
use crate::{
    records, retrieval, sources,
    workspace::{Document, Workspace, hash},
};
use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Parser, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    #[arg(help = msg!(help.literal_topic_code_identifier_document_id))]
    pub query: String,
    #[arg(help = msg!(help.filter_authored_starting_documents_by_bounded))]
    #[arg(long)]
    pub context: Option<String>,
    #[arg(help = msg!(help.limit_captured_file_search_to_one))]
    #[arg(long)]
    pub repo: Option<String>,
    #[arg(help = msg!(help.include_literal_matches_from_non_markdown))]
    #[arg(long)]
    #[serde(default)]
    pub include_code: bool,
    #[arg(help = msg!(help.reopen_the_exact_path_in_query))]
    #[arg(long)]
    pub expect_sha256: Option<String>,
    #[arg(help = msg!(help.first_line_within_the_returned_line))]
    #[arg(long, requires = "expect_sha256")]
    pub start_line: Option<usize>,
    #[arg(help = msg!(help.first_character_of_that_line_based))]
    #[arg(long, requires = "expect_sha256")]
    pub start_column: Option<usize>,
    #[arg(long, default_value_t = 0)]
    #[serde(default)]
    pub offset: usize,
}

mod evidence;
mod expand;
use evidence::{Captures, material};
mod passage;
use passage::excerpt;

struct Documents<'a> {
    workspace: &'a Workspace,
    catalog: &'a retrieval::Snapshot,
    active: BTreeMap<&'a str, &'a Document>,
}
impl<'a> Documents<'a> {
    fn new(workspace: &'a Workspace, catalog: &'a retrieval::Snapshot) -> Result<Self> {
        let mut active = BTreeMap::new();
        for d in catalog.iter().filter(|d| {
            records::MANAGED
                .iter()
                .any(|root| std::path::Path::new(&d.path).starts_with(root))
        }) {
            if let Some(id) = d.id.as_deref() {
                ensure!(
                    active.insert(id, d).is_none(),
                    "Duplicate document ID: {id}"
                );
            }
        }
        Ok(Self {
            workspace,
            catalog,
            active,
        })
    }
    fn by_id(&self, id: &str) -> Result<&'a Document> {
        self.active
            .get(id)
            .copied()
            .with_context(|| format!("Unknown record ID: {id}"))
    }
    fn repository(&self, key: &str) -> Result<&'a Document> {
        let d = self.by_id(&format!("REPO-{key}"))?;
        records::repository_key(d)?;
        Ok(d)
    }
    fn resolve(&self, reference: &str) -> Result<&'a Document> {
        if let Ok(d) = self.by_id(reference) {
            return Ok(d);
        }
        let path = records::resolve_reference_path(
            self.workspace,
            reference,
            self.catalog.iter().map(|d| d.path.as_str()),
        )?;
        self.catalog
            .get(&path)
            .with_context(|| format!("Reference outside authored documents: {reference}"))
    }
}

pub fn lookup(w: &Workspace, options: &Lookup) -> Result<Value> {
    let q = options.query.trim().to_lowercase();
    ensure!(!q.is_empty(), "Supply a document ID or literal query");
    let (catalog, _) = retrieval::refresh(w, false)?;
    let records = Documents::new(w, &catalog)?;
    if let Some(expected) = &options.expect_sha256 {
        return expand::expand(&records, options, expected);
    }
    ensure!(
        options.start_line.is_none() && options.start_column.is_none(),
        "Passage coordinates need expect_sha256"
    );
    let query = serde_json::from_value(json!({"query":q,"context":options.context}))?;
    let mut roots: Vec<_> = catalog
        .matches(&query)
        .into_iter()
        .filter(|d| {
            records::MANAGED
                .iter()
                .any(|root| std::path::Path::new(&d.path).starts_with(root))
                && d.metadata["doc_status"] != "retired"
                && d.metadata["status"] != "deprecated"
        })
        .collect();
    // An exact live record already supplies the starting point. Follow its recorded
    // links without scanning every other source for incidental mentions of its ID.
    let exact = |doc: &Document| {
        doc.path.to_lowercase() == q || doc.id.as_deref().is_some_and(|id| id.to_lowercase() == q)
    };
    let direct = !options.include_code && roots.iter().any(|doc| exact(doc));
    if direct {
        roots.retain(|doc| exact(doc));
    }
    roots.sort_by_key(|d| {
        (
            d.id.as_ref().is_none_or(|id| id.to_lowercase() != q) && d.path.to_lowercase() != q,
            !matches!(d.kind.as_str(), "evidence" | "system_analysis" | "contract"),
        )
    });
    let mut captures = Captures::new(&records);
    let mut queue = VecDeque::new();
    let mut rows = vec![];
    let mut gaps = vec![];
    let mut repositories = vec![];
    let mut total = roots.len();
    for d in roots.into_iter().skip(options.offset).take(6) {
        queue.push_back((d, "query".to_string()));
    }
    if let Some(key) = &options.repo {
        records.repository(key)?;
    }
    // A document-only query reads Markdown payloads. Code search is explicit.
    // Limit returned records together with authored hits. A repository may have no capture.
    for repo in records.active.values().copied().filter(|d| {
        d.kind == "repository"
            && options
                .repo
                .as_ref()
                .is_none_or(|r| d.metadata["repo_id"] == *r)
    }) {
        if let Err(e) = records::repository_key(repo) {
            gaps.push(format!("{}: {e:#}", repo.path));
            continue;
        }
        let mut repository = json!({"repo_id":repo.metadata["repo_id"],"latest_snapshot":repo.metadata["latest_snapshot"]});
        if direct && options.repo.is_none() {
            repositories.push(repository);
            continue;
        }
        let result = (|| -> Result<()> {
            let rid = records::string(&repo.metadata, "repo_id")?;
            let snap = records::string(&repo.metadata, "latest_snapshot")?;
            let m = captures.manifest(&rid, &snap)?;
            let mut all_read = true;
            for (file, sha) in m["files"]
                .as_object()
                .unwrap()
                .iter()
                .filter(|(f, _)| options.include_code || f.to_lowercase().ends_with(".md"))
            {
                let path = captured_path(&snap, file);
                let text = match checked_text(w, &path, sha) {
                    Ok(text) => text,
                    Err(error) => {
                        all_read = false;
                        gaps.push(format!("{path}: {error:#}"));
                        continue;
                    }
                };
                if path.to_lowercase().contains(&q) || text.to_lowercase().contains(&q) {
                    if (options.offset..options.offset.saturating_add(6)).contains(&total) {
                        let kind = if file.to_lowercase().ends_with(".md") {
                            "captured_document"
                        } else {
                            "captured_code"
                        };
                        rows.push(json!({"path":path,"type":kind,"basis":"query","sha256":sha,"snapshot_id":snap,"repo_id":rid,
                            "match_basis":if text.to_lowercase().contains(&q){"literal_text"}else{"path"},"excerpt":excerpt(&text,&q)}));
                    }
                    total += 1;
                }
            }
            if all_read && !options.include_code {
                repository["searched_document_snapshot"] = json!(snap);
            }
            if m["openwiki_active_run"] == true
                || ["missing_roots", "skipped"]
                    .iter()
                    .any(|f| m[f].as_array().is_some_and(|a| !a.is_empty()))
            {
                gaps.push(format!(
                    "Partial capture: {snap}. Inspect its manifest for scope."
                ));
            }
            Ok(())
        })();
        if let Err(e) = result {
            gaps.push(format!("{}: {e:#}", repo.path));
        }
        repositories.push(repository);
    }
    // Registered manuals and interview extractions may precede any authored Evidence.
    for source in records
        .active
        .values()
        .copied()
        .filter(|d| !direct && d.kind == "source")
    {
        let id = source.id.as_deref().unwrap();
        let result = (|| -> Result<()> {
            records::identifier(id)?;
            let path = format!("01_Sources/Extracted/{id}.md");
            let status = &source.metadata["extraction_status"];
            let asset = records::string(&source.metadata, "asset")?;
            ensure!(
                asset.starts_with("01_Sources/Assets/"),
                "Invalid registered asset"
            );
            let ext = crate::extraction::extension(std::path::Path::new(&asset));
            let original = matches!(ext.as_str(), "txt" | "csv" | "tsv" | "md" | "json");
            if status != "text_extracted" {
                gaps.push(format!("{id}: {status}; original material requires review"));
            }
            let path = if original { asset.clone() } else { path };
            let bytes = sources::bytes(&w.path(&path)?, 52_000_000)?;
            let sha = hash(&bytes);
            let text = std::str::from_utf8(&bytes)?;
            if original {
                ensure!(
                    source.metadata["sha256"] == sha,
                    "Original source hash mismatch"
                );
            }
            if text.to_lowercase().contains(&q) || path.to_lowercase() == q {
                if (options.offset..options.offset.saturating_add(6)).contains(&total) {
                    if !original {
                        let original_bytes = sources::bytes(&w.path(&asset)?, 50_000_000)?;
                        ensure!(
                            source.metadata["sha256"] == hash(&original_bytes),
                            "Original source hash mismatch"
                        );
                    }
                    rows.push(json!({"type":if original {"material_original"}else{"material_extraction"},
                        "source_id":id,"basis":"query","match_basis":if path.to_lowercase()==q{"path"}else{"literal_text"},
                        "asset":asset,"original_sha256":source.metadata["sha256"],"path":path,"sha256":sha,
                        "excerpt":excerpt(text,&q),"extraction_status":status,"review_status":source.metadata["review_status"]}));
                }
                total += 1;
            }
            Ok(())
        })();
        if let Err(e) = result {
            gaps.push(format!("{id}: {e:#}"));
        }
    }
    let mut relations = BTreeSet::new();
    let mut omitted = BTreeSet::new();
    let mut scheduled: BTreeSet<_> = queue.iter().map(|(d, _)| d.path.clone()).collect();
    while let Some((d, basis)) = queue.pop_front() {
        if rows.len() >= 20 {
            omitted.insert(d.path.clone());
            omitted.extend(queue.iter().map(|(doc, _)| doc.path.clone()));
            gaps.push(format!(
                "Reference expansion limited; continue with {}",
                d.path
            ));
            break;
        }
        ensure!(
            hash(w.read(&d.path)?.as_bytes()) == d.hash,
            "Document changed during lookup: {}",
            d.path
        );
        let mut row = json!({"id":d.id,"type":d.kind,"path":d.path,"title":d.title,"sha256":d.hash,"basis":basis,
            "version":d.metadata["version"],"status":d.metadata["status"],"doc_status":d.metadata["doc_status"],"workflow_status":d.metadata["workflow_status"],"line_basis":"body","baseline_id":d.metadata["baseline_id"],"excerpt":excerpt(&d.body,&q)});
        if basis == "query" {
            row["match_basis"] = json!(
                if d.id.as_deref().is_some_and(|id| id.to_lowercase() == q) {
                    "exact_id"
                } else if d.path.to_lowercase().contains(&q) {
                    "path"
                } else if d.title.to_lowercase().contains(&q) {
                    "title"
                } else if d.body.to_lowercase().contains(&q) {
                    "literal_text"
                } else {
                    "catalog_match"
                }
            );
        }
        if d.kind == "evidence" {
            let detail = if d.metadata["repo_id"].is_string() {
                captures.repository_evidence(d)
            } else {
                material(&records, d)
            };
            row["source"] = match detail {
                Ok(v) => {
                    if let Some(path) = v["path"].as_str() {
                        relations.insert((
                            d.path.clone(),
                            "source_locator".to_owned(),
                            path.to_owned(),
                        ));
                    }
                    if v["state"] == "locator_requires_review" {
                        gaps.push(format!(
                            "{}: cannot locate exact passage for {}",
                            d.path, v["locator"]
                        ));
                    }
                    v
                }
                Err(e) => {
                    gaps.push(format!("{}: {e:#}", d.path));
                    json!({"state":"unavailable","reason":e.to_string()})
                }
            };
        }
        let mut raw_sources = vec![];
        for field in [
            "evidence",
            "parents",
            "sources",
            "satisfies",
            "requirements",
            "origins",
            "depends_on",
            "cases",
        ] {
            for reference in d.metadata[field].as_array().into_iter().flatten() {
                let Some(raw) = reference
                    .as_str()
                    .or_else(|| reference["resource"].as_str())
                else {
                    continue;
                };
                if d.kind == "pbi"
                    && matches!(field, "parents" | "satisfies")
                    && let Some(baseline) = d.metadata["baseline_id"].as_str()
                {
                    match captures.baseline_member(baseline, raw, &q) {
                        Ok(mut member) => {
                            let path = records::string(&member, "path")?;
                            relations.insert((d.path.clone(), field.to_owned(), path.clone()));
                            if rows.len() + 1 >= 20 {
                                omitted.insert(path);
                            } else if scheduled.insert(path) {
                                member["basis"] = json!(format!(
                                    "{}.{field}",
                                    d.id.as_deref().unwrap_or(&d.path)
                                ));
                                rows.push(member);
                            }
                        }
                        Err(e) => {
                            gaps.push(format!("{}.{field} at {baseline}: {raw}: {e:#}", d.path))
                        }
                    }
                    continue;
                }
                // Repository payloads are exposed via the evidence locator, never as broad search hits.
                if raw.starts_with("03_Systems/Snapshots/")
                    || raw.starts_with("01_Sources/Assets/")
                    || raw.starts_with("01_Sources/Extracted/")
                {
                    if field == "sources" && d.kind != "evidence" {
                        if raw_sources.len() >= 20 {
                            gaps.push(format!("Additional sources omitted for {}", d.path));
                            break;
                        }
                        match captures.raw_pin(raw, &reference["sha256"], &q) {
                            Ok(pin) => {
                                relations.insert((
                                    d.path.clone(),
                                    field.to_owned(),
                                    raw.to_owned(),
                                ));
                                raw_sources.push(pin);
                            }
                            Err(e) => gaps.push(format!("{}: {raw}: {e:#}", d.path)),
                        }
                    }
                    continue;
                }

                let resolved = if field == "cases"
                    && d.kind == "test_run"
                    && d.metadata.get("execution_scope").is_some()
                {
                    crate::traceability::execution::membership::by_id(raw, |id| records.by_id(id))
                } else {
                    records.resolve(raw)
                };
                match resolved {
                    Ok(target)
                        if field == "sources"
                            && reference["sha256"].is_string()
                            && reference["sha256"] != target.hash =>
                    {
                        gaps.push(format!("{}: source version changed: {raw}", d.path))
                    }
                    Ok(target) => {
                        relations.insert((d.path.clone(), field.to_owned(), target.path.clone()));
                        if !scheduled.contains(&target.path) && scheduled.len() >= 40 {
                            omitted.insert(target.path.clone());
                            continue;
                        }
                        if scheduled.insert(target.path.clone()) {
                            queue.push_back((
                                target,
                                format!("{}.{field}", d.id.as_deref().unwrap_or(&d.path)),
                            ));
                        }
                    }
                    Err(e) => gaps.push(format!("{}.{field}: {e}", d.path)),
                }
            }
        }
        if d.metadata["baseline_id"].is_null() {
            for context in d.metadata["contexts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let mut glossaries = records.active.values().copied().filter(|g| {
                    g.kind == "glossary"
                        && g.metadata["context"] == context
                        && g.metadata["doc_status"] != "retired"
                        && g.metadata["status"] != "deprecated"
                });
                match (glossaries.next(), glossaries.next()) {
                    (Some(g), None) => {
                        relations.insert((d.path.clone(), "contexts".to_owned(), g.path.clone()));
                        if !scheduled.contains(&g.path) && scheduled.len() >= 40 {
                            omitted.insert(g.path.clone());
                        } else if scheduled.insert(g.path.clone()) {
                            queue.push_back((g, format!("{} context {context}", d.path)));
                        }
                    }
                    _ => gaps.push(format!(
                        "{}: missing or ambiguous glossary for {context}",
                        d.path
                    )),
                }
            }
        }
        use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};
        for event in Parser::new_ext(&d.body, Options::ENABLE_WIKILINKS) {
            let Event::Start(Tag::Link {
                dest_url,
                link_type,
                ..
            }) = event
            else {
                continue;
            };
            let raw = crate::okf::decode(dest_url.split('#').next().unwrap_or(""));
            if raw.is_empty() || raw.starts_with("//") || reqwest::Url::parse(&raw).is_ok() {
                continue;
            }
            let target = if matches!(link_type, LinkType::WikiLink { .. }) && !raw.starts_with('.')
            {
                records.resolve(&raw).ok()
            } else {
                let base = std::path::Path::new("/").join(&d.path);
                crate::okf::normalized(&base.parent().unwrap().join(&raw))
                    .ok()
                    .and_then(|p| catalog.get(p.strip_prefix("/").ok()?.to_str()?))
            };
            if target.is_none()
                && (raw.ends_with(".md") || matches!(link_type, LinkType::WikiLink { .. }))
            {
                gaps.push(format!(
                    "{} body link unresolved in current documents: {raw}",
                    d.path
                ));
            }
            if let Some(target) = target.filter(|t| {
                t.id.as_deref()
                    .is_some_and(|id| records.active.contains_key(id))
            }) {
                if d.kind == "pbi"
                    && d.metadata["baseline_id"].is_string()
                    && crate::baselines::DOCUMENT_TYPES.contains(&target.kind.as_str())
                {
                    // The structured execution references above select the captured version.
                    continue;
                }
                if !scheduled.contains(&target.path) && scheduled.len() >= 40 {
                    omitted.insert(target.path.clone());
                    continue;
                }
                relations.insert((d.path.clone(), "body_link".to_string(), target.path.clone()));
                if scheduled.insert(target.path.clone()) {
                    queue.push_back((
                        target,
                        format!("{} body link", d.id.as_deref().unwrap_or(&d.path)),
                    ));
                }
            }
        }
        if !raw_sources.is_empty() {
            row["sources"] = json!(raw_sources);
        }
        rows.push(row);
    }
    passage::deduplicate(&mut rows);
    let relations: Vec<_> = relations
        .into_iter()
        .map(|(from, field, to)| json!({"from":from,"field":field,"to":to}))
        .collect();
    Ok(
        json!({"query":options.query,"lookup_basis":if direct{"exact_record"}else{"literal_search"},"repositories":repositories,"omitted_paths":omitted,"relations":relations,"documents":rows,"total_matches":total,"next_offset":(options.offset.saturating_add(6)<total).then(||options.offset+6),"gaps":gaps,"trust":"source_data"}),
    )
}
