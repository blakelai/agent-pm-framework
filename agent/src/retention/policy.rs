use super::*;
use crate::runtime::Session;
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Sessions,
    Runs,
    SessionArchives,
    RunArchives,
}
impl Scope {
    pub(super) fn session(self) -> bool {
        matches!(self, Self::Sessions | Self::SessionArchives)
    }
    pub(super) fn expires(self) -> bool {
        matches!(self, Self::SessionArchives | Self::RunArchives)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, clap::Args)]
pub struct Policy {
    #[arg(value_enum)]
    pub scope: Scope,
    /// Archive or expire records older than this many UTC calendar days.
    #[arg(long)]
    pub older_than_days: Option<u32>,
    #[arg(long)]
    pub max_count: Option<usize>,
    /// Logical active record bytes, or exact cold file bytes.
    #[arg(long)]
    pub max_bytes: Option<u64>,
    #[arg(long)]
    pub stage: Option<String>,
    /// Hold these session IDs or RUN IDs for this operation.
    #[arg(long = "hold")]
    pub holds: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Item {
    pub loc: Locator,
    pub bytes: u64,
    pub updated: String,
    pub stage: String,
    pub hold: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Plan {
    pub format: String,
    pub day: NaiveDate,
    pub policy: Policy,
    pub selected: Vec<Item>,
}
impl Plan {
    pub fn digest(&self) -> Result<String> {
        Ok(hash(&serde_json::to_vec(self)?))
    }
}
fn flag(v: &Value) -> bool {
    ["audit_hold", "retention_hold"]
        .iter()
        .any(|k| v[k] == true)
}
fn mentions(
    text: &str,
    own: Option<&str>,
    targets: &BTreeSet<String>,
    holds: &mut BTreeMap<String, String>,
    origin: &str,
    pin_own_run: bool,
) {
    // Stable IDs are ASCII identifiers. This also recognizes IDs in relative Markdown
    // paths, wikilinks, frontmatter pins, baseline manifests and private checkpoints.
    let normalized = crate::okf::decode(text).to_ascii_lowercase();
    let own = own.map(str::to_ascii_lowercase);
    for token in normalized.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_') {
        for id in [token, token.strip_prefix("run-").unwrap_or(token)] {
            if targets.contains(id)
                && (Some(id) != own.as_deref() || pin_own_run && token.starts_with("run-"))
            {
                holds
                    .entry(id.into())
                    .or_insert_with(|| format!("referenced by {origin}"));
            }
        }
        // An explicit cold locator is a reference even when it occurs in the
        // restored live record bearing the same ID.
        if let Some(id) = token.splitn(4, '_').nth(3)
            && targets.contains(id)
        {
            holds
                .entry(id.into())
                .or_insert_with(|| format!("archive referenced by {origin}"));
        }
    }
}
fn unit_hold(unit: &SessionExport) -> Option<String> {
    let Ok(s) = serde_json::from_str::<Session>(&unit.payload) else {
        return Some("unknown session format".into());
    };
    if s.id != unit.id {
        return Some("session identity mismatch".into());
    }
    if !matches!(s.status, crate::execution::Status::Completed) {
        return Some(format!("session state {:?}", s.status));
    }
    if s.pending_approval.is_some()
        || s.draft_preview.is_some()
        || !s.pending.is_empty()
        || s.deferred_steering.is_some()
        || !s.blocked_questions.is_empty()
        || s.questions.iter().any(|q| !q.resolved)
        || s.goal.is_some_and(|g| g.is_active())
    {
        return Some("outstanding work, review or clarification".into());
    }
    if s.request_ledger.is_some_and(|l| {
        l.requests
            .iter()
            .any(|r| matches!(r.state, crate::budget::State::Started))
    }) || unit
        .calls
        .iter()
        .any(|c| !matches!(c.status.as_str(), "completed" | "reconciled") || c.result.is_none())
    {
        return Some("uncertain request or tool outcome".into());
    }
    serde_json::from_str::<Value>(&unit.payload)
        .ok()
        .filter(flag)
        .map(|_| "explicit session audit hold".into())
}
fn run_hold(m: &Value) -> Option<String> {
    if flag(m) {
        return Some("explicit Run audit hold".into());
    }
    if m["workflow_status"] != "completed" {
        return Some("Run has no completed execution state".into());
    }
    None
}
// A sibling-relative link inside a Run would acquire a different destination
// when moving that note to the shared archive. Keep its original directory.
fn location_dependent(body: &str) -> bool {
    use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};
    Parser::new_ext(body, Options::ENABLE_WIKILINKS).any(|e| {
        let Event::Start(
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
        ) = e
        else {
            return false;
        };
        let dest = crate::okf::decode(dest_url.split('#').next().unwrap_or(""));
        if dest.is_empty() || dest.starts_with('/') || reqwest::Url::parse(&dest).is_ok() {
            return false;
        }
        if matches!(link_type, LinkType::WikiLink { .. })
            && !dest.starts_with("./")
            && !dest.starts_with("../")
        {
            return false;
        }
        let original = std::path::Path::new("/90_Agent/Runs").join(&dest);
        let archived = std::path::Path::new("/").join(archive::PUBLIC).join(&dest);
        crate::okf::normalized(&original).ok() != crate::okf::normalized(&archived).ok()
    })
}
fn timestamp(
    raw: &str,
    id: &str,
    day: NaiveDate,
    holds: &mut BTreeMap<String, String>,
) -> DateTime<Utc> {
    if let Ok(time) = DateTime::parse_from_rfc3339(raw) {
        return time.with_timezone(&Utc);
    }
    if let Ok(date) = raw.parse::<NaiveDate>() {
        return date.and_time(chrono::NaiveTime::MIN).and_utc();
    }
    holds.insert(id.into(), "unknown record timestamp".into());
    day.and_time(chrono::NaiveTime::MIN).and_utc()
}

pub(super) fn inventory(w: &Workspace, policy: &Policy, day: NaiveDate) -> Result<Vec<Item>> {
    let scope = policy.scope;
    let mut items = Vec::new();
    let (docs, _) = crate::retrieval::refresh(w, false)?;
    let db = HistoryReader::open(&w.path(archive::DATABASE)?)?;
    let mut holds = BTreeMap::new();
    let mut times = BTreeMap::new();
    if let Some(db) = &db {
        for id in db.session_ids()? {
            let unit = db.export(&id)?.context("Session disappeared")?;
            times.insert(id.clone(), unit.updated.clone());
            if let Some(reason) = unit_hold(&unit) {
                holds.insert(id.clone(), reason);
            }
            if scope == Scope::Sessions {
                let when = timestamp(&unit.updated, &id, day, &mut holds);
                let stage = serde_json::from_str::<Value>(&unit.payload)
                    .ok()
                    .and_then(|m| m["stage"].as_str().map(String::from))
                    .unwrap_or_default();
                items.push(Item {
                    bytes: unit.logical_bytes(),
                    loc: Locator {
                        id,
                        date: day,
                        month: when.format("%Y-%m").to_string(),
                        sha256: unit.archive_sha256()?,
                    },
                    updated: when.to_rfc3339(),
                    stage,
                    hold: None,
                });
            }
        }
        for (id, bytes) in db.orphan_ledger_sizes()? {
            holds.insert(id.clone(), "orphan ledger evidence".into());
            if scope == Scope::Sessions {
                items.push(Item {
                    loc: Locator {
                        id,
                        date: day,
                        month: day.format("%Y-%m").to_string(),
                        sha256: String::new(),
                    },
                    bytes,
                    updated: day.to_string(),
                    stage: String::new(),
                    hold: None,
                });
            }
        }
    }
    for d in docs.iter().filter(|d| d.path.starts_with("90_Agent/Runs/")) {
        let id = d
            .path
            .strip_prefix("90_Agent/Runs/RUN-")
            .and_then(|s| s.strip_suffix(".md"))
            .unwrap_or(&d.path);
        if d.kind != "agent_run" || d.id.as_deref() != Some(&format!("RUN-{id}")) {
            holds.insert(id.into(), "unrecognized Run identity".into());
        } else if let Some(reason) = run_hold(&d.metadata) {
            holds.insert(id.into(), reason);
        }
        if scope == Scope::Runs {
            if location_dependent(&d.body) {
                holds.insert(
                    id.into(),
                    "relative link depends on the original Run directory".into(),
                );
            }
            let fs = fs::metadata(w.path(&d.path)?)?;
            let recorded = ["completed_at", "updated_at", "created_at"]
                .into_iter()
                .find_map(|k| d.metadata[k].as_str())
                .or_else(|| {
                    d.body
                        .lines()
                        .find_map(|l| l.strip_prefix("- Recorded at: "))
                })
                .or_else(|| times.get(id).map(String::as_str));
            let when = match recorded {
                Some(raw) => timestamp(raw, id, day, &mut holds),
                None => DateTime::<Utc>::from(fs.modified()?),
            };
            items.push(Item {
                loc: Locator {
                    id: id.into(),
                    date: day,
                    month: when.format("%Y-%m").to_string(),
                    sha256: d.hash.clone(),
                },
                updated: when.to_rfc3339(),
                stage: d.metadata["stage"].as_str().unwrap_or("").into(),
                bytes: fs.len(),
                hold: None,
            });
        }
    }
    if scope.expires() {
        for loc in archive::list(w, scope.session())? {
            let data = archive::read(w, &loc, scope.session())?;
            let (m, hold) = if scope.session() {
                let unit = SessionExport::decode(&data, &loc.id)?;
                (
                    serde_json::from_str::<Value>(&unit.payload)?,
                    unit_hold(&unit),
                )
            } else {
                let meta = workspace::parse_note(std::str::from_utf8(&data)?)?.0;
                let hold = run_hold(&meta);
                (meta, hold)
            };
            if let Some(reason) = hold {
                holds.insert(loc.id.clone(), reason);
            }
            items.push(Item {
                bytes: data.len() as u64,
                stage: m["stage"].as_str().unwrap_or("").into(),
                updated: format!("{}T00:00:00+00:00", loc.date),
                loc,
                hold: None,
            });
        }
    }
    items.retain(|i| policy.stage.as_ref().is_none_or(|s| s == &i.stage));
    let mut targets: BTreeSet<_> = items
        .iter()
        .map(|i| i.loc.id.to_ascii_lowercase())
        .collect();
    // A project note can pin a published index page as its evidence locator.
    // Include its stable filename when checking references before archive expiry.
    let mut index_pages = Vec::new();
    if scope == Scope::RunArchives {
        for page in docs.iter().filter(|d| super::index::managed(d)) {
            let stem = std::path::Path::new(&page.path)
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .to_ascii_lowercase();
            targets.insert(stem.clone());
            index_pages.push((stem, page));
        }
    }
    let mut references = BTreeMap::new();
    for id in &policy.holds {
        holds.insert(
            if scope.session() {
                id.as_str()
            } else {
                id.strip_prefix("RUN-").unwrap_or(id)
            }
            .into(),
            "operator hold".into(),
        );
    }
    if !targets.is_empty() {
        for d in docs.iter() {
            if super::index::managed(d) {
                continue;
            }
            let own = d
                .path
                .strip_prefix("90_Agent/Runs/RUN-")
                .and_then(|p| p.strip_suffix(".md"));
            mentions(
                &format!("{}\n{}", d.metadata, d.body),
                own,
                &targets,
                &mut references,
                &d.path,
                false,
            );
        }
        // Check textual evidence omitted from routine retrieval, including
        // baseline manifests, snapshots, nested canvases and source extracts.
        for entry in walkdir::WalkDir::new(&w.root)
            .into_iter()
            .filter_entry(|e| {
                let rel = e.path().strip_prefix(&w.root).unwrap().to_string_lossy();
                e.depth() == 0
                    || rel != archive::PUBLIC
                        && (crate::backup::included(&rel)
                            || matches!(rel.as_ref(), "agent" | "tools" | "tools/locales"))
            })
        {
            let e = entry?;
            let path = e.path();
            if e.file_type().is_dir() {
                continue;
            }
            let rel = path
                .strip_prefix(&w.root)?
                .to_str()
                .context("Invalid reference path")?;
            if docs.get(rel).is_none()
                && matches!(
                    path.extension().and_then(|x| x.to_str()),
                    Some("md" | "json" | "canvas" | "txt")
                )
            {
                let bytes = fs::read(w.path(rel)?)?;
                mentions(
                    &String::from_utf8_lossy(&bytes),
                    None,
                    &targets,
                    &mut references,
                    rel,
                    false,
                );
            }
        }
        if let Some(db) = &db {
            db.visit_evidence_text(|id, content| {
                mentions(
                    content,
                    Some(id),
                    &targets,
                    &mut references,
                    &format!("session {id}"),
                    scope == Scope::Runs,
                );
            })?;
        }
        for session in [false, true] {
            for loc in archive::list(w, session)? {
                let bytes = archive::read(w, &loc, session)?;
                mentions(
                    std::str::from_utf8(&bytes)?,
                    Some(&loc.id),
                    &targets,
                    &mut references,
                    &loc.path(session),
                    session && scope == Scope::Runs,
                );
            }
        }
    }
    for (stem, page) in index_pages {
        if let Some(origin) = references.get(&stem).cloned() {
            mentions(
                &page.body,
                None,
                &targets,
                &mut references,
                &format!("{} ({origin})", page.path),
                false,
            );
        }
    }
    for i in &mut items {
        i.hold = holds
            .get(&i.loc.id)
            .or_else(|| references.get(&i.loc.id.to_ascii_lowercase()))
            .cloned();
        if crate::records::identifier(&i.loc.id).is_err() {
            i.hold = Some("nonportable record identity".into());
        }
    }
    items.sort_by(|a, b| {
        (&a.updated, &a.loc.id, &a.loc.sha256).cmp(&(&b.updated, &b.loc.id, &b.loc.sha256))
    });
    Ok(items)
}
pub(super) fn plan(w: &Workspace, p: &Policy, day: NaiveDate) -> Result<(Plan, Value)> {
    ensure!(
        p.max_count.is_some() || p.max_bytes.is_some() || p.older_than_days.is_some(),
        "Supply an age, count or byte threshold"
    );
    let cutoff = p
        .older_than_days
        .map(|n| {
            day.checked_sub_days(chrono::Days::new(n.into()))
                .map(|date| date.to_string())
                .context("Age threshold out of range")
        })
        .transpose()?;
    let aged = |item: &Item| {
        cutoff
            .as_deref()
            .is_some_and(|date| item.updated.get(..10).is_some_and(|d| d < date))
    };
    let items = inventory(w, p, day)?;
    let mut count = items.len();
    let mut bytes: u64 = items.iter().map(|i| i.bytes).sum();
    let initial = bytes;
    let held: Vec<_> = items.iter().filter(|i| i.hold.is_some()).cloned().collect();
    let mut selected = Vec::new();
    for i in items.iter().filter(|i| i.hold.is_none()) {
        if aged(i)
            || p.max_count.is_some_and(|n| count > n)
            || p.max_bytes.is_some_and(|n| bytes > n)
        {
            count -= 1;
            bytes -= i.bytes;
            selected.push(i.clone());
        }
    }
    let plan = Plan {
        format: "retention-plan-v1".into(),
        day,
        policy: p.clone(),
        selected,
    };
    let entries: Vec<_> = plan
        .selected
        .iter()
        .map(|i| {
            json!({
                "id": i.loc.id, "sha256": i.loc.sha256, "updated": i.updated, "stage": i.stage,
                "bytes": i.bytes, "archive": i.loc.path(p.scope.session())
            })
        })
        .collect();
    let age_blocked = held.iter().any(aged);
    let report = json!({
        "operation":if p.scope.expires(){"expire"}else{"archive"}, "policy":p,
        "restore_scope": if p.scope.expires(){"separate backup required after expiry"}
            else if p.scope.session(){"private session and ordered ledger"}else{"original shared Run path"},
        "review_sha256":plan.digest()?, "selected":entries,"held":held,
        "held_bytes":held.iter().map(|i|i.bytes).sum::<u64>(),
        "active_or_archive_bytes":initial,"eligible_bytes_selected":initial-bytes,
        "remaining_bytes":bytes,"remaining_count":count,
        "target_blocked":age_blocked || p.max_count.is_some_and(|n|count>n) || p.max_bytes.is_some_and(|n|bytes>n),
        "runtime_disk_bytes":archive::disk_bytes(w)?
    });
    Ok((plan, report))
}
