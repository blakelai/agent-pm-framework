//! Rebuildable, process-local catalog shared by the browser and Agent.
use crate::workspace::{Document, Workspace, hash};
use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::PathBuf,
    sync::Arc,
    time::SystemTime,
};

#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}
impl Stamp {
    fn read(m: &fs::Metadata) -> Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            len: m.len(),
            modified: m.modified()?,
            #[cfg(unix)]
            identity: (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()),
        })
    }
}

#[derive(Debug)]
struct Entry {
    document: Document,
    stamp: Option<Stamp>,
    text: String,
    id: String,
    path: String,
    title: String,
    run: bool,
    historical: bool,
}
pub(crate) fn has_summary_review(m: &Value) -> bool {
    m["reviewed_by"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
        && m["reviewed_at"]
            .as_str()
            .is_some_and(|s| chrono::DateTime::parse_from_rfc3339(s).is_ok())
}

pub(crate) fn is_run(document: &Document) -> bool {
    document.path.starts_with("90_Agent/Runs/")
        || matches!(document.kind.as_str(), "agent_run" | "agent_run_index")
}

impl Entry {
    fn new(document: Document, stamp: Option<Stamp>) -> Self {
        let m = &document.metadata;
        Self {
            text: format!(
                "{} {} {} {}",
                document.path,
                document.title,
                document.body,
                m["x-pm-research-plan"]["query"].as_str().unwrap_or("")
            )
            .to_lowercase(),
            path: document.path.to_lowercase(),
            id: m["id"].as_str().unwrap_or("").to_lowercase(),
            title: document.title.to_lowercase(),
            run: is_run(&document),
            historical: m["doc_status"] == "retired"
                || m["status"] == "deprecated"
                || (document.kind == "topic_summary" && !has_summary_review(m)),
            document,
            stamp,
        }
    }

    fn rank(&self, query: &str, scope: Scope) -> Option<u8> {
        if scope == Scope::Runs && !self.run {
            return None;
        }
        if !query.is_empty() && (self.id == query || self.path == query) {
            return Some(0);
        }
        if scope == Scope::Current && (self.run || self.historical) {
            return None;
        }
        if self.title == query {
            Some(1)
        } else if query.is_empty() || self.text.contains(query) || self.id.contains(query) {
            Some(2)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot(
    Arc<BTreeMap<String, Arc<Entry>>>,
    Arc<crate::consolidation::Projection>,
);

impl From<Vec<Document>> for Snapshot {
    fn from(docs: Vec<Document>) -> Self {
        let mut snapshot = Self(
            Arc::new(
                docs.into_iter()
                    .map(|d| (d.path.clone(), Arc::new(Entry::new(d, None))))
                    .collect(),
            ),
            Default::default(),
        );
        snapshot.update_reviews();
        snapshot
    }
}

impl Snapshot {
    fn update_reviews(&mut self) {
        self.1 = Arc::new(crate::consolidation::Projection::build(self));
    }
    pub(crate) fn review_state(&self, path: &str) -> Option<&'static str> {
        self.1.states.get(path).copied()
    }
    pub(crate) fn get(&self, path: &str) -> Option<&Document> {
        self.0.get(path).map(|e| &e.document)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Document> {
        self.0.values().map(|e| &e.document)
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn matches(&self, options: &Query) -> Vec<&Document> {
        let query = options.query.trim().to_lowercase();
        // The path-ordered catalog gives each rank a deterministic tie-break.
        let mut ranks = [Vec::new(), Vec::new(), Vec::new()];
        for e in self.0.values() {
            let d = &e.document;
            if options.kind.as_ref().is_some_and(|k| *k != d.kind) {
                continue;
            }
            if let Some(c) = &options.context
                && d.metadata["context"].as_str() != Some(c)
                && !d.metadata["contexts"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|x| x.as_str() == Some(c)))
            {
                continue;
            }
            let representative = if options.scope == Scope::Current && options.kind.is_none() {
                self.1.representative.get(&d.path).and_then(|p| self.get(p))
            } else {
                None
            };
            let scope = if representative.is_some() {
                Scope::History
            } else {
                options.scope
            };
            if let Some(rank) = e.rank(&query, scope) {
                let broad = options.scope == Scope::Current && rank != 0;
                if broad && self.review_state(&d.path).is_some_and(|v| v != "current") {
                    continue;
                }
                let hit = if broad {
                    representative.unwrap_or(d)
                } else {
                    d
                };
                ranks[rank as usize].push(hit);
            }
        }
        if self.1.representative.is_empty() {
            return ranks.into_iter().flatten().collect();
        }
        let mut seen = HashSet::new();
        for rank in &mut ranks {
            rank.sort_by_key(|d| &d.path);
        }
        ranks
            .into_iter()
            .flatten()
            .filter(|d| seen.insert(&d.path))
            .collect()
    }

    pub fn stats(&self, w: &Workspace, files_read: usize) -> Result<Value> {
        let mut kinds = BTreeMap::new();
        let mut runs = 0;
        for e in self.0.values() {
            let (count, bytes) = kinds.entry(&e.document.kind).or_insert((0usize, 0u64));
            *count += 1;
            *bytes += e.stamp.as_ref().context("Missing file metadata")?.len;
            runs += usize::from(e.run);
        }
        let mut runtime_bytes = 0;
        for name in [
            "runtime.sqlite3",
            "runtime.sqlite3-wal",
            "runtime.sqlite3-shm",
        ] {
            match fs::metadata(w.path(&format!(".pm-agent/{name}"))?) {
                Ok(m) => runtime_bytes += m.len(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        let by_type: Vec<_> = kinds
            .into_iter()
            .map(|(kind, (count, bytes))| json!({"type":kind,"count":count,"bytes":bytes}))
            .collect();
        Ok(
            json!({"document_count":self.0.len(),"by_type":by_type,"run_count":runs,"runtime_bytes":runtime_bytes,"files_read":files_read}),
        )
    }
}

#[derive(Debug, Default)]
pub(crate) struct Catalog {
    root: PathBuf,
    snapshot: Snapshot,
}

/// Stage the complete delta before publishing. A failed parse or walk leaves all
/// callers with an error until a fresh scan succeeds. Existing UI snapshots are immutable.
pub fn refresh(w: &Workspace, rebuild: bool) -> Result<(Snapshot, usize)> {
    let mut cache = w
        .catalog
        .lock()
        .map_err(|_| anyhow::anyhow!("Document catalog unavailable"))?;
    let rebuild = rebuild || cache.root != w.root;
    let old = &cache.snapshot.0;
    let mut seen = HashSet::with_capacity(old.len());
    let mut changed = Vec::new();
    w.visit_documents(&[], |path, entry| {
        let stamp = Stamp::read(&entry.metadata()?)?;
        let same =
            !rebuild && cfg!(unix) && old.get(&path).and_then(|e| e.stamp.as_ref()) == Some(&stamp);
        if !same {
            let document = w.load_document(path.clone())?;
            ensure!(
                Stamp::read(&fs::symlink_metadata(w.path(&path)?)?)? == stamp,
                "Document changed while indexing: {path}. Retry the search."
            );
            changed.push((path.clone(), Arc::new(Entry::new(document, Some(stamp)))));
        }
        seen.insert(path);
        Ok(())
    })
    .context("Document catalog refresh failed")?;
    let files_read = changed.len();
    if files_read != 0 || seen.len() != old.len() {
        let map = Arc::make_mut(&mut cache.snapshot.0);
        map.retain(|p, _| seen.contains(p));
        map.extend(changed);
        cache.snapshot.update_reviews();
    }
    cache.root.clone_from(&w.root);
    Ok((cache.snapshot.clone(), files_read))
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    #[default]
    Current,
    History,
    Runs,
}

#[derive(Default, Deserialize, Parser)]
#[serde(default, deny_unknown_fields)]
pub struct Query {
    #[arg(help = msg!(help.literal_text_stable_id_or_vault))]
    #[arg(default_value = "")]
    pub(crate) query: String,
    #[arg(long, value_enum, default_value = "current")]
    pub(crate) scope: Scope,
    #[arg(long)]
    context: Option<String>,
    #[serde(rename = "type")]
    #[arg(long = "type")]
    kind: Option<String>,
    #[arg(long, default_value_t = 0)]
    pub(crate) offset: usize,
    #[arg(long)]
    limit: Option<usize>,
}

impl Query {
    pub(crate) fn page_size(&self) -> Result<usize> {
        let limit = self.limit.unwrap_or(10);
        ensure!((1..=100).contains(&limit), "limit must be 1 through 100");
        Ok(limit)
    }

    // The terminal accepts options followed by one literal phrase, preserving
    // its internal whitespace without interpreting shell quoting or expansions.
    pub(crate) fn terminal(mut text: &str) -> Result<Self> {
        let mut args = vec!["/search"];
        while text.starts_with("--") {
            let (flag, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
            args.push(flag);
            text = rest.trim_start();
            if flag == "--" {
                break;
            }
            if !flag.contains('=') {
                let (value, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
                args.push(value);
                text = rest.trim_start();
            }
        }
        if !text.is_empty() {
            args.push(text);
        }
        let query = Self::try_parse_from(args)?;
        query.page_size()?;
        Ok(query)
    }
}

fn verify(w: &Workspace, d: &Document) -> Result<()> {
    if hash(w.read(&d.path)?.as_bytes()) != d.hash {
        // Even if two changes share a filesystem timestamp, the next scan must
        // reparse this entry. Do not evict a newer snapshot published concurrently.
        let mut cache = w
            .catalog
            .lock()
            .map_err(|_| anyhow::anyhow!("Document catalog unavailable"))?;
        if cache
            .snapshot
            .get(&d.path)
            .is_some_and(|current| current.hash == d.hash)
        {
            Arc::make_mut(&mut cache.snapshot.0).remove(&d.path);
            cache.snapshot.update_reviews();
        }
        anyhow::bail!(
            "Document changed before returning search results: {}. Retry the search.",
            d.path
        );
    }
    Ok(())
}

pub(crate) fn execute(w: &Workspace, tool: &str, args: &Value) -> Result<Value> {
    let (catalog, _) = refresh(w, false)?;
    match tool {
        "list_documents" => Ok(Value::Array(
            catalog
                .iter()
                .map(|d| json!({"path":d.path,"id":d.id,"type":d.kind,"title":d.title}))
                .collect(),
        )),
        "search_documents" => {
            let query = crate::tools::string(args, "query")?.to_lowercase();
            let mut rows = vec![];
            for e in catalog
                .0
                .values()
                .filter(|e| e.text.contains(&query))
                .take(60)
            {
                let d = &e.document;
                verify(w, d)?;
                rows.push(json!({"path":d.path,"title":d.title,"sha256":d.hash}));
            }
            Ok(Value::Array(rows))
        }
        "query_documents_v2" => {
            let options: Query = serde_json::from_value(args.clone())?;
            page(w, &catalog, &options)
        }
        _ => anyhow::bail!("Unknown catalog tool: {tool}"),
    }
}

/// Run a bounded local search using the same contract as the Agent tool.
pub fn search(w: &Workspace, options: &Query) -> Result<Value> {
    page(w, &refresh(w, false)?.0, options)
}

fn page(w: &Workspace, catalog: &Snapshot, options: &Query) -> Result<Value> {
    let limit = options.page_size()?;
    let matches = catalog.matches(options);
    let total = matches.len();
    let mut documents = Vec::new();
    let records = std::cell::OnceCell::new();
    for d in matches.into_iter().skip(options.offset).take(limit) {
        verify(w, d)?;
        let mut row = json!({"path":d.path,"id":d.id,"type":d.kind,"title":d.title,"version":d.metadata["version"],"sha256":d.hash});
        if crate::workspace::report_view(&d.path, &d.metadata) {
            row["view_id"] = d.metadata["id"].clone();
        }
        if crate::draft_lifecycle::editable(&d.metadata)
            && let Some(index) = records.get_or_init(|| crate::records::Records::for_edit(w).ok())
            && let Ok((kind, id)) = index.draft_target(&d.path)
        {
            row["draft_target"] = json!({"kind":kind,"path":d.path,"id":id,"expected_hash":d.hash});
        }
        if let Some(state) = catalog.review_state(&d.path) {
            row["review_state"] = json!(state);
            if state == "current" {
                for source in d.metadata["sources"].as_array().into_iter().flatten() {
                    let src = catalog
                        .get(source["resource"].as_str().context("Missing source path")?)
                        .context("Reviewed source missing")?;
                    verify(w, src)?;
                }
            }
        }
        documents.push(row);
    }
    let end = options.offset.saturating_add(documents.len());
    Ok(
        json!({"schema_version":2,"documents":documents,"total":total,"next_offset":(end < total).then_some(end)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_rejects_an_edit_after_search_and_preserves_a_newer_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::at(dir.path().into());
        let path = "00_Governance/Project.md";
        fs::create_dir(dir.path().join("00_Governance")).unwrap();
        fs::write(w.path(path).unwrap(), "---\ntype: project\n---\nold").unwrap();
        let (old, _) = refresh(&w, false).unwrap();
        let selected = old.get(path).unwrap();
        fs::write(w.path(path).unwrap(), "---\ntype: project\n---\nnew").unwrap();
        assert!(verify(&w, selected).is_err());
        assert!(w.catalog.lock().unwrap().snapshot.is_empty());
        let (new, reads) = refresh(&w, false).unwrap();
        assert_eq!(reads, 1);
        assert!(verify(&w, selected).is_err());
        assert_eq!(
            w.catalog.lock().unwrap().snapshot.get(path).unwrap().hash,
            new.get(path).unwrap().hash
        );
        verify(&w, new.get(path).unwrap()).unwrap();
    }
}
