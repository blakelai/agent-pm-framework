//! Reviewed retrieval summaries. One immutable Markdown note publishes the entire decision.
mod candidates;
mod projection;
mod references;
use crate::{
    records,
    retrieval::{self, Snapshot},
    workspace::{self, Document, Workspace, WorkspaceLock, hash},
};
use anyhow::{Context, Result, ensure};
use candidates::{Candidate, Kind, contexts, discover};
pub(crate) use projection::Projection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const ROOT: &str = "02_Domain/Reviewed-Summaries/";

#[derive(clap::Args, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Listing {
    #[arg(long)]
    context: Option<String>,
    #[arg(long, default_value_t = 0)]
    offset: usize,
    #[arg(long)]
    limit: Option<usize>,
}
pub fn list(w: &Workspace, options: &Listing) -> Result<Value> {
    let limit = options.limit.unwrap_or(10);
    ensure!((1..=100).contains(&limit), "limit must be 1 through 100");
    let (s, _) = retrieval::refresh(w, false)?;
    let (items, warnings) = discover(&s);
    let matches: Vec<_> = items
        .iter()
        .filter(|c| {
            options
                .context
                .as_ref()
                .is_none_or(|ctx| c.docs.iter().any(|d| contexts(d).contains(ctx.as_str())))
        })
        .collect();
    let total = matches.len();
    let reviews: BTreeMap<_, _> = s
        .iter()
        .filter(|d| s.review_state(&d.path) == Some("current"))
        .filter_map(|d| Some((d.metadata["candidate"].as_str()?, &d.path)))
        .collect();
    let candidates: Vec<_> = matches.into_iter().skip(options.offset).take(limit).map(|c| json!({
        "candidate":c.id, "kind":c.kind, "reason":c.reason, "blocked":c.blocked,
        "canonical_suggestion":c.successor, "current_summary":reviews.get(c.id.as_str()),
        "source_count":c.docs.len(), "sample_paths":c.docs.iter().take(3).map(|d|&d.path).collect::<Vec<_>>()
    })).collect();
    let end = options.offset.saturating_add(candidates.len());
    Ok(
        json!({"candidates":candidates,"total":total,"next_offset":(end<total).then_some(end),"warning_count":warnings.len(),"warnings":warnings.iter().take(20).collect::<Vec<_>>()}),
    )
}

#[derive(clap::Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub candidate: String,
    #[arg(help = msg!(help.exact_source_path_chosen_by_the))]
    #[arg(long)]
    pub canonical: String,
    #[arg(help = msg!(help.person_reviewing_this_retrieval_summary))]
    #[arg(long)]
    pub reviewer: String,
    #[arg(help = msg!(help.optional_operator_written_summary_to_preview))]
    #[arg(long)]
    pub summary: Option<String>,
}

fn excerpt(text: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser};
    // Relative links in extracted prose belong to the original file. Keep their
    // labels in the excerpt and use the source list for navigation.
    let mut plain = String::new();
    for event in Parser::new_ext(text, Options::ENABLE_WIKILINKS) {
        match event {
            Event::Text(t) | Event::Code(t) => plain.push_str(&t),
            Event::SoftBreak | Event::HardBreak => plain.push(' '),
            _ => (),
        }
        if plain.len() >= 1920 {
            break;
        }
    }
    plain.chars().take(480).collect::<String>()
}
fn claim_lines(d: &Document) -> impl Iterator<Item = &str> {
    d.body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

fn draft_body(
    c: &Candidate<'_>,
    canonical: &Document,
    summary: Option<&str>,
    language: &str,
) -> String {
    let (differences_section, sources_section) = match language.split('-').next() {
        Some("zh") => (
            "\n\n## 待釐清差異\n\n各來源保留獨立效力。以下為來源節錄。\n",
            "\n\n## 來源\n",
        ),
        Some("en") => (
            "\n\n## Differences for review\n\nEach source remains independently discoverable. Source excerpts follow.\n",
            "\n\n## Sources\n",
        ),
        _ => ("\n\n---\n", "\n\n---\n"),
    };
    let mut common: BTreeSet<_> = claim_lines(canonical).collect();
    let mut differences = BTreeMap::new();
    if c.kind == Kind::Overlap {
        for doc in &c.docs {
            let lines: BTreeSet<_> = claim_lines(doc).collect();
            common.retain(|line| lines.contains(line));
            let properties: Vec<_> = doc
                .metadata
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys())
                .chain(
                    canonical
                        .metadata
                        .as_object()
                        .into_iter()
                        .flat_map(|m| m.keys()),
                )
                .collect::<BTreeSet<_>>()
                .into_iter()
                .filter(|k| {
                    !matches!(k.as_str(), "id" | "title")
                        && doc.metadata.get(*k) != canonical.metadata.get(*k)
                })
                .collect();
            if !properties.is_empty() {
                differences.insert(&doc.path, properties);
            }
        }
    }
    let mut body = format!("# {}\n\n", canonical.title);
    let summary = summary
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            excerpt(
                &claim_lines(canonical)
                    .filter(|line| common.contains(line))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        });
    body.push_str(&summary);
    if c.kind == Kind::Overlap {
        body.push_str(differences_section);
        for d in &c.docs {
            let distinct = claim_lines(d)
                .filter(|line| !common.contains(line))
                .take(3)
                .collect::<Vec<_>>()
                .join(" ");
            body.push_str(&format!("\n- `{}` {}", d.path, excerpt(&distinct)));
            if let Some(keys) = differences.get(&d.path) {
                for key in keys {
                    body.push_str(&format!(
                        "\n  - `{key}`: `{}` / `{}`",
                        canonical
                            .metadata
                            .get(*key)
                            .map(Value::to_string)
                            .unwrap_or_else(|| "∅".into()),
                        d.metadata
                            .get(*key)
                            .map(Value::to_string)
                            .unwrap_or_else(|| "∅".into())
                    ));
                }
            }
        }
    }
    body.push_str(sources_section);
    for d in &c.docs {
        body.push_str(&format!("\n- {} · `{}`", records::link(d), d.hash));
    }
    body
}

#[derive(Serialize)]
pub struct Preview {
    pub review_sha256: String,
    pub plan: Value,
    pub existing: Option<String>,
    pub blocked: Option<String>,
}
pub fn preview(w: &Workspace, selection: &Selection) -> Result<Preview> {
    ensure!(!selection.reviewer.trim().is_empty(), "Supply the reviewer");
    let (s, _) = retrieval::refresh(w, false)?;
    let (items, _) = discover(&s);
    let c = items
        .iter()
        .find(|c| c.id == selection.candidate)
        .context("Candidate changed or unavailable. List candidates again")?;
    let canonical = c
        .docs
        .iter()
        .copied()
        .find(|d| d.path == selection.canonical)
        .context("Canonical path must belong to the selected candidate")?;
    let paths: BTreeSet<_> = c.docs.iter().map(|d| d.path.as_str()).collect();
    let sources: Vec<_> = c.docs.iter().map(|d| json!({
        "resource":d.path, "id":d.id, "type":d.kind, "version":d.metadata["version"],
        "doc_status":d.metadata["doc_status"], "status":d.metadata["status"], "sha256":d.hash
    })).collect();
    let ctx: BTreeSet<_> = c.docs.iter().flat_map(|d| contexts(d)).collect();
    let language = w.language()?;
    let body = draft_body(c, canonical, selection.summary.as_deref(), &language);
    let blocked = if c.blocked {
        Some(c.reason.clone())
    } else if candidates::retired(canonical) {
        Some("A retired or deprecated note cannot be the current canonical source".into())
    } else if c.successor.is_some_and(|p| p != canonical.path) {
        Some("Canonical path must be the recorded successor".into())
    } else {
        None
    };
    let mut replaces = Vec::new();
    let mut released = BTreeSet::new();
    for d in s
        .iter()
        .filter(|d| matches!(s.review_state(&d.path), Some("current" | "ambiguous")))
    {
        let pins = pinned_paths(d);
        if paths.is_disjoint(&pins) {
            continue;
        }
        let replaces_group =
            c.kind != Kind::Overlap && d.metadata["consolidation_kind"] != "overlap";
        if pins == paths || replaces_group {
            released.extend(pins.difference(&paths).copied());
            replaces.push(d.path.clone());
        }
    }
    let mut plan = json!({
        "schema_version":1, "candidate":c.id, "kind":c.kind, "reason":c.reason,
        "retrieval_effect":match c.kind {Kind::Identical|Kind::Supersession=>"group_current_results",Kind::Overlap=>"retain_individual_results",Kind::Retired=>"review_only"},
        "canonical":canonical.path, "sources":sources, "contexts":ctx, "reviewer":selection.reviewer,
        "language":language, "title":canonical.title, "draft":body,
        "inbound_links":references::inbound(&s,c)?, "baseline_references":references::baseline_references(w,&paths)?,
        "replaces":replaces, "released_sources":released
    });
    // An unchanged successful retry returns the existing receipt. Reconstruct its
    // original predecessor list before comparing the complete review basis.
    for path in &replaces {
        let d = s.get(path).unwrap();
        plan["replaces"] = d.metadata["replaces"].clone();
        plan["released_sources"] = d.metadata["released_sources"].clone();
        let digest = hash(&serde_json::to_vec(&plan)?);
        if replaces.len() == 1
            && s.review_state(path) == Some("current")
            && d.metadata["review_sha256"] == digest
        {
            return Ok(Preview {
                review_sha256: digest,
                plan,
                existing: Some(path.clone()),
                blocked,
            });
        }
    }
    plan["replaces"] = json!(replaces);
    plan["released_sources"] = json!(released);
    let review_sha256 = hash(&serde_json::to_vec(&plan)?);
    Ok(Preview {
        review_sha256,
        plan,
        existing: None,
        blocked,
    })
}
fn pinned_paths(d: &Document) -> BTreeSet<&str> {
    d.metadata["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["resource"].as_str())
        .collect()
}
pub fn apply(
    w: &Workspace,
    lock: &WorkspaceLock,
    selection: &Selection,
    expected: &str,
) -> Result<Value> {
    lock.verify(w)?;
    let review = preview(w, selection)?;
    ensure!(
        review.review_sha256 == expected,
        "Review changed. Preview the current sources and inbound links again"
    );
    ensure!(
        review.blocked.is_none(),
        "{}",
        review.blocked.as_deref().unwrap_or("")
    );
    if let Some(path) = review.existing {
        return Ok(json!({"status":"already_applied","path":path}));
    }
    let p = review.plan;
    for (key, path_field, hash_field) in [
        ("sources", "resource", "sha256"),
        ("inbound_links", "path", "sha256"),
        ("baseline_references", "manifest", "manifest_sha256"),
    ] {
        for pin in p[key].as_array().into_iter().flatten() {
            let path = pin[path_field].as_str().unwrap();
            ensure!(
                hash(w.read(path)?.as_bytes()) == pin[hash_field],
                "Reviewed input changed: {path}. Preview again"
            );
        }
    }
    let meta = json!({
        "id":format!("SUMMARY-{}",uuid::Uuid::new_v4()), "type":"topic_summary", "doc_status":"draft",
        "title":p["title"], "language":p["language"], "contexts":p["contexts"],
        "reviewed_by":selection.reviewer, "reviewed_at":records::timestamp(),
        "consolidation_schema":1, "consolidation_kind":p["kind"], "candidate":p["candidate"],
        "canonical":p["canonical"], "sources":p["sources"], "review_sha256":expected, "replaces":p["replaces"],
        "released_sources":p["released_sources"], "rationale":p["reason"],
        "inbound_links":p["inbound_links"], "baseline_references":p["baseline_references"]
    });
    let text = workspace::note(meta, p["draft"].as_str().unwrap())?;
    ensure!(
        text.len() as u64 <= workspace::MAX_FILE,
        "Summary exceeds the Vault note size limit"
    );
    let path = format!("{ROOT}{}.md", hash(text.as_bytes()));
    workspace::atomic_create(&w.path(&path)?, text.as_bytes())?;
    Ok(json!({"status":"applied","path":path,"review_sha256":expected}))
}
