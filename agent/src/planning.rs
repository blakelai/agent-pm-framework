//! Deterministic rolling forecasts from the existing Markdown contract.
//! Unknown effort is represented explicitly; this module never assigns work or dates.
use crate::workspace::{Document, Workspace, atomic_write_with, hash, note, parse_note};
use anyhow::{Context, Result, bail, ensure};
use chrono::{NaiveDate, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::locale::Catalog;
pub(crate) mod estimates;

const REPORT: &str = "06_Delivery/Plan-Report.md";
#[derive(Debug)]
pub(crate) struct Incomplete(pub &'static str);
impl std::fmt::Display for Incomplete {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Incomplete {}
const MANAGED: &[&str] = &[
    "00_Governance",
    "01_Sources/Notes",
    "01_Sources/Evidence",
    "02_Domain",
    "03_Systems/Repositories",
    "03_Systems/Analysis",
    "04_Requirements",
    "05_Backlog",
    "06_Delivery",
    "07_Decisions",
    "08_Verification",
    "09_Operations",
];

#[derive(Debug, Serialize, Deserialize)]
pub struct Period {
    pub sprint: i64,
    pub start: NaiveDate,
    pub end: NaiveDate,
    pub goal: String,
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Capacity {
    pub sprint: i64,
    pub role: String,
    pub capacity: f64,
    pub effort: f64,
    pub items: Vec<String>,
    /// Known effort is only a subtotal if any assigned demand lacks a role split.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incomplete_items: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum EstimateState {
    ThreePoint,
    ExpectedOnly(f64),
    Pending,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Applicability {
    pub question: String,
    pub question_hash: String,
    pub source: String,
    pub sha256: String,
    pub state: EstimateState,
}
type Decisions = BTreeMap<String, Applicability>;
#[derive(Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub path: String,
    pub delivery_status: String,
    pub sprint: Option<i64>,
    pub original: Option<f64>,
    pub remaining: Option<f64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub assignment_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate_issue: Option<EstimateIssue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applicability: Option<Applicability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub historical_comparison: Option<f64>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct EstimateIssue {
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Forecast {
    pub as_of: NaiveDate,
    pub periods: Vec<Period>,
    pub caps: Vec<Capacity>,
    pub items: Vec<Item>,
    pub messages: Vec<String>,
}

pub(crate) fn table(body: &str, columns: &[&str]) -> Result<Vec<Vec<String>>> {
    Ok(indexed_table(body, columns)?
        .into_iter()
        .map(|(_, row)| row)
        .collect())
}
fn indexed_table(body: &str, columns: &[&str]) -> Result<Vec<(usize, Vec<String>)>> {
    let mut header: Option<Vec<String>> = None;
    let mut current = vec![];
    let mut matches = vec![];
    for (i, line) in body.lines().chain(std::iter::once("")).enumerate() {
        let line = line.trim();
        if !line.starts_with('|') {
            if header.as_ref().is_some_and(|h| h == columns) {
                matches.push(std::mem::take(&mut current));
            }
            header = None;
            current.clear();
            continue;
        }
        let cells: Vec<String> = line
            .trim_matches('|')
            .split('|')
            .map(|s| s.trim().to_owned())
            .collect();
        if cells
            .iter()
            .all(|s| !s.is_empty() && s.chars().all(|c| matches!(c, ':' | '-' | ' ')))
        {
            continue;
        }
        if let Some(h) = &header {
            ensure!(
                cells.len() == h.len(),
                "Table row has a different number of columns than its header"
            );
            current.push((i + 1, cells));
        } else {
            header = Some(cells);
        }
    }
    ensure!(
        matches.len() == 1,
        "Expected one table with columns: {columns:?}"
    );
    Ok(matches.pop().unwrap())
}
pub(crate) fn date(s: &str) -> Result<NaiveDate> {
    let value = NaiveDate::parse_from_str(s, "%Y-%m-%d").context("Use an ISO date YYYY-MM-DD")?;
    ensure!(
        value.format("%Y-%m-%d").to_string() == s,
        "Use an ISO date YYYY-MM-DD"
    );
    Ok(value)
}
fn finite(value: f64) -> Result<f64> {
    ensure!(
        value.is_finite(),
        "Numbers and calculated totals must be finite"
    );
    Ok(value)
}
fn available_days(fte: f64, days: f64, absence: f64, focus: f64, reserve: f64) -> Result<f64> {
    ensure!(
        (0. ..=1.).contains(&fte)
            && days >= 0.
            && absence >= 0.
            && absence <= fte * days
            && focus > 0.
            && focus <= 1.
            && (0. ..1.).contains(&reserve),
        "Capacity inputs outside allowed range"
    );

    finite((fte * days - absence) * focus * (1. - reserve))
}
fn capacity_balance(capacity: f64, demand: f64) -> Result<f64> {
    finite(capacity - demand)
}

fn number(s: &str) -> Result<f64> {
    finite(s.parse().context("Expected a numeric planning input")?)
}
fn sum(values: impl Iterator<Item = f64>) -> Result<f64> {
    finite(values.fold(0., |total, value| total + value))
}
pub(crate) const ESTIMATE: &[&str] = &["Role", "O", "M", "P"];
pub(crate) const REMAINING: &[&str] = &["Role", "Remaining O", "Remaining M", "Remaining P"];

fn estimate_heading(title: &str) -> bool {
    matches!(
        title,
        "Effort"
            | "Effort and assumptions"
            | "Estimation"
            | "Three-point estimate"
            | "Estimates and assumptions"
            | "Estimate and assumptions"
            | "Remaining effort"
            | "估算與前提"
            | "工作量估算"
            | "三點估算與假設"
            | "剩餘工作估算"
            | "Estimates"
            | "Estimate"
            | "Three-point estimates"
            | "Remaining estimates"
            | "估算"
            | "三點估算"
            | "估算與假設"
            | "估算及假設"
            | "剩餘估算"
            | "剩餘工作量"
    )
}

/// External estimates use the PM person-day table with one additional
/// scope column. A matching data row in an unrelated table is not effort.
pub(crate) fn scoped_estimate_rows(body: &str) -> BTreeSet<usize> {
    use pulldown_cmark::{Event, Tag};
    let prose = crate::markdown::Prose::new(body);
    let mut rows = BTreeSet::new();
    let mut scoped = false;
    for (event, span) in prose.parser().into_offset_iter() {
        match event {
            Event::Start(Tag::Table(_)) => {
                scoped = prose.source_range(span).is_some_and(|range| {
                    let header = body[range].lines().next().unwrap_or_default();
                    let cells = header
                        .trim()
                        .trim_matches('|')
                        .split('|')
                        .map(str::trim)
                        .collect::<Vec<_>>();
                    matches!(
                        cells.as_slice(),
                        ["Scope" | "範圍", "Role" | "角色", "O", "M", "P"]
                    )
                });
            }
            Event::Start(Tag::TableRow) if scoped => {
                if let Some(range) = prose.source_range(span) {
                    rows.insert(range.start);
                }
            }
            _ => {}
        }
    }
    rows
}

// Share the exact Markdown range with the editor. Never search data rows,
// fenced examples or comments for a header. Legacy unsectioned PBIs may
// identify an estimate by the exact column signature alone.
pub(crate) fn estimate_range(
    body: &str,
    columns: &[&str],
) -> Result<Option<std::ops::Range<usize>>> {
    use pulldown_cmark::{Event, Tag};
    let prose = crate::markdown::Prose::new(body);
    let headings = prose.headings();
    let designated = headings
        .iter()
        .any(|h| h.path.last().is_some_and(|t| estimate_heading(t)));
    let mut found = None;
    for (event, span) in prose.parser().into_offset_iter() {
        if !matches!(event, Event::Start(Tag::Table(_))) {
            continue;
        }
        let Some(range) = prose.source_range(span) else {
            continue;
        };
        let preceding = headings.partition_point(|h| h.content_end <= range.start);
        let section = headings[..preceding].last();
        let in_block = section.is_some_and(|h| h.path.iter().any(|t| estimate_heading(t)));
        // A lone H2 has no ancestors either. Only the first H1 can be a
        // document title in a legacy PBI with no explicit estimate section.
        let unsectioned = preceding == 0
            || (preceding == 1 && headings[0].level == pulldown_cmark::HeadingLevel::H1);
        if !in_block && (designated || !unsectioned) {
            continue;
        }
        let raw = &body[range.clone()];
        let first = raw.lines().next().unwrap_or_default().trim();
        let cells = first
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect::<Vec<_>>();
        if cells.len() == 4 && matches!(cells[0], "Role" | "角色") && cells[1..] == columns[1..] {
            // GFM may absorb following prose as a one-cell row. End the
            // editable span there, but never discard a malformed data row.
            let mut end = range.start;
            let mut prose = false;
            for (i, line) in raw.split_inclusive('\n').enumerate() {
                if !line.trim_start().starts_with('|') {
                    ensure!(
                        i >= 3 && !line.contains('|'),
                        "Estimate line {}: use leading pipes on estimate rows and separate prose containing pipes with a blank line",
                        i + 1
                    );
                    prose = true;
                } else {
                    ensure!(
                        !prose,
                        "Estimate line {}: keep all rows together before explanatory text",
                        i + 1
                    );
                    end += line.len();
                }
            }
            ensure!(found.is_none(), "Duplicate estimate tables");
            found = Some(range.start..end);
        } else {
            let attempted = columns[1..].iter().filter(|v| cells.contains(v)).count() >= 2;
            let unknown = in_block
                && columns == ESTIMATE
                && cells.len() == 4
                && matches!(cells[0], "Role" | "角色")
                && !cells.iter().any(|c| c.starts_with("Remaining "));
            ensure!(
                !(unknown || attempted && (in_block || cells.len() == 4)),
                "Invalid estimate header or order"
            );
        }
    }
    Ok(found)
}

pub(crate) fn estimate_rows(block: &str, columns: &[&str]) -> Result<Vec<Vec<String>>> {
    let mut actual = columns.to_vec();
    if block.lines().next().is_some_and(|line| {
        line.trim()
            .trim_matches('|')
            .split('|')
            .next()
            .is_some_and(|name| name.trim() == "角色")
    }) {
        actual[0] = "角色";
    }
    table(block, &actual)
}

#[derive(Debug)]
pub(crate) struct MissingEstimate;
impl std::fmt::Display for MissingEstimate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Missing estimate")
    }
}
impl std::error::Error for MissingEstimate {}

pub(crate) fn effort(body: &str, remaining: bool) -> Result<BTreeMap<String, f64>> {
    let headers = if remaining { REMAINING } else { ESTIMATE };
    parse_effort(body, headers).with_context(|| {
        format!(
            "Provide one | {} | table with numeric 0 <= O <= M <= P per role",
            headers.join(" | ")
        )
    })
}
pub(crate) fn validate_estimates(body: &str) -> Result<()> {
    for remaining in [false, true] {
        if let Err(error) = effort(body, remaining)
            && !error.is::<MissingEstimate>()
        {
            return Err(error);
        }
    }
    Ok(())
}

fn parse_effort(body: &str, headers: &[&str]) -> Result<BTreeMap<String, f64>> {
    let range = estimate_range(body, headers)?.context(MissingEstimate)?;
    let rows = estimate_rows(&body[range], headers)?;
    if rows.iter().all(|r| r[1..].iter().all(String::is_empty)) {
        return Err(MissingEstimate.into());
    }
    let mut result = BTreeMap::new();
    for (index, row) in rows.into_iter().enumerate() {
        let line = index + 3;
        let role = &row[0];
        ensure!(
            !role.is_empty() && !result.contains_key(role),
            "Missing or duplicate estimate role at table line {line}"
        );
        let cell = |i: usize| {
            number(&row[i]).with_context(|| {
                format!(
                    "Estimate line {line}, {role}, {}: supply a finite number",
                    headers[i]
                )
            })
        };
        let (o, m, p) = (cell(1)?, cell(2)?, cell(3)?);
        ensure!(
            0. <= o && o <= m && m <= p,
            "Require 0 <= O <= M <= P at table line {line} for {role}"
        );
        result.insert(role.clone(), pert(o, m, p)?);
    }
    ensure!(!result.is_empty(), "Empty estimate");
    Ok(result)
}
fn optional_date(meta: &Value, key: &str) -> Result<Option<NaiveDate>> {
    match &meta[key] {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(None),
        Value::String(s) => Ok(Some(date(s)?)),
        _ => bail!("{key} must be an ISO date or null"),
    }
}
fn managed(d: &Document) -> bool {
    MANAGED.iter().any(|prefix| {
        d.path
            .strip_prefix(prefix)
            .is_some_and(|suffix| suffix.starts_with('/'))
    })
}
fn dependency<'a>(reference: &str, docs: &'a [Document]) -> Result<&'a str> {
    let path = reference
        .trim_start_matches("[[")
        .trim_end_matches("]]")
        .split(['|', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches(".md");
    // Resolve only known project PBIs; ambiguous short names cannot select an arbitrary note.
    let direct = docs.iter().find(|d| d.path.trim_end_matches(".md") == path);
    if let Some(d) = direct {
        return Ok(d.id.as_deref().unwrap());
    }
    let candidates: Vec<_> = docs
        .iter()
        .filter(|d| {
            !path.contains('/')
                && d.path.rsplit('/').next().unwrap().trim_end_matches(".md") == path
        })
        .collect();
    ensure!(
        candidates.len() == 1,
        "Unresolved or ambiguous PBI dependency: {reference}"
    );
    Ok(candidates[0].id.as_deref().unwrap())
}

/// Read and validate the current inputs without changing project records.
pub fn calculate(workspace: &Workspace) -> Result<Forecast> {
    crate::scenarios::require_no_pending_apply(workspace)?;
    PinnedInputs::capture_for_forecast(workspace, None)?
        .0
        .forecast(&BTreeMap::new())
}

pub(crate) struct EditForecast {
    pub before: Result<Forecast>,
    pub after: Result<Forecast>,
    pub fingerprint: String,
}

pub(crate) fn preview(w: &Workspace, candidate: &Document, content: &str) -> Result<EditForecast> {
    crate::scenarios::require_no_pending_apply(w)?;
    // Judge the exact bytes that save will write, including normalized body lines.
    let mut item = candidate.clone();
    (item.metadata, item.body) = parse_note(content)?;
    let (mut inputs, edited) = PinnedInputs::capture_for_forecast(w, Some(&item))?;
    let fingerprint = hash(&serde_json::to_vec(&(&inputs.pins, &edited))?);
    let before = inputs.forecast(&BTreeMap::new());
    inputs.decisions.extend(edited);
    if item.kind == "pbi" {
        match inputs.items.binary_search_by(|d| d.path.cmp(&item.path)) {
            Ok(i) => inputs.items[i] = item,
            Err(i) => inputs.items.insert(i, item),
        }
    } else {
        let note = inputs
            .notes
            .get_mut(candidate.path.as_str())
            .context("Unknown planning input")?;
        *note = content.to_owned();
    }
    let after = inputs.forecast(&BTreeMap::new());
    Ok(EditForecast {
        before,
        after,
        fingerprint,
    })
}

fn check_links(workspace: &Workspace) -> Result<()> {
    // Do not silently omit linked PBI files from a capacity calculation.
    for folder in MANAGED {
        let path = workspace.path(folder)?;
        if !path.exists() {
            continue;
        }
        for entry in walkdir::WalkDir::new(path).follow_links(false) {
            ensure!(
                !entry?.file_type().is_symlink(),
                "Planning inputs cannot contain symlinks"
            );
        }
    }
    Ok(())
}

const INPUTS: [&str; 4] = [
    crate::schedule::ITERATIONS,
    crate::schedule::PLANNING,
    "00_Governance/Project.md",
    crate::schedule::PEOPLE,
];

pub(crate) struct PinnedInputs {
    pub pins: BTreeMap<String, String>,
    pub items: Vec<Document>,
    discussions: Vec<Document>,
    decisions: Decisions,
    notes: BTreeMap<&'static str, String>,
    catalog: Catalog,
}

impl PinnedInputs {
    pub fn capture(w: &Workspace) -> Result<Self> {
        // Stored scenarios and published reports require a complete input set.
        let (inputs, _) = Self::capture_for_forecast(w, None)?;
        for path in INPUTS {
            inputs.note(path)?;
        }
        Ok(inputs)
    }

    fn note(&self, path: &str) -> Result<&str> {
        self.notes
            .get(path)
            .map(String::as_str)
            .with_context(|| format!("Missing planning input: {path}"))
    }

    fn capture_for_forecast(w: &Workspace, item: Option<&Document>) -> Result<(Self, Decisions)> {
        check_links(w)?;
        let settings = "00_Governance/Settings.md";
        let settings_hash = hash(w.read(settings)?.as_bytes());
        let catalog = Catalog::load(w)?;
        let mut pins = BTreeMap::from([(settings.into(), settings_hash), catalog.source.clone()]);
        let mut notes = BTreeMap::new();
        for path in INPUTS {
            // Absence is represented by a missing pin. A forecast may stop
            // at empty iterations before it needs the next note.
            if !w.path(path)?.try_exists()? {
                continue;
            }
            let text = w.read(path)?;
            pins.insert(path.into(), hash(text.as_bytes()));
            notes.insert(path, text);
        }
        let docs = w.documents()?;
        let (decisions, edited) = crate::runtime::applicability_for_edit(w, &docs, item)?;
        for (path, decision) in &decisions {
            pins.insert(
                format!("estimate:{path}"),
                hash(&serde_json::to_vec(decision)?),
            );
        }
        let discussions = docs
            .iter()
            .filter(|d| managed(d) && d.metadata.get("calculations").is_some())
            .cloned()
            .collect();
        let items: Vec<_> = docs
            .into_iter()
            .filter(|d| managed(d) && d.kind == "pbi")
            .collect();
        pins.extend(items.iter().map(|d| (d.path.clone(), d.hash.clone())));
        Ok((
            Self {
                pins,
                decisions,
                discussions,
                items,
                notes,
                catalog,
            },
            edited,
        ))
    }

    pub fn forecast(&self, moves: &BTreeMap<String, Option<i64>>) -> Result<Forecast> {
        self.calculate(moves, || {
            let mut docs = self.items.clone();
            for doc in &mut docs {
                if let Some(sprint) = doc.id.as_ref().and_then(|id| moves.get(id)) {
                    doc.metadata["sprint"] = json!(sprint);
                }
            }
            Ok(docs)
        })
    }

    pub fn forecast_edits(&self, changes: &BTreeMap<&str, &str>) -> Result<Forecast> {
        self.calculate(&BTreeMap::new(), || {
            let mut docs = self.items.clone();
            for doc in &mut docs {
                if let Some(content) = changes.get(doc.path.as_str()) {
                    (doc.metadata, doc.body) = parse_note(content)?;
                }
            }
            Ok(docs)
        })
    }

    fn calculate(
        &self,
        moves: &BTreeMap<String, Option<i64>>,
        documents: impl FnOnce() -> Result<Vec<Document>>,
    ) -> Result<Forecast> {
        calculate_from(
            &self.catalog,
            |path| parse_note(self.note(path)?).with_context(|| path.to_owned()),
            documents,
            &self.decisions,
            moves,
        )
    }
}

type Capacities = BTreeMap<(i64, String), Capacity>;
struct Input {
    line: usize,
    sprint: i64,
    role: String,
    operands: Value,
}
fn allocations(
    body: &str,
    project: &str,
    calendar: Option<(&BTreeMap<i64, Period>, NaiveDate)>,
) -> Result<(Capacities, Vec<Input>)> {
    let mut lines = Vec::new();
    let mut caps: BTreeMap<(i64, String), Capacity> = BTreeMap::new();
    let mut allocation: BTreeMap<(String, i64), f64> = BTreeMap::new();
    let mut calendars = BTreeMap::new();
    let mut keys = BTreeSet::new();
    for (line, row) in indexed_table(
        body,
        &[
            "Person", "Role", "Sprint", "Project", "FTE", "Workdays", "Absence", "Focus", "Reserve",
        ],
    )? {
        let sprint: i64 = row[2].parse().context("Sprint must be an integer")?;
        let person = &row[0];
        let role = &row[1];
        let key = (person.clone(), sprint, row[3].clone(), role.clone());
        ensure!(
            !person.is_empty()
                && !role.is_empty()
                && !row[3].is_empty()
                && keys.insert(key)
                && calendar.is_none_or(|(periods, _)| periods.contains_key(&sprint)),
            "Invalid or duplicate person allocation"
        );
        let (fte, days, absence, focus, reserve) = (
            number(&row[4])?,
            number(&row[5])?,
            number(&row[6])?,
            number(&row[7])?,
            number(&row[8])?,
        );
        let available = available_days(fte, days, absence, focus, reserve)?;
        let active = if let Some((periods, as_of)) = calendar {
            let period = &periods[&sprint];
            let window = ((period.end - period.start.max(as_of)).num_days() + 1).max(0);
            ensure!(
                days <= window as f64,
                "Remaining workdays exceed remaining calendar days"
            );
            period.end >= as_of
        } else {
            true
        };
        let key = (person.clone(), sprint);
        let allocated = allocation.entry(key.clone()).or_default();
        *allocated += fte;
        ensure!(
            *allocated <= 1. + 1e-9,
            "Person overallocated across roles/projects: {person}, Sprint {sprint}"
        );
        if let Some(previous) = calendars.insert(key, days) {
            ensure!(
                previous == days,
                "Conflicting remaining workdays for same person/Sprint"
            );
        }
        if row[3] != project {
            continue;
        }
        let cap = caps
            .entry((sprint, role.clone()))
            .or_insert_with(|| Capacity {
                sprint,
                role: role.clone(),
                ..Default::default()
            });
        if active {
            lines.push(Input{line, sprint, role:role.clone(),operands:json!({"fte":fte,"workdays":days,"absence":absence,"focus":focus,"reserve":reserve,"days":available})});
            cap.capacity = finite(cap.capacity + available)?;
        }
    }
    if caps.is_empty() {
        return Err(Incomplete("No allocations for current project").into());
    }
    Ok((caps, lines))
}

/// Nominal allocation arithmetic for discussion. Without the iteration calendar
/// this has no scheduling, remaining-effort or delivery semantics.
pub(crate) fn nominal(people: &str, project: &str) -> Result<(Vec<usize>, Value)> {
    let (_, body) = parse_note(people)?;
    let (caps, inputs) = allocations(&body, project, None)?;
    let mut lines = inputs.into_iter().map(|v| v.line).collect::<Vec<_>>();
    let offset = people.lines().count() - body.lines().count();
    for line in &mut lines {
        *line += offset;
    }
    let mut totals = BTreeMap::<String, f64>::new();
    let mut rows = Vec::new();
    for ((sprint, role), cap) in caps {
        let total = totals.entry(role.clone()).or_default();
        *total = finite(*total + cap.capacity)?;
        rows.push(json!({"sprint":sprint,"role":role,"person_days":cap.capacity}));
    }
    Ok((
        lines,
        json!({"project":project,"by_period":rows,"total_person_days":totals}),
    ))
}

fn calendar(body: &str) -> Result<BTreeMap<i64, Period>> {
    let mut periods = BTreeMap::new();
    for row in table(body, &["Sprint", "Start", "End", "Goal"])? {
        let sprint: i64 = row[0].parse().context("Sprint must be an integer")?;
        let period = Period {
            sprint,
            start: date(&row[1])?,
            end: date(&row[2])?,
            goal: row[3].clone(),
        };
        ensure!(
            period.end >= period.start && !periods.contains_key(&sprint),
            "Duplicate, inverted or overlapping iterations"
        );
        periods.insert(sprint, period);
    }
    if periods.is_empty() {
        return Err(Incomplete(
            "Planning is not configured: add periods to 06_Delivery/Iterations.md",
        )
        .into());
    }
    let mut ordered: Vec<_> = periods.values().collect();
    ordered.sort_by_key(|p| p.start);
    ensure!(
        ordered.windows(2).all(|p| p[1].start > p[0].end),
        "Duplicate, inverted or overlapping iterations"
    );
    Ok(periods)
}

pub(crate) fn scenario(
    people: &str,
    project: &str,
    iterations: &str,
    settings: &str,
) -> Result<Value> {
    let calendar_body = parse_note(iterations)?.1;
    let periods = calendar(&calendar_body)?;
    let calendar_offset = iterations.lines().count() - calendar_body.lines().count();
    let mut period_lines = BTreeMap::new();
    for (n, row) in indexed_table(&calendar_body, &["Sprint", "Start", "End", "Goal"])? {
        period_lines.insert(row[0].parse::<i64>()?, calendar_offset + n);
    }
    let as_of = optional_date(&parse_note(settings)?.0, "as_of")?
        .context("Set Planning.as_of before calculating")?;
    let (_, body) = parse_note(people)?;
    let (caps, lines) = allocations(&body, project, Some((&periods, as_of)))?;
    let offset = people.lines().count() - body.lines().count();
    let rows=caps.into_iter().filter(|((s,_),_)|periods[s].end>=as_of).map(|((s,role),c)|{
        let operands=lines.iter().filter(|r|r.sprint==s && r.role==role).map(|r|{let mut v=r.operands.clone();v["line"]=json!(r.line+offset);v}).collect::<Vec<_>>();
        json!({"period":s,"role":role,"as_of":as_of,"calendar_line":period_lines[&s],"start":periods[&s].start,"end":periods[&s].end,"person_days":c.capacity,"operands":operands})
    }).collect::<Vec<_>>();
    Ok(json!(rows))
}

pub(crate) fn pert(o: f64, m: f64, p: f64) -> Result<f64> {
    ensure!(0. <= o && o <= m && m <= p, "Expected 0 <= O <= M <= P");
    finite((o + 4. * m + p) / 6.)
}

fn calculate_from(
    t: &Catalog,
    read_input: impl Fn(&str) -> Result<(Value, String)>,
    documents: impl FnOnce() -> Result<Vec<Document>>,
    decisions: &Decisions,
    moves: &BTreeMap<String, Option<i64>>,
) -> Result<Forecast> {
    let (_, body) = read_input("06_Delivery/Iterations.md")?;
    let periods = calendar(&body)?;
    let (config, _) = read_input("06_Delivery/Planning.md")?;
    let as_of = optional_date(&config, "as_of")?.ok_or(Incomplete(
        "Planning is not configured: set as_of in 06_Delivery/Planning.md to YYYY-MM-DD",
    ))?;
    let (project, _) = read_input("00_Governance/Project.md")?;
    let project = project["id"]
        .as_str()
        .context("Project needs a stable id")?;
    let (_, body) = read_input("06_Delivery/People.md")?;
    let (mut caps, _) = allocations(&body, project, Some((&periods, as_of)))?;
    let docs: Vec<_> = documents()?
        .into_iter()
        .filter(|d| managed(d) && d.kind == "pbi" && d.id.is_some())
        .collect();
    let ids: BTreeMap<_, _> = docs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.as_deref().unwrap(), i))
        .collect();
    ensure!(ids.len() == docs.len(), "Duplicate PBI ID");
    let mut graph: Vec<Vec<usize>> = vec![vec![]; docs.len()];
    let mut items = vec![];
    let mut messages = vec![];
    for (i, d) in docs.iter().enumerate() {
        let id = d.id.as_ref().unwrap();
        let m = &d.metadata;
        let state = m["delivery_status"].as_str().unwrap_or("");
        ensure!(
            [
                "proposed",
                "ready",
                "in_progress",
                "blocked",
                "done",
                "cancelled"
            ]
            .contains(&state),
            "Invalid delivery_status: {id}"
        );
        if let Some(refs) = m.get("depends_on") {
            for reference in refs.as_array().context("depends_on must be a list")? {
                let dep = dependency(
                    reference.as_str().context("Dependency must be a link")?,
                    &docs,
                )?;
                graph[i].push(ids[dep]);
            }
        }
        let sprint = if m["sprint"].is_null() {
            None
        } else {
            Some(
                m["sprint"]
                    .as_i64()
                    .with_context(|| format!("Invalid Sprint: {id}"))?,
            )
        };
        let mut item = Item {
            id: id.clone(),
            path: d.path.clone(),
            delivery_status: state.into(),
            sprint,
            original: None,
            remaining: None,
            assignment_status: "inactive".into(),
            estimate_issue: None,
            applicability: None,
            historical_comparison: None,
        };
        if matches!(state, "done" | "cancelled") {
            item.remaining = Some(0.);
            items.push(item);
            continue;
        }
        if let Some(s) = sprint {
            ensure!(periods.contains_key(&s), "Invalid Sprint: {id}");
        }
        let estimates = (|| -> Result<_> {
            let initial = estimates::initial(&d.metadata, &d.body)?;
            let remaining = if matches!(state, "in_progress" | "blocked") {
                effort(&d.body, true)?
            } else {
                initial.clone()
            };
            Ok((sum(initial.values().copied())?, remaining))
        })();
        let mut comparison = false;
        let estimate = if let Some(basis) = decisions
            .get(&d.path)
            .filter(|b| b.state != EstimateState::ThreePoint)
        {
            item.applicability = Some(basis.clone());
            item.historical_comparison = estimates.as_ref().ok().map(|v| v.0);
            if let EstimateState::ExpectedOnly(days) = basis.state {
                item.remaining = Some(days);
            }
            comparison = sprint.is_some() && moves.contains_key(id);
            let label = match (&basis.state, t.language.as_str()) {
                (EstimateState::ExpectedOnly(days), "zh-TW") => {
                    format!(msg!(fmt zh_tw.planning.expected_only), days = days)
                }
                (EstimateState::ExpectedOnly(days), _) => {
                    format!(msg!(fmt planning.expected_only), days = days)
                }
                (_, "zh-TW") => msg!(zh_tw.planning.pending).to_owned(),
                _ => msg!(planning.pending).to_owned(),
            };
            let comparison_label = if t.language == "zh-TW" {
                msg!(zh_tw.planning.historical_only)
            } else {
                msg!(planning.historical_only)
            };
            messages.push(format!("{id}: {label}. {comparison_label}."));
            if comparison {
                Some(
                    estimates
                        .with_context(|| format!("{id}: unavailable historical simulation"))?
                        .1,
                )
            } else {
                None
            }
        } else {
            item.applicability = decisions.get(&d.path).cloned();
            match estimates {
                Ok((initial, remaining)) => {
                    item.original = Some(initial);
                    item.remaining = Some(sum(remaining.values().copied())?);
                    Some(remaining)
                }
                Err(e) if sprint.is_some() => return Err(e.context(id.clone())),
                Err(e) => {
                    let kind = if e.is::<MissingEstimate>() {
                        "missing"
                    } else {
                        "invalid"
                    };
                    item.estimate_issue = Some(EstimateIssue {
                        kind: kind.into(),
                        message: format!("{id}: {e:#}"),
                    });
                    None
                }
            }
        };
        item.assignment_status = if comparison {
            "historical_simulation"
        } else if item
            .applicability
            .as_ref()
            .is_some_and(|a| a.state != EstimateState::ThreePoint)
        {
            if sprint.is_some() {
                "assignment_needs_review"
            } else if item.remaining.is_some() {
                "expected_only_unassigned"
            } else {
                "pending_estimate"
            }
        } else {
            match (sprint, &estimate) {
                (Some(_), _) => "assigned",
                (None, Some(_)) => "estimated_unassigned",
                (None, None) => "unestimated",
            }
        }
        .into();
        if let Some(sprint) = sprint {
            let period = &periods[&sprint];
            ensure!(
                period.end >= as_of,
                "{id}: unfinished work assigned to a past Sprint; reschedule it"
            );
            if estimate.is_none() {
                for c in caps.values_mut().filter(|c| c.sprint == sprint) {
                    c.incomplete_items.push(id.clone());
                }
            }
            for (role, amount) in estimate.into_iter().flatten() {
                let cap = caps.get_mut(&(sprint, role.clone())).with_context(|| {
                    format!("{id}: no capacity row for {role}, Sprint {sprint}")
                })?;
                cap.effort = finite(cap.effort + amount)?;
                if amount != 0. {
                    cap.items.push(id.clone());
                }
            }
            if state == "blocked" {
                messages.push(t.render("blocked", &[("id", id.clone())])?);
            }
            if let Some(ready) = optional_date(m, "ready_after")? {
                let key = if ready > period.end {
                    Some("external_late")
                } else if ready > period.start.max(as_of) {
                    Some("external_wait")
                } else {
                    None
                };
                if let Some(key) = key {
                    messages.push(t.render(key, &[("id", id.clone())])?);
                }
            }
            if optional_date(m, "due_date")?.is_some_and(|d| period.end > d) {
                messages.push(t.render("deadline", &[("id", id.clone())])?);
            }
        }
        items.push(item);
    }
    // Iterative cycle detection avoids recursion depth depending on project size.
    let mut counts: Vec<_> = graph.iter().map(Vec::len).collect();
    let mut downstream = vec![vec![]; graph.len()];
    for (i, deps) in graph.iter().enumerate() {
        for dep in deps {
            downstream[*dep].push(i);
        }
    }
    let mut ready: VecDeque<_> = counts
        .iter()
        .enumerate()
        .filter_map(|(i, n)| (*n == 0).then_some(i))
        .collect();
    let mut visited = 0;
    while let Some(i) = ready.pop_front() {
        visited += 1;
        for next in &downstream[i] {
            counts[*next] -= 1;
            if counts[*next] == 0 {
                ready.push_back(*next);
            }
        }
    }
    ensure!(visited == graph.len(), "Cyclic PBI dependencies");
    for (i, deps) in graph.iter().enumerate() {
        let item = &items[i];
        if matches!(item.delivery_status.as_str(), "done" | "cancelled") || item.sprint.is_none() {
            continue;
        }
        for dep in deps {
            let dep = &items[*dep];
            let key = match dep.delivery_status.as_str() {
                "done" => None,
                "cancelled" => Some("dep_cancelled"),
                _ if dep.sprint.is_none() => Some("dep_unscheduled"),
                _ if dep.sprint > item.sprint => Some("dep_later"),
                _ if dep.sprint == item.sprint => Some("dep_same"),
                _ => None,
            };
            if let Some(key) = key {
                messages.push(t.render(key, &[("id", item.id.clone()), ("dep", dep.id.clone())])?);
            }
        }
    }
    Ok(Forecast {
        as_of,
        periods: periods.into_values().collect(),
        caps: caps.into_values().collect(),
        items,
        messages,
    })
}

fn render(plan: &Forecast, t: &Catalog) -> Result<String> {
    let assigned = sum(plan
        .items
        .iter()
        .filter(|i| i.sprint.is_some())
        .filter_map(|i| i.remaining))?;
    let unassigned = sum(plan
        .items
        .iter()
        .filter(|i| i.sprint.is_none())
        .filter_map(|i| i.remaining))?;
    let unknown = plan
        .items
        .iter()
        .filter(|i| i.sprint.is_none() && i.remaining.is_none())
        .count();
    let mut body = format!(
        "# {}\n\n{}\n\n",
        t.text("plan_title")?,
        t.render(
            "plan_intro",
            &[
                ("date", plan.as_of.to_string()),
                ("assigned:.2f", format!("{assigned:.2}")),
                ("unassigned:.2f", format!("{unassigned:.2}")),
                ("unknown", unknown.to_string())
            ]
        )?
    );
    if plan
        .items
        .iter()
        .any(|i| i.assignment_status == "assignment_needs_review")
    {
        body.push_str(if t.language == "zh-TW" {
            msg!(zh_tw.planning.scheduled_subtotal)
        } else {
            msg!(planning.scheduled_subtotal)
        });
    }
    if !plan
        .items
        .iter()
        .any(|i| i.sprint.is_some() && !matches!(i.delivery_status.as_str(), "done" | "cancelled"))
    {
        body.push_str(&format!("> {}\n\n", t.text("empty_schedule")?));
    }
    body.push_str(&format!(
        "{}\n\n| Sprint | Start | End | Goal |\n|---|---|---|---|\n",
        t.text("plan_basis")?
    ));
    for p in &plan.periods {
        body.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            p.sprint, p.start, p.end, p.goal
        ));
    }
    body.push_str(&format!(
        "\n{}\n|---|---|---:|---:|---:|---|\n",
        t.text("capacity_header")?
    ));
    for c in &plan.caps {
        if !c.incomplete_items.is_empty() {
            let label = if t.language == "zh-TW" {
                msg!(zh_tw.planning.incomplete_demand)
            } else {
                msg!(planning.incomplete_demand)
            };
            body.push_str(&format!(
                "| {} | {} | {:.2} | {:.2} | ? | {} ({}) |\n",
                c.sprint,
                c.role,
                c.effort,
                c.capacity,
                label,
                c.incomplete_items.join(", ")
            ));
            continue;
        }
        let gap = capacity_balance(c.capacity, c.effort)?;
        body.push_str(&format!(
            "| {} | {} | {:.2} | {:.2} | {:.2} | {} |\n",
            c.sprint,
            c.role,
            c.effort,
            c.capacity,
            gap,
            t.text(if gap < -1e-9 { "overload" } else { "within" })?
        ));
    }
    body.push_str(&format!(
        "\n## {}\n\n{}\n|---|---|---:|---:|---|\n",
        t.text("items_title")?,
        t.text("items_header")?
    ));
    for i in &plan.items {
        body.push_str(&format!(
            "| [[{}]] | {} | {} | {} | {} |\n",
            i.path.trim_end_matches(".md"),
            i.delivery_status,
            i.original
                .map(|n| format!("{n:.2}"))
                .unwrap_or(t.text("not_counted")?),
            i.remaining
                .map(|n| format!("{n:.2}"))
                .unwrap_or(t.text("unestimated")?),
            i.sprint
                .map(|s| s.to_string())
                .unwrap_or(t.text("unscheduled")?)
        ));
    }
    for item in &plan.items {
        if let Some(value) = item.historical_comparison {
            let label = if t.language == "zh-TW" {
                msg!(zh_tw.planning.historical_estimate)
            } else {
                msg!(planning.historical_estimate)
            };
            body.push_str(&format!("\n> {} · {label}: {value:.2}\n", item.id));
        }
    }
    for issue in plan
        .items
        .iter()
        .filter_map(|i| i.estimate_issue.as_ref())
        .filter(|e| e.kind == "invalid")
    {
        body.push_str(&format!("\n> {}\n", issue.message));
    }
    let messages = if plan.messages.is_empty() {
        t.text("no_conflict")?
    } else {
        plan.messages
            .iter()
            .map(|s| format!("- {s}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    body.push_str(&format!(
        "\n## {}\n\n{}\n\n## {}\n\n{}",
        t.text("dependencies")?,
        messages,
        t.text("decisions")?,
        t.text("plan_decisions")?
    ));
    Ok(body)
}

/// Generate a report and the same tool envelope as the PM helper. No Python process is started.
pub fn run(workspace: &Workspace, args: &[String]) -> Result<Value> {
    if args == ["--help"] {
        let help = msg!(planning.help);
        return Ok(
            json!({"exit_code":0,"successful":true,"stdout":help,"stderr":"","reports":[],"engine":"rust"}),
        );
    }
    ensure!(args.is_empty(), "plan accepts no arguments (use --help)");
    crate::scenarios::require_no_pending_apply(workspace)?;
    run_at(workspace, Utc::now())
}

// Only the tool envelope has a wall clock. The citable file is a deterministic
// projection of one captured planning snapshot, including blocked outcomes.
fn run_at(workspace: &Workspace, now: chrono::DateTime<Utc>) -> Result<Value> {
    let generated_at = now.to_rfc3339_opts(SecondsFormat::Secs, true);
    let dest = workspace.path(REPORT)?;
    let previous = read_report(&dest)?;
    let inputs = match workspace
        .check_document_id("REPORT-PLAN", Some(REPORT))
        .and_then(|_| PinnedInputs::capture(workspace))
    {
        Ok(p) => p,
        Err(error) => {
            // Locale problems are hard failures as before. Without a safe
            // capture there is no verifiable report to publish.
            Catalog::load(workspace)?;
            return Ok(
                json!({"exit_code":2,"successful":false,"stdout":"","stderr":format!("{error:#}"),"reports":[],"forecast":null,"totals":null,"engine":"rust","generated_at":generated_at}),
            );
        }
    };
    let catalog = &inputs.catalog;
    let title = catalog.text("plan_title")?;
    let result=inputs.forecast(&BTreeMap::new())
        .and_then(|plan| {
            let known=sum(plan.items.iter().filter_map(|i|i.remaining)).context("Total remaining effort overflow")?;
            let pending=plan.items.iter().filter(|i|i.remaining.is_none()).count();
            let totals=json!({"known_remaining":known,"pending_items":pending,"total_remaining":(pending==0).then_some(known)});
            Ok((render(&plan,catalog)?,plan,totals))
        });
    let (body, status, error, forecast, totals) = match result {
        Ok((body, plan, totals)) => (body, "forecast", String::new(), Some(plan), totals),
        Err(e) => {
            let error = format!("{e:#}");
            (
                format!(
                    "# {title}\n\n{}",
                    catalog.render("plan_failed", &[("error", error.clone())])?
                ),
                "blocked",
                error,
                None,
                Value::Null,
            )
        }
    };
    let snapshot = hash(&serde_json::to_vec(&(
        "pm-plan-v1",
        &inputs.pins,
        &forecast,
        &totals,
        status,
        &body,
    ))?);
    let content = note(
        json!({"id":"REPORT-PLAN","type":"report","title":title,"language":catalog.language,"workflow_status":status,"plan_snapshot_sha256":snapshot}),
        &body,
    )?;
    publish_report(
        workspace,
        &dest,
        previous.as_deref(),
        &inputs.pins,
        &content,
    )?;
    // A comparison is a scenario, never a scheduled PBI or an input
    // to the formal report. Resolve against the current claim store.
    let discussions = inputs
        .discussions
        .iter()
        .map(|d| crate::claims::scenario_summary(workspace, d))
        .collect::<Vec<_>>();
    Ok(
        json!({"discussion_scenarios":discussions,"generated_at":generated_at,"exit_code":if error.is_empty() {0} else {2}, "successful":error.is_empty(), "stdout":format!("{}\n",workspace.path(REPORT)?.display()), "stderr":error, "reports":[{"path":REPORT,"sha256":hash(content.as_bytes()),"content":content}], "forecast":forecast,"totals":totals,"engine":"rust"}),
    )
}

fn publish_report(
    workspace: &Workspace,
    dest: &std::path::Path,
    previous: Option<&[u8]>,
    pins: &BTreeMap<String, String>,
    content: &str,
) -> Result<()> {
    let verify = || -> Result<()> {
        crate::scenarios::require_no_pending_apply(workspace)?;
        ensure!(
            PinnedInputs::capture(workspace)?.pins == *pins,
            "Planning inputs changed during calculation; rerun pm plan"
        );
        ensure!(
            workspace.path(REPORT)? == dest && read_report(dest)?.as_deref() == previous,
            "Plan report changed during calculation; rerun pm plan"
        );
        Ok(())
    };
    if previous == Some(content.as_bytes()) {
        verify()?;
    } else {
        atomic_write_with(dest, content.as_bytes(), |_| verify())?;
    }
    Ok(())
}

fn read_report(dest: &std::path::Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(dest) {
        Ok(bytes) => {
            let (meta, _) = parse_note(std::str::from_utf8(&bytes)?)?;
            ensure!(
                meta["type"] == "report"
                    && (meta.get("id").is_none() || meta["id"] == "REPORT-PLAN"),
                "The report path contains a different record"
            );
            Ok(Some(bytes))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Used by Chat, structured editing, individual moves and batch review.
/// Eligibility for an intentional assignment. Forecasts and scenario
/// comparisons do not authorize writes. Callers retain their preview checks.
pub(crate) fn require_assignment(w: &Workspace, path: &str, m: &Value, body: &str) -> Result<()> {
    ensure!(
        m["owner"].as_str().is_some_and(|s| !s.trim().is_empty()),
        "OWNERSHIP: record the actual owner before assigning a Sprint. Keep sprint null and put tentative periods in an advisory plan or scenario."
    );
    require_applicable(w, path, m, body)
}

fn require_applicable(w: &Workspace, path: &str, m: &Value, body: &str) -> Result<()> {
    let mut docs = w.documents()?;
    let proposed = crate::records::parse_document(path, &note(m.clone(), body)?)?;
    if let Some(d) = docs.iter_mut().find(|d| d.path == path) {
        *d = proposed;
    } else {
        docs.push(proposed);
    }
    let decisions = crate::runtime::applicability(w, &docs)?;
    docs.retain(|d| managed(d) && d.kind == "pbi" && d.id.is_some());
    // Follow only unfinished prerequisites of this exact candidate. Mark
    // the end of each visit so shared ancestors do not look like cycles.
    let mut stack = vec![(path, Some(m))];
    let mut active = BTreeSet::new();
    let mut checked = BTreeSet::new();
    while let Some((p, visit)) = stack.pop() {
        let Some(meta) = visit else {
            active.remove(p);
            checked.insert(p);
            continue;
        };
        if checked.contains(p) || meta["delivery_status"] == "done" {
            continue;
        }
        ensure!(active.insert(p), "Cyclic PBI dependencies");
        stack.push((p, None));
        if let Some(a) = decisions.get(p) {
            ensure!(
                a.state == EstimateState::ThreePoint,
                "ESTIMATE_APPLICABILITY: {p}: confirm current role O/M/P for this scope before assigning; expected-only and historical comparisons cannot allocate capacity ({})",
                a.question
            );
        }
        let Some(refs) = meta.get("depends_on") else {
            continue;
        };
        for reference in refs.as_array().context("depends_on must be a list")? {
            let id = dependency(reference.as_str().context("Expected dependency")?, &docs)?;
            let dep = docs
                .iter()
                .find(|d| d.id.as_deref() == Some(id))
                .context("Missing predecessor")?;
            stack.push((&dep.path, Some(&dep.metadata)));
        }
    }
    Ok(())
}

// Structured transcription of participant G3 lines 3 and 5, SHA-256
// 184b43aa10a9f4799e301dec97feb7db152b3181583e94a23fcb6604b3032302.
// The planning engine does not infer inputs from free text.
#[test]
fn conditional_manual_fill_capacity() -> Result<()> {
    let development = [(12., 18.), (18., 26.), (10., 16.), (8., 14.), (8., 15.)];
    let low = sum(development.iter().map(|p| p.0))?;
    let high = sum(development.iter().map(|p| p.1))?;
    let months =
        [20., 19., 21., 19.].map(|days| available_days(0.75, days, 0., 0.8, 0.15).map(|v| v * 2.));
    let capacity = sum(months.into_iter().collect::<Result<Vec<_>>>()?.into_iter())?;
    assert_eq!((low, high), (56., 89.));
    assert!((capacity - 80.58).abs() < 1e-9);
    assert!((capacity_balance(capacity, high)? + 8.42).abs() < 1e-9);
    assert!(capacity_balance(capacity, low)? > 0.);
    assert!(available_days(1.5, 20., 0., 0.8, 0.15).is_err());
    Ok(())
}

// Only an explicitly cited, content-addressed scenario is numeric input.
// Free-form resource notes and generated plans are never parsed as estimates.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscussionInputs {
    schema: String,
    condition: String,
    start_month: String,
    workdays: Vec<u8>,
    developers: u8,
    fte_each: f64,
    focus: f64,
    reserve: f64,
    absence_each: Vec<f64>,
    development_ranges: Vec<(String, f64, f64)>,
}

// The author may propose a transcription, never approve an estimate. The
// original source lines, published premise, independent review and explicit
// operator preview remain required. Do not parse prose into official effort.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    start_line: usize,
    end_line: usize,
    scenario: DiscussionInputs,
}

pub(crate) fn discussion_input(
    meta: &Value,
    raw: &str,
    language: &str,
) -> Result<(String, String, usize, usize)> {
    let (comparison, start, end) = discussion_result(meta, raw, language)?;
    Ok((comparison.condition, comparison.line, start, end))
}

pub(crate) struct DiscussionComparison {
    condition: String,
    pub(crate) line: String,
    pub(crate) demand: (f64, f64),
    pub(crate) capacity: f64,
    pub(crate) shortfall: f64,
}

pub(crate) fn discussion_result(
    meta: &Value,
    raw: &str,
    language: &str,
) -> Result<(DiscussionComparison, usize, usize)> {
    let Some(value) = meta.get("capacity_observation") else {
        return Ok((discussion_comparison(raw, language)?, 1, 1));
    };
    let obs:Observation=serde_json::from_value(value.clone()).context("Expected capacity_observation {start_line,end_line,scenario} with development-window-v1 fields")?;
    let Observation {
        start_line,
        end_line,
        scenario: d,
    } = obs;
    ensure!(
        start_line > 0 && start_line <= end_line && end_line <= raw.lines().count(),
        "Invalid capacity source line interval"
    );
    let excerpt = raw
        .lines()
        .skip(start_line - 1)
        .take(end_line - start_line + 1)
        .collect::<Vec<_>>()
        .join("\n");
    ensure!(
        excerpt.len() <= 2048
            && !excerpt.trim().is_empty()
            && serde_json::to_vec(value)?.len() <= 3072,
        "Use one short, inspectable capacity passage"
    );
    // Require the concrete numeric inputs and each named range in the
    // evidence. Presence cannot prove interpretation, so show both to users.
    let numbers: Vec<_> = excerpt
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .filter_map(|v| v.trim_end_matches('.').parse::<f64>().ok())
        .collect();
    let mut cursor = 0;
    for day in &d.workdays {
        cursor += numbers[cursor..]
            .iter()
            .position(|n| *n == f64::from(*day))
            .context("Workdays must appear in order in the cited passage")?
            + 1;
    }
    let year = d
        .start_month
        .split('-')
        .next()
        .context("Missing scenario year")?;
    ensure!(
        excerpt.contains(year)
            && [d.fte_each, d.focus, d.reserve]
                .iter()
                .all(|n| numbers.contains(n))
            && d.absence_each
                .iter()
                .all(|n| *n == 0. || numbers.contains(n)),
        "Recheck capacity assumptions against the cited lines"
    );
    for (label, low, high) in &d.development_ranges {
        let tail = excerpt
            .split_once(label)
            .context("Copy each development range label verbatim")?
            .1;
        let range: Vec<_> = tail
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .filter_map(|v| v.trim_end_matches('.').parse::<f64>().ok())
            .take(2)
            .collect();
        ensure!(
            range == [*low, *high],
            "Range does not match the cited source for {label}"
        );
    }
    Ok((
        calculate_discussion(d, language, true)?,
        start_line,
        end_line,
    ))
}

fn discussion_comparison(raw: &str, language: &str) -> Result<DiscussionComparison> {
    ensure!(
        raw.lines().count() == 1 && raw.len() <= 1024,
        "Expected one short JSON scenario line"
    );
    let d: DiscussionInputs =
        serde_json::from_str(raw).context("Expected structured development scenario")?;
    calculate_discussion(d, language, false)
}
fn calculate_discussion(
    d: DiscussionInputs,
    language: &str,
    transcription: bool,
) -> Result<DiscussionComparison> {
    let n = d.workdays.len();
    let plain = |s: &str| {
        !s.is_empty()
            && s.trim() == s
            && s.chars()
                .all(|c| c.is_alphanumeric() || " -，。、".contains(c))
    };
    // A transcript must match the published decision byte for byte. Accept
    // ordinary range and date punctuation without enabling Markdown markup.
    ensure!(
        plain(&d.condition)
            || transcription
                && !d.condition.trim().is_empty()
                && d.condition.chars().all(|c| c.is_alphanumeric()
                    || " ，。；：、（）,.!;-～〜–—／/「」『』％%:？?".contains(c)),
        "Expected a single plain-text published condition. Keep the exact decision, without Markdown or control characters"
    );
    ensure!(
        d.schema == "development-window-v1"
            && (1..=12).contains(&n)
            && d.absence_each.len() == n
            && d.developers > 0
            && d.fte_each > 0.
            && (1..=32).contains(&d.development_ranges.len()),
        "Incomplete conditional development scenario"
    );
    let start = date(&format!("{}-01", d.start_month))?;
    let mut capacity = 0.;
    let mut end = start;
    for (i, (&days, &absence)) in d.workdays.iter().zip(&d.absence_each).enumerate() {
        end = start
            .checked_add_months(chrono::Months::new(i as u32))
            .context("Invalid month")?;
        let next = end
            .checked_add_months(chrono::Months::new(1))
            .context("Invalid month")?;
        ensure!(
            days > 0 && i64::from(days) <= (next - end).num_days(),
            "Invalid workdays"
        );
        capacity = finite(
            capacity
                + available_days(d.fte_each, days.into(), absence, d.focus, d.reserve)?
                    * f64::from(d.developers),
        )?;
    }
    let mut ids = BTreeSet::new();
    for (id, lo, hi) in &d.development_ranges {
        ensure!(
            (plain(id) || transcription && plain(&id.replace(['/', '／'], " ")))
                && ids.insert(id)
                && *lo >= 0.
                && lo <= hi,
            "Expected distinct, ordered development ranges"
        );
    }
    let low = sum(d.development_ranges.iter().map(|v| v.1))?;
    let high = sum(d.development_ranges.iter().map(|v| v.2))?;
    let gap = (-capacity_balance(capacity, high)?).max(0.);
    ensure!(
        gap == 0. || gap >= 0.005,
        "Shortfall below report precision"
    );
    let condition = d.condition;
    let window = format!("{}–{}", d.start_month, end.format("%Y-%m"));
    let line = if language == "zh-TW" {
        format!(
            msg!(fmt zh_tw.planning.conditional_comparison),
            condition = condition,
            window = window,
            low = low,
            high = high,
            capacity = capacity,
            gap = gap
        )
    } else {
        format!(
            msg!(fmt planning.conditional_comparison),
            condition = condition,
            window = window,
            low = low,
            high = high,
            capacity = capacity,
            gap = gap
        )
    };
    Ok(DiscussionComparison {
        condition,
        line,
        demand: (low, high),
        capacity,
        shortfall: gap,
    })
}

#[test]
fn discussion_comparison_rejects_prose_and_unusable_inputs() {
    let raw = include_str!("../tests/fixtures/development-window.txt");
    for bad in [
        "Two people at 75% for March through June".to_string(),
        raw.replace("0.75", "1.5"),
        raw.replace("20,19", "32,19"),
        raw.replace("12,18", "18,12"),
        raw.replace("0,0,0,0", "0,0,0"),
        raw.replace("課程目錄及管理", "名額及名單"),
        raw.replace("developers", "qa"),
        raw.replace("0.15", "1.0"),
    ] {
        assert!(discussion_comparison(&bad, "zh-TW").is_err());
    }
    let line = discussion_comparison(raw, "zh-TW").unwrap().line;
    assert!(line.contains("高情境缺口 8.42 人日") && line.contains("測試工作量未知"));
}

#[test]
fn report_clock_is_not_evidence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let w = Workspace::at(dir.path().to_owned());
    let save =
        |path: &str, bytes: &str| atomic_write_with(&w.path(path)?, bytes.as_bytes(), |_| Ok(()));
    save(
        "tools/locales/en.json",
        include_str!("../../tools/locales/en.json"),
    )?;
    save(
        "00_Governance/Settings.md",
        &note(
            json!({"type":"settings","agent_language":"en","document_language":"en"}),
            "# Settings",
        )?,
    )?;
    for path in INPUTS {
        save(
            path,
            &note(
                json!({"type":"Reference","title":"Input","language":"en"}),
                "# Input",
            )?,
        )?;
    }
    let first = run_at(&w, "2026-01-01T00:00:00Z".parse()?)?;
    let later = run_at(&w, "2030-02-01T00:00:00Z".parse()?)?;
    assert_ne!(first["generated_at"], later["generated_at"]);
    assert_eq!(first["exit_code"], 2);
    assert_eq!(first["reports"], later["reports"]);
    assert_eq!(later["reports"][0]["content"], w.read(REPORT)?);
    save(
        crate::schedule::ITERATIONS,
        &note(
            json!({"type":"Reference"}),
            "| Sprint | Start | End | Goal |\n|---|---|---|---|\n| 1 | 2026-01-02 | 2026-01-05 | Test |",
        )?,
    )?;
    save(
        crate::schedule::PLANNING,
        &note(json!({"as_of":"2026-01-01"}), "# Planning")?,
    )?;
    save(
        "00_Governance/Project.md",
        &note(json!({"id":"PROJECT-TEST"}), "# Project")?,
    )?;
    save(
        crate::schedule::PEOPLE,
        &note(
            json!({"type":"Reference"}),
            "| Person | Role | Sprint | Project | FTE | Workdays | Absence | Focus | Reserve |\n|---|---|---|---|---|---|---|---|---|\n| X | Dev | 1 | PROJECT-TEST | 1 | 2 | 0.8 | 1 | 0 |",
        )?,
    )?;
    let a = run_at(&w, "2026-01-01T00:00:00Z".parse()?)?;
    let b = run_at(&w, "2030-02-01T00:00:00Z".parse()?)?;
    assert_eq!(a["exit_code"], 0, "{}", a["stderr"]);
    assert_ne!(a["generated_at"], b["generated_at"]);
    assert_eq!(a["reports"], b["reports"]);
    let pins = PinnedInputs::capture(&w)?.pins;
    let bytes = w.read(REPORT)?;
    save(
        crate::schedule::PLANNING,
        &note(json!({"as_of":"2026-01-02"}), "# Planning")?,
    )?;
    let err =
        publish_report(&w, &w.path(REPORT)?, Some(bytes.as_bytes()), &pins, "stale").unwrap_err();
    assert!(err.to_string().contains("inputs changed"));
    assert_eq!(w.read(REPORT)?, bytes);
    let pins = PinnedInputs::capture(&w)?.pins;
    save(REPORT, &format!("{bytes}\nExternal edit"))?;
    let err =
        publish_report(&w, &w.path(REPORT)?, Some(bytes.as_bytes()), &pins, "stale").unwrap_err();
    assert!(err.to_string().contains("report changed"));
    assert!(w.read(REPORT)?.ends_with("External edit"));
    for meta in [
        json!({"type":"report","id":"REPORT-OTHER"}),
        json!({"type":"pbi","id":"PBI-OTHER"}),
    ] {
        let other = note(meta, "# Other")?;
        save(REPORT, &other)?;
        assert!(
            run(&w, &[])
                .unwrap_err()
                .to_string()
                .contains("different record")
        );
        assert_eq!(w.read(REPORT)?, other);
    }
    Ok(())
}
