use super::*;
use std::path::Path;

pub(super) fn inbound(s: &Snapshot, c: &Candidate<'_>) -> Result<Vec<Value>> {
    let names = candidates::aliases(s.iter());
    let selected: BTreeSet<_> = c.docs.iter().map(|d| d.path.as_str()).collect();
    let mut incoming = Vec::new();
    for d in s.iter().filter(|d| !d.path.starts_with(ROOT)) {
        let mut hits: BTreeSet<&str> = BTreeSet::new();
        let mut ambiguous = BTreeSet::new();
        let mut add = |raw: &str| {
            if let Some(paths) = names.get(candidates::target(raw)) {
                let mut affected = paths
                    .intersection(&selected)
                    .copied()
                    .filter(|p| *p != d.path)
                    .peekable();
                if affected.peek().is_some() && paths.len() > 1 {
                    ambiguous.insert(raw.to_string());
                }
                hits.extend(affected);
            }
        };
        fn strings(v: &Value, f: &mut impl FnMut(&str)) {
            match v {
                Value::Array(a) => a.iter().for_each(|x| strings(x, f)),
                Value::Object(o) => o.values().for_each(|x| strings(x, f)),
                Value::String(t) => {
                    f(t);
                    for link in records::wiki_refs(t) {
                        f(link)
                    }
                }
                _ => (),
            }
        }
        for (_, v) in d
            .metadata
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| !matches!(k.as_str(), "id" | "title" | "type"))
        {
            strings(v, &mut add);
        }
        use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};
        for event in Parser::new_ext(&d.body, Options::ENABLE_WIKILINKS) {
            if let Event::Start(
                Tag::Link {
                    dest_url,
                    link_type,
                    ..
                }
                | Tag::Image {
                    dest_url,
                    link_type,
                    ..
                },
            ) = event
            {
                let target = crate::okf::decode(dest_url.split('#').next().unwrap_or(""));
                if target.is_empty() {
                    continue;
                }
                if matches!(link_type, LinkType::WikiLink { .. })
                    && !target.starts_with("./")
                    && !target.starts_with("../")
                {
                    add(&target);
                    continue;
                }
                if reqwest::Url::parse(&target).is_ok() {
                    continue;
                }
                let base = Path::new("/").join(&d.path);
                if let Ok(path) = crate::okf::normalized(&base.parent().unwrap().join(target))
                    && let Ok(relative) = path.strip_prefix("/")
                {
                    add(&relative.to_string_lossy());
                }
            }
        }
        if !hits.is_empty() {
            incoming.push(json!({"path":d.path,"sha256":d.hash,"targets":hits,"ambiguous_references":ambiguous}));
        }
    }
    Ok(incoming)
}
// Report manifest locators as references. Approval and payload verification remain
// the responsibility of the baseline workflow.
pub(super) fn baseline_references(w: &Workspace, paths: &BTreeSet<&str>) -> Result<Vec<Value>> {
    let root = w.path("00_Governance/Baselines")?;
    if !root.try_exists()? {
        return Ok(Vec::new());
    }
    let mut found = BTreeMap::new();
    for folder in std::fs::read_dir(root)? {
        let folder = folder?;
        if !folder.file_type()?.is_dir() {
            continue;
        }
        let name = folder
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid baseline directory name"))?;
        let path = format!("00_Governance/Baselines/{name}/manifest.json");
        if !w.path(&path)?.try_exists()? {
            continue;
        }
        let text = w.read(&path)?;
        let m: Value = serde_json::from_str(&text)
            .with_context(|| format!("Cannot inspect baseline references in {path}"))?;
        let entries: Vec<_> = m["documents"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, v)| v["path"].as_str().is_some_and(|p| paths.contains(p)))
            .map(|(id, v)| json!({"id":id,"entry":v}))
            .collect();
        if !entries.is_empty() {
            found.insert(
                path.clone(),
                json!({"manifest":path,"manifest_sha256":hash(text.as_bytes()),"entries":entries}),
            );
        }
    }
    Ok(found.into_values().collect())
}
