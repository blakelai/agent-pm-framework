//! A named expression occupies a whole line. Its preceding authored unit
//! owns applicability. Neither a citation nor a computed total assigns work.
use super::*;
mod material;
pub(crate) mod operands;
use crate::schedule::{PEOPLE, PLANNING};
const PROJECT: &str = "00_Governance/Project.md";
const CALENDAR: &str = "06_Delivery/Iterations.md";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    name: String,
    role: String,
    scope: String,
    source: String,
    line: usize,
    operation: Operation,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Capacity {
        periods: Vec<i64>,
    },
    Compare {
        periods: Vec<i64>,
        demand: Vec<[f64; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        estimate: Option<Value>,
    },
    Pert {
        optimistic: f64,
        likely: f64,
        pessimistic: f64,
    },
}
fn round(n: f64) -> f64 {
    (n * 100.).round() / 100.
}
fn balance(total: f64, demand: &[[f64; 2]]) -> Result<Value> {
    ensure!(
        !demand.is_empty()
            && demand
                .iter()
                .all(|[l, h]| *l >= 0. && l <= h && h.is_finite()),
        "demand needs ordered nonnegative [low,high] intervals"
    );
    let low = demand.iter().map(|p| p[0]).sum::<f64>();
    let high = demand.iter().map(|p| p[1]).sum::<f64>();
    ensure!((high * 100.).is_finite(), "Invalid demand total");
    Ok(
        json!({"low":low,"high":high,"balance_at_low":round(total-low),"balance_at_high":round(total-high)}),
    )
}
fn pinned(w: &Workspace, m: &Value, path: &str, line: usize) -> Result<String> {
    let data = w.read(path)?;
    let digest = hash(data.as_bytes());
    ensure!(
        line > 0
            && m["evidence_ranges"]
                .as_array()
                .is_some_and(|rs| rs.iter().any(|r| r["path"] == path
                    && r["sha256"] == digest
                    && r["start_line"].as_u64().is_some_and(|l| l <= line as u64)
                    && r["end_line"].as_u64().is_some_and(|l| l >= line as u64))),
        "Read and cite current {path} line {line} for calculations"
    );
    Ok(data)
}
fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars().all(|c| c.is_alphanumeric() || "-_ ".contains(c))
        && s.trim() == s
}
/// Recognize complete date tokens before intervals. Ambiguous chains
/// cannot be split into independent operands. Each interval gets its own
/// unique, ordered half-open byte span within the already pinned UTF-8 line.
type Intervals = (Vec<[f64; 2]>, Vec<[usize; 2]>);
fn intervals(line: &str) -> Result<Intervals> {
    let mut pairs = vec![];
    static TOKEN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
        r"[0-9]{4}(?:-[0-9]{1,2}-|/[0-9]{1,2}/)[0-9]{1,2}|([0-9]+(?:\.[0-9]+)?)\s*[–～~-]\s*([0-9]+(?:\.[0-9]+)?)",
    ).unwrap()
    });
    let token = &*TOKEN;
    let mut spans = Vec::new();
    for c in token.captures_iter(line) {
        let Some(low) = c.get(1) else { continue };
        let high = c.get(2).unwrap();
        let start = low.start();
        let end = high.end();
        // A decimal point belongs to the number only when adjacent.
        // Signs and range operators can bind across whitespace.
        let before = &line[..start];
        let after = &line[end..];
        let operator = ['-', '–', '～', '~', '−'];
        // A zero-padded hyphen pair can be a short date. Explicit
        // range operators retain the original digits and byte offsets.
        let ambiguous_date = line[low.end()..high.start()].trim() == "-"
            && [low.as_str(), high.as_str()]
                .iter()
                .all(|n| n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit()))
            && [low.as_str(), high.as_str()]
                .iter()
                .any(|n| n.len() == 2 && n.starts_with('0'));
        ensure!(
            !ambiguous_date
                && !before.ends_with('.')
                && !after
                    .strip_prefix('.')
                    .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
                && !before.trim_end().ends_with(operator)
                && !after.trim_start().starts_with(operator),
            "Ambiguous or overlapping interval at byte {start}. Use separate nonnegative low–high pairs"
        );
        let pair = [low.as_str().parse::<f64>()?, high.as_str().parse::<f64>()?];
        pairs.push(pair);
        spans.push([start, end]);
    }
    Ok((pairs, spans))
}
fn demand_spans(line: &str, expected: &[[f64; 2]]) -> Result<Vec<[usize; 2]>> {
    let (pairs, spans) = intervals(line)?;
    for (i, (pair, [start, end])) in pairs.iter().zip(&spans).enumerate() {
        ensure!(
            expected.get(i) == Some(pair),
            "demand[{i}] at bytes {start}..{end} expected {pair:?}, got {:?}. Supply every interval once in source order",
            expected.get(i)
        );
    }
    ensure!(
        spans.len() == expected.len(),
        "Expected {} demand intervals from the pinned line, received {}",
        spans.len(),
        expected.len()
    );
    Ok(spans)
}
/// Narrative numbers never become operands. Only a direct restatement of
/// a named output has a deterministic target. Broader claims need review.
fn check_premise(d: &Definition, line: &str, proof: &Value) -> Result<()> {
    ensure!(
        line.contains(&d.role),
        "calculations.{}: name role {} in the preceding applicability statement",
        d.name,
        d.role
    );
    static OUTPUT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?:(balance_at_low|balance_at_high|capacity|expected)\s*[:：=]|(低界短缺|高界短缺|低界餘裕|高界餘裕)\s*[:：=]?)\s*([+−-]?[0-9]+(?:\.[0-9]+)?)").unwrap()
    });
    for label in OUTPUT.captures_iter(line) {
        let key = label.get(1).or_else(|| label.get(2)).unwrap().as_str();
        let field = match key {
            "低界短缺" | "低界餘裕" => "balance_at_low",
            "高界短缺" | "高界餘裕" => "balance_at_high",
            _ => key,
        };
        if let Some(expected) = proof[field]
            .as_f64()
            .or_else(|| proof["comparison"][field].as_f64())
        {
            let amount = label[3].replace('−', "-").parse::<f64>()?;
            let signed = if key.ends_with("短缺") {
                -amount
            } else {
                amount
            };
            ensure!(
                signed == expected,
                "calculations.{}: {field} is {expected}, received {signed}. Use the generated row.",
                d.name
            );
        }
    }
    Ok(())
}
fn description(s: &str) -> bool {
    !s.trim().is_empty()
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

// Both a draft and a later audit select the physical row. A PBI row always
// prices that entire PBI. Its role and scope are never supplied by a caller.
pub(crate) fn estimate(text: &str, path: &str, line: usize) -> Result<Value> {
    let normalized = text.replace("\r\n", "\n");
    let text = normalized.as_str();
    let scoped =
        (!path.starts_with("05_Backlog/")).then(|| crate::planning::scoped_estimate_rows(text));
    estimate_at(text, path, line, scoped.as_ref())
}
fn estimate_at(
    text: &str,
    path: &str,
    line: usize,
    scoped: Option<&BTreeSet<usize>>,
) -> Result<Value> {
    let row = text
        .lines()
        .nth(line.checked_sub(1).context("line starts at 1")?)
        .context("Missing estimate line")?;
    let mut cells = row
        .trim()
        .trim_matches('|')
        .split('|')
        .map(str::trim)
        .collect::<Vec<_>>();
    let start = row.as_ptr() as usize - text.as_ptr() as usize;
    let scope;
    if path.starts_with("05_Backlog/") {
        let (m, body) = parse_note(text)?;
        ensure!(m["type"] == "pbi", "Expected PBI estimate");
        if m.get("estimates").is_some() {
            let index = start
                .checked_sub(text.len() - body.len())
                .context("Select a whole-PBI estimate row")?;
            let r = crate::planning::estimates::selected(&m, &body, index)?;
            return Ok(
                json!({"scope":format!("Whole PBI {}",tools::string(&m,"id")?),"role":r.role,"operation":{"op":"pert","optimistic":r.optimistic,"likely":r.likely,"pessimistic":r.pessimistic}}),
            );
        }
        let table = crate::planning::estimate_range(&body, &["Role", "O", "M", "P"])?
            .context("No native estimate. Leave this scope unestimated.")?;
        let offset = text.len() - body.len();
        ensure!(
            start >= offset && table.contains(&(start - offset)) && cells.len() == 4,
            "Select the exact PBI estimate data row, not prose"
        );
        crate::planning::effort(&body, false)?;
        scope = format!("Whole PBI {}", tools::string(&m, "id")?);
        cells.insert(0, &scope);
    } else if !scoped.is_some_and(|rows| rows.contains(&start)) {
        return material::select(text, line);
    }
    ensure!(
        cells.len() == 5 && description(cells[0]) && description(cells[1]),
        "Select | scope | role | O | M | P | or a whole-PBI estimate row. Leave unsupported subsets unestimated"
    );
    let number = |i: usize| {
        cells[i]
            .parse::<f64>()
            .context("Expected numeric estimate data")
    };
    let (o, m, p) = (number(2)?, number(3)?, number(4)?);
    crate::planning::pert(o, m, p)?;
    Ok(
        json!({"scope":cells[0],"role":cells[1],"operation":{"op":"pert","optimistic":o,"likely":m,"pessimistic":p}}),
    )
}
pub(crate) fn define(w: &Workspace, d: &mut Value) -> Result<()> {
    let path = tools::string(d, "source")?;
    let line = d["line"].as_u64().context("Supply a physical line")? as usize;
    if d["operation"]["op"] == "pert" {
        let mut exact = estimate(&w.read(path)?, path, line)?;
        exact.as_object_mut().unwrap().remove("material");
        ensure!(
            d.get("role").is_none_or(|r| r == &exact["role"]),
            "PERT role comes from the row: {}",
            exact["role"]
        );
        d.as_object_mut()
            .unwrap()
            .extend(exact.as_object().unwrap().clone());
    } else {
        tools::string(d, "role").context("Supply the exact People role for capacity or compare")?;
        let periods = d["operation"]["periods"]
            .as_array()
            .context("Supply periods")?;
        d["scope"] = json!(
            periods
                .iter()
                .map(|x| format!("S{x}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    Ok(())
}

fn evaluate(w: &Workspace, m: &Value, d: &Definition) -> Result<(Value, String)> {
    ensure!(
        m.get("forecast_version").is_none(),
        "Do not combine with package forecasts"
    );
    ensure!(
        description(&d.role) && description(&d.scope) && label(&d.name) && !d.name.contains(' '),
        "Expected one identifier for name and nonempty single-line role and scope"
    );
    let text = pinned(w, m, &d.source, d.line)?;
    let people_input = d.source == PEOPLE && matches!(d.operation, Operation::Capacity { .. });
    let package = d.source.starts_with("05_Backlog/")
        && matches!(
            d.operation,
            Operation::Pert { .. }
                | Operation::Compare {
                    estimate: Some(_),
                    ..
                }
        );
    if package {
        crate::claims::reviewed_estimate(w, &d.source, &hash(text.as_bytes()), d.line)
            .with_context(|| {
                format!(
                    "Select a current reviewed estimate at {}:{}",
                    d.source, d.line
                )
            })?;
    } else if !people_input {
        ensure!(
            d.source == format!("01_Sources/Assets/{}.md", hash(text.as_bytes())),
            "Expected a current pinned original asset. Capacity can also use a selected People input. PERT can use a reviewed PBI row."
        );
    }
    let line = text
        .lines()
        .nth(d.line - 1)
        .context("Missing source line")?;
    ensure!(!line.trim().is_empty(), "Cite a substantive source line");
    let mut proof = json!({"formula_version":2,"unit":"person_days","authority":"scenario_only","definition":d,"source_sha256":hash(text.as_bytes())});
    let mut display = format!("{} · {} · {} (scenario, PD)", d.name, d.scope, d.role);
    match &d.operation {
        Operation::Pert {
            optimistic: o,
            likely: a,
            pessimistic: p,
        } => {
            let actual = estimate(&text, &d.source, d.line)?;
            material::bind(m, d, &actual, &mut proof)?;
            ensure!(
                actual["role"] == d.role && actual["scope"] == d.scope,
                "No matching estimate for {} / {}. Leave unestimated and reference the package for sequencing only.",
                d.scope,
                d.role
            );
            ensure!(
                actual["operation"] == json!(d.operation),
                "Estimate {}:{} expected {}, received {}",
                d.source,
                d.line,
                actual["operation"],
                json!(d.operation)
            );
            let expected = crate::planning::pert(*o, *a, *p)?;
            proof["expected"] = json!(expected);
            display += &format!(" · ({o} + 4 × {a} + {p}) / 6 = {expected:.2}");
        }
        Operation::Capacity { periods } | Operation::Compare { periods, .. } => {
            let project = parse_note(&w.read(PROJECT)?)?.0;
            let project = tools::string(&project, "id")?;
            let settings = w.read(PLANNING)?;
            let formula = allocation::formula_line(&settings, false)
                .context("Cite the canonical Planning capacity formula")?;
            pinned(w, m, PLANNING, formula)?;
            let calendar = w.read(CALENDAR)?;
            for path in [CALENDAR, PROJECT] {
                let first = m["evidence_ranges"]
                    .as_array()
                    .and_then(|rs| rs.iter().find(|r| r["path"] == path))
                    .and_then(|r| r["start_line"].as_u64())
                    .with_context(|| format!("Read and cite {path} for the calculation"))?;
                pinned(w, m, path, first as usize)?;
            }
            let people = w.read(PEOPLE)?;
            let rows = crate::planning::scenario(&people, project, &calendar, &settings)?;
            ensure!(periods.len() <= 64, "At most 64 periods per calculation");
            let mut seen = BTreeSet::new();
            ensure!(!periods.is_empty(), "Specify periods in calendar order");
            let mut selected = vec![];
            let mut total = 0.;
            let mut end = String::new();
            for period in periods {
                ensure!(seen.insert(*period), "Repeated period {period}");
                let row = rows
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|v| v["period"] == *period && v["role"] == d.role)
                    .with_context(|| {
                        format!("No current People row for {} in period {period}", d.role)
                    })?;
                ensure!(
                    tools::string(row, "start")? > end.as_str(),
                    "Periods must follow calendar order"
                );
                end = tools::string(row, "end")?.into();
                let days = row["person_days"].as_f64().context("Invalid allocation")?;
                pinned(
                    w,
                    m,
                    CALENDAR,
                    row["calendar_line"].as_u64().context("Missing iteration")? as usize,
                )?;
                for v in row["operands"].as_array().context("Missing allocations")? {
                    pinned(
                        w,
                        m,
                        PEOPLE,
                        v["line"].as_u64().context("Missing People row")? as usize,
                    )?;
                }
                total += days;
                display += &format!(" · S{period} {days:.2}");
                selected.push(row);
            }
            ensure!(
                !people_input
                    || selected.iter().any(|r| r["operands"]
                        .as_array()
                        .is_some_and(|ops| ops.iter().any(|op| op["line"] == d.line))),
                "People line {} is outside the selected role and periods",
                d.line
            );
            ensure!((total * 100.).is_finite(), "Invalid period total");
            proof["inputs"] = json!({"settings":allocation::snapshot(w),"calendar":hash(calendar.as_bytes()),"rows":selected,"formula_line":formula,"formula":"sum((fte * workdays - absence) * focus * (1 - reserve))"});
            proof["capacity"] = json!(round(total));
            display += &format!(" · total {total:.2}");
            if let Operation::Compare {
                demand,
                estimate: pricing,
                ..
            } = &d.operation
            {
                ensure!(
                    !demand.is_empty() && demand.len() <= 64,
                    "Supply 1–64 demand intervals"
                );
                if let Some(quoted) = pricing {
                    let actual = estimate(&text, &d.source, d.line)?;
                    material::bind(m, d, &actual, &mut proof)?;
                    ensure!(
                        &actual == quoted && actual["role"] == d.role,
                        "Selected estimate scope or role changed"
                    );
                    let op = &actual["operation"];
                    let value = crate::planning::pert(
                        op["optimistic"].as_f64().context("O")?,
                        op["likely"].as_f64().context("M")?,
                        op["pessimistic"].as_f64().context("P")?,
                    )?;
                    ensure!(
                        demand == &[[value, value]],
                        "Demand must equal the original expected effort"
                    );
                    proof["estimate"] = actual.clone();
                    display +=
                        &format!(" · {} · PERT {value:.2}", tools::string(&actual, "scope")?);
                } else {
                    let spans = demand_spans(line, demand)
                        .with_context(|| format!("{}:{}", d.source, d.line))?;
                    operands::interval_role(&rows, line, &spans)?.check(&d.role)?;
                    proof["demand_byte_spans"] = json!(spans);
                }
                let b = balance(total, demand)?;
                display += &format!(
                    " · demand {}–{} · capacity − low {:+.2} · capacity − high {:+.2}",
                    b["low"],
                    b["high"],
                    b["balance_at_low"].as_f64().unwrap(),
                    b["balance_at_high"].as_f64().unwrap()
                );
                proof["comparison"] = b;
            }
        }
    }
    Ok((proof, display))
}

fn compile(w: &Workspace, m: &Value, body: &str, author: bool) -> Result<(Value, String)> {
    ensure!(
        m.get("capacity_source").is_none() && m.get("forecast_version").is_none(),
        "Do not mix calculation contracts"
    );
    let defs: Vec<Definition> = serde_json::from_value(m["calculations"].clone())
        .context("Invalid calculations. Supply name, scope, role, source, line and operation")?;
    ensure!((1..=32).contains(&defs.len()), "Expected 1–32 calculations");
    let mut proofs = BTreeMap::new();
    let mut rendered = body.to_string();
    for d in defs {
        let (mut p, text) =
            evaluate(w, m, &d).with_context(|| format!("calculations.{}", d.name))?;
        let token = format!("{{{{calc:{}}}}}", d.name);
        let expected = if author { &token } else { &text };
        let positions = unit_lines(&rendered)
            .enumerate()
            .filter(|(_, (_, l))| l == expected)
            .map(|(i, _)| i + 1)
            .collect::<Vec<_>>();
        let [id] = positions.as_slice() else {
            anyhow::bail!(
                "calculations.{} expected exactly one full line {expected}; restore slot and resubmit",
                d.name
            )
        };
        ensure!(
            *id > 1 && !proofs.contains_key(&d.name),
            "{} needs a unique name and preceding authored scope line",
            d.name
        );
        let (_, premise) = unit_lines(&rendered)
            .nth(*id - 2)
            .context("Missing calculation scope")?;
        check_premise(&d, premise, &p)?;
        p["unit_id"] = json!(id);
        p["rendered"] = json!(text);
        if author {
            ensure!(
                rendered.matches(&token).count() == 1,
                "Repeated slot {token}"
            );
            rendered = rendered.replace(&token, &text);
        }
        proofs.insert(d.name, p);
    }
    ensure!(!rendered.contains("{{calc:"), "Unknown calculation slot");
    let ids = proofs
        .values()
        .map(|p| p["unit_id"].as_u64().unwrap())
        .collect::<BTreeSet<_>>();
    ensure!(
        ids.iter().all(|i| !ids.contains(&(i - 1))),
        "Each calculation needs its own immediately preceding scope statement"
    );
    Ok((json!(proofs), rendered))
}
pub(crate) fn render(w: &Workspace, m: &mut Value, body: &str) -> Result<String> {
    ensure!(
        m.get("calculation_proofs").is_none(),
        "Omit calculation_proofs. Supply calculations and standalone slots."
    );
    if m.get("calculations").is_none() {
        ensure!(!body.contains("{{calc:"), "Missing calculations");
        return Ok(body.to_string());
    }
    let (proofs, text) = compile(w, m, body, true)?;
    m["calculation_proofs"] = proofs;
    Ok(text)
}
pub(crate) fn audit(w: &Workspace, m: &Value, body: &str) -> Result<()> {
    if let Some(refs) = m.get("planning_refs") {
        for entry in refs.as_array().context("planning_refs must be a list")? {
            let path = tools::string(entry, "path")?;
            let doc = crate::records::read(w, path)?;
            ensure!(
                entry["use"] == "context_only" && doc.id.is_some(),
                "planning_refs: expected identified context only at {path}"
            );
            ensure!(
                entry
                    .get("scope")
                    .is_none_or(|v| v.as_str().is_some_and(description)),
                "planning_refs.description: use single-line text or omit it"
            );
            ensure!(
                entry["sha256"] == doc.hash
                    && entry["id"].as_str() == doc.id.as_deref()
                    && entry["version"] == doc.metadata["version"],
                "Planning context changed at {path}. Read again and replace the affected planning_refs."
            );
        }
    }
    if m.get("calculations").is_none() && m.get("calculation_proofs").is_none() {
        ensure!(!body.contains("{{calc:"), "Unresolved calculation");
        return Ok(());
    }
    let (proofs, _) = compile(w, m, body, false)?;
    ensure!(
        proofs == m["calculation_proofs"],
        "Calculation proof or inputs changed. Restore slots, reread and resubmit."
    );
    Ok(())
}
pub(super) fn input_line(proof: &Value, path: &str, line: usize, all_rows: bool) -> bool {
    let def = &proof["definition"];
    if def["source"] == path && material::span(proof).is_some_and(|s| s.contains(&line)) {
        return true;
    }
    if def["source"] == path && (!all_rows || path != PEOPLE || def["line"] == line) {
        return def["line"] == line;
    }
    let inputs = &proof["inputs"];
    if path == PLANNING {
        return inputs["formula_line"] == line;
    }
    inputs["rows"].as_array().is_some_and(|rows| {
        rows.iter().any(|r| match path {
            PEOPLE => r["operands"]
                .as_array()
                .is_some_and(|ops| ops.iter().any(|v| v["line"] == line)),
            CALENDAR => r["calendar_line"] == line,
            _ => false,
        })
    })
}

#[derive(Serialize)]
pub(super) struct Anchor {
    pub premise_ref: String,
    pub calculation: String,
    output_unit: usize,
}
/// Resolve the compiler's slot grammar once for both wire and verdict checks.
/// The author supplies an applicability premise followed by one reserved slot.
/// Only verified slot locations create anchors. Background values never do.
pub(super) fn bindings(packet: &Packet, m: &Value) -> Result<BTreeMap<usize, Anchor>> {
    let mut map = BTreeMap::new();
    if !matches!(
        packet.authoring_version,
        Some(15 | 16 | 17 | STANDARD_VERSION)
    ) {
        return Ok(map);
    }
    for (name, proof) in m["calculation_proofs"].as_object().into_iter().flatten() {
        let output = proof["unit_id"]
            .as_u64()
            .context("Missing output location")? as usize;
        let pair = packet
            .units
            .windows(2)
            .find(|u| u[1].id == output)
            .context("Missing authored calculation premise")?;
        let id = pair[0].id;
        ensure!(
            generated(m, id).is_none()
                && proof["definition"]["name"] == *name
                && proof["rendered"] == pair[1].text,
            "Invalid calculation slot for {name}"
        );
        let digest = hash(
            json!([packet.candidate_sha256, id, pair[0].text, name, proof])
                .to_string()
                .as_bytes(),
        );
        ensure!(
            map.insert(
                id,
                Anchor {
                    premise_ref: format!("P{}", &digest[..24]),
                    calculation: name.clone(),
                    output_unit: output
                }
            )
            .is_none(),
            "Duplicate premise"
        );
    }
    Ok(map)
}
pub(crate) fn generated(m: &Value, id: usize) -> Option<&Value> {
    m["calculation_proofs"]
        .as_object()?
        .values()
        .find(|p| p["unit_id"] == id)
}
/// Reconstitute the internal roster, without ever attributing a model
/// assessment to a program result. Structural rows confer no reuse rights.
pub(super) fn complete(packet: &Packet, review: &mut Review) -> Result<()> {
    let m = parse_note(&packet.candidate)?.0;
    let Some(proofs) = m.get("calculation_proofs") else {
        return Ok(());
    };
    for p in proofs
        .as_object()
        .context("Missing calculation evidence")?
        .values()
    {
        let id = p["unit_id"].as_u64().context("Missing generated unit")? as usize;
        ensure!(
            id > 1
                && packet
                    .units
                    .get(id - 1)
                    .is_some_and(|u| p["rendered"] == u.text),
            "Invalid calculation location"
        );
        ensure!(
            !review.assessments.iter().any(|a| a.unit_id == id),
            "Unit {id} is a read-only calculation. Review applicability at unit {}",
            id - 1
        );
        if matches!(review.decision, Decision::Supported) {
            let def = &p["definition"];
            let line = def["line"].as_u64().context("Missing input line")? as usize;
            let a = review
                .assessments
                .iter()
                .find(|a| a.unit_id == id - 1)
                .context("Missing calculation scope assessment")?;
            let current = matches!(packet.authoring_version, Some(16 | 17 | STANDARD_VERSION));
            let required = current
                .then(|| eligibility::required_input(packet, &m, a.unit_id, def))
                .flatten();
            let supported = a.classification == Classification::Supported
                && a.evidence.iter().any(|e| {
                    if current {
                        return required.as_ref().is_some_and(|(_, row)| {
                            e.path == row.path
                                && e.start_line <= row.start_line
                                && row.end_line <= e.end_line
                                && (e.path == PEOPLE
                                    || eligibility::qualifies(packet, a.unit_id, e))
                        });
                    }
                    e.path == def["source"]
                        && e.start_line.is_some_and(|n| n <= line)
                        && e.end_line.is_some_and(|n| n >= line)
                        && (packet.original_quote(e)
                            || (matches!(packet.authoring_version, Some(14 | 15))
                                && (e.path == PEOPLE
                                    || crate::claims::eligible(packet, a.unit_id, e))))
                });
            if !supported
                && matches!(packet.authoring_version, Some(16 | 17 | STANDARD_VERSION))
                && a.classification == Classification::Supported
            {
                return Err(eligibility::Fault::new(a, true, required).into());
            }
            ensure!(
                supported,
                "Unit {} must support calculation {} applicability with {} line {}",
                id - 1,
                def["name"],
                def["source"],
                line
            );
        }
        review.assessments.push(Assessment {
            unit_id: id,
            classification: Classification::Structural,
            rationale: "Program calculation. See the verified definition and scope unit.".into(),
            applies_decisions: vec![],
            evidence: vec![],
        });
    }
    review.assessments.sort_by_key(|a| a.unit_id);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn source(text: &str) -> (tempfile::TempDir, Workspace, Value, String) {
        let d = tempfile::tempdir().unwrap();
        let w = Workspace::at(d.path().to_path_buf());
        let sha = hash(text.as_bytes());
        let path = format!("01_Sources/Assets/{sha}.md");
        crate::workspace::atomic_write(&w.path(&path).unwrap(), text.as_bytes()).unwrap();
        let m = json!({"type":"delivery_plan","evidence_ranges":[{"path":path,"sha256":sha,"start_line":1,"end_line":2}]});
        (d, w, m, path)
    }
    #[test]
    fn material_pert_needs_definition_and_conditions_on_read_and_submit() -> Result<()> {
        let text = "# Meeting\n\n單位：人日，以下 O/M/P 是團隊條件估算。\n\n- 開發與單元測試（開發）：1 / 2 / 3。\n- 驗證列印（測試）：0.5 / 1 / 1.5。\n每包不能切半。";
        let (_dir, w, mut m, path) = source(text);
        assert!(operands::choices(&w, &path, "Rpart", 5, 6)?.is_empty());
        let offers = operands::choices(&w, &path, "Rall", 1, 7)?;
        assert_eq!(offers.len(), 2);
        assert_eq!(offers[1].row["value"], 1.);
        let mut def = json!({"name":"verify","source":path,"line":6,"operation":{"op":"pert"}});
        define(&w, &mut def)?;
        m["calculations"] = json!([def]);
        let body = "G3 測試 01-22\n{{calc:verify}}";
        m["evidence_ranges"][0]["end_line"] = json!(6);
        assert!(render(&w, &mut m.clone(), body).is_err());
        m["evidence_ranges"][0]["end_line"] = json!(7);
        let saved = render(&w, &mut m, body)?;
        assert_eq!(
            m["calculation_proofs"]["verify"]["material"]["definition_line"],
            3
        );
        audit(&w, &m, &saved)?;
        crate::workspace::atomic_write(&w.path(&path)?, text.replace("切半", "延期").as_bytes())?;
        assert!(audit(&w, &m, &saved).is_err());
        Ok(())
    }
    #[test]
    fn subset_has_its_own_estimate_or_stays_unknown() -> Result<()> {
        for scope in ["first", "first and reprint"] {
            let (_d, w, mut m, path) = source(&format!(
                "| Scope | Role | O | M | P |\n|---|---|---|---|---|\n| {scope} | dev | 1 | 2 | 3 |\n| {scope} | QA | 0.5 | 1 | 1.5 |"
            ));
            m["evidence_ranges"][0]["end_line"] = json!(4);
            m["calculations"] = json!([{"name":"build","role":"dev","scope":"first","source":path,"line":3,"operation":{"op":"pert","optimistic":1,"likely":2,"pessimistic":3}},{"name":"verify","role":"QA","scope":"first","source":path,"line":4,"operation":{"op":"pert","optimistic":0.5,"likely":1,"pessimistic":1.5}}]);
            let result = render(
                &w,
                &mut m,
                "First print only for dev.\n{{calc:build}}\nQA for first print.\n{{calc:verify}}\nReprint has no estimate.",
            );
            if scope != "first" {
                assert!(result.is_err());
                continue;
            }
            let body = result?;
            assert!(body.contains("= 2.00") && body.contains("= 1.00"));
            audit(&w, &m, &body)?;
            assert!(audit(&w, &m, &body.replace("2.00", "0.00")).is_err());
            m["evidence_ranges"][0]["end_line"] = json!(1);
            assert!(audit(&w, &m, &body).is_err());
        }
        Ok(())
    }
    #[test]
    fn settings_and_demand_are_named_not_operands_from_prose() -> Result<()> {
        let (_d, w, mut m, path) =
            source("開發人日 12～18、18～26、10～16、8～14、8～15\nQA unknown");
        let mut people = String::from(
            "---\ntype: Reference\n---\n\n| Person | Role | Sprint | Project | FTE | Workdays | Absence | Focus | Reserve |\n|---|---|---|---|---|---|---|---|---|\n",
        );
        let mut periods = String::from(
            "---\ntype: Reference\n---\n\n| Sprint | Start | End | Goal |\n|---|---|---|---|\n",
        );
        for (i, days) in [20, 19, 21, 19].into_iter().enumerate() {
            for person in ["A", "B"] {
                people += &format!(
                    "| {person} | 開發 | {} | P | 0.75 | {days} | 0 | 0.8 | 0.15 |\n",
                    i + 1
                );
            }
            periods += &format!(
                "| {} | 2027-0{}-01 | 2027-0{}-28 | forecast |\n",
                i + 1,
                i + 3,
                i + 3
            );
        }
        let settings = include_str!("../../../06_Delivery/Planning.md")
            .replace("as_of: null", "as_of: 2027-03-01");
        for (key, text) in [
            (PROJECT, "---\nid: P\n---\nProject"),
            (PEOPLE, &people),
            (PLANNING, &settings),
            (CALENDAR, &periods),
        ] {
            crate::workspace::atomic_write(&w.path(key)?, text.as_bytes())?;
            m["evidence_ranges"].as_array_mut().unwrap().push(json!({"path":key,"sha256":hash(text.as_bytes()),"start_line":1,"end_line":text.lines().count()}));
        }
        m["calculations"] = json!([{"name":"dev","scope":"五項","role":"開發","source":path,"line":1,"operation":{"op":"compare","periods":[1,2,3,4],"demand":[[12,18],[18,26],[10,16],[8,14],[8,15]]}}]);
        let totals = operands::choices(&w, PEOPLE, "Rcap", 1, 400)?;
        assert_eq!(totals.len(), 5);
        let all = &totals.last().unwrap().row;
        assert_eq!(all["value"], 80.58);
        assert_eq!(all["periods"], json!([1, 2, 3, 4]));
        assert!(operands::choices(&w, PEOPLE, "Rcap", 1, 3)?.is_empty());
        let interval = operands::choices(&w, &path, "Rline", 1, 2)?;
        assert_eq!(interval.len(), 1);
        assert_eq!(interval[0].row["role"], "開發");
        assert_eq!(
            serde_json::from_value::<Vec<[f64; 2]>>(interval[0].row["demand"].clone())?,
            serde_json::from_value::<Vec<[f64; 2]>>(
                m["calculations"][0]["operation"]["demand"].clone()
            )?
        );
        assert_ne!(
            operands::choices(&w, &path, "Rother", 1, 1)?[0].row["operand_ref"],
            interval[0].row["operand_ref"]
        );
        // G32/33/35/37/44/45. Constants, labels, order and sprint
        // numbers in surrounding prose must not become operands.
        for scope in [
            "1 − Reserve",
            "0.75 FTE",
            "S1 至 S4",
            "需求與容量",
            "容量與需求",
            "2 人，五項",
            "G3 2027-01-22 ３月 01-22 01/22",
        ] {
            let mut data = m.clone();
            let body = render(
                &w,
                &mut data,
                &format!("{scope}\n僅供開發試算 {scope}\n{{{{calc:dev}}}}"),
            )?;
            assert!(body.contains("+24.58") && body.contains("-8.42"));
            audit(&w, &data, &body)?;
            for conflict in ["開發容量80.58，高界短缺8.43", "QA only"] {
                let invalid = body.replace("僅供開發試算", conflict);
                assert!(audit(&w, &data, &invalid).is_err());
                assert!(
                    render(&w, &mut m.clone(), &format!("{conflict}\n{{{{calc:dev}}}}")).is_err()
                );
            }
            assert!(audit(&w, &data, &body.replace("8.42", "8.43")).is_err());
            data["calculation_proofs"]["dev"]["inputs"]["rows"][0]["operands"][0]["fte"] =
                json!(0.50);
            assert!(audit(&w, &data, &body).is_err());
        }
        for bad in [json!([1, 2, 2]), json!([2, 1]), json!([1, 5])] {
            let mut data = m.clone();
            data["calculations"][0]["operation"]["periods"] = bad;
            assert!(render(&w, &mut data, "開發\n{{calc:dev}}").is_err());
        }
        let body = render(&w, &mut m, "開發\n{{calc:dev}}")?;
        crate::workspace::atomic_write(
            &w.path(PEOPLE)?,
            people.replace("0.75", "0.50").as_bytes(),
        )?;
        assert!(audit(&w, &m, &body).is_err());
        Ok(())
    }
    #[test]
    fn demand_intervals_bind_exact_spans() {
        for prefix in ["2026-03-01", "2026/03/01"] {
            let s = format!("{prefix} 建置 12–18，試辦 8～14");
            let spans = demand_spans(&s, &[[12., 18.], [8., 14.]]).unwrap();
            assert_eq!(&s[spans[0][0]..spans[0][1]], "12–18");
            assert_eq!(&s[spans[1][0]..spans[1][1]], "8～14");
            assert!(demand_spans(&s, &[[12., 18.]]).is_err());
            assert!(demand_spans(&s, &[[12., 18.], [12., 18.]]).is_err());
        }
        assert!(intervals("開發人日 01-22").is_err());
        for bad in ["12-18-20", "-12-18", "12-18 12-18", "12-19"] {
            assert!(demand_spans(bad, &[[12., 18.]]).is_err());
        }
    }
    #[test]
    fn padded_quantities_retain_exact_historical_spans() {
        let line = "開發 02–03、04–05 人日";
        let spans = demand_spans(line, &[[2., 3.], [4., 5.]]).unwrap();
        assert_eq!(spans, vec![[7, 14], [17, 24]]);
        assert!(demand_spans(line, &[[2., 3.]]).is_err());
        assert!(demand_spans(line, &[[2., 3.], [4., 6.]]).is_err());
        assert!(intervals("開發人日 01-22").is_err());
        assert!(intervals("開發人日 -02–03").is_err());
    }

    #[test]
    fn demand_boundaries_distinguish_sentence_breaks_from_numeric_continuations() {
        for prefix in [
            "2026-03-01. ",
            "2026-03-01: ",
            "2026-03-01.\t",
            "Intro.\u{a0}",
        ] {
            let line = format!("{prefix}12–18 PD catalog, 18–26 PD registration.");
            assert_eq!(
                demand_spans(&line, &[[12., 18.], [18., 26.]]).unwrap()[0],
                [prefix.len(), prefix.len() + "12–18".len()]
            );
        }
        assert!(demand_spans("Demand. 12.5 – 18.5. Next", &[[12.5, 18.5]]).is_ok());
        for line in [
            ".12–18",
            "1.2.12–18",
            "-12–18",
            "- 12–18",
            "− 12–18",
            "7 – 12–18",
            "12–18 – 20",
            "12–18 − 20",
        ] {
            assert!(demand_spans(line, &[[12., 18.]]).is_err(), "{line}");
        }
        assert!(demand_spans("12–18.5.6", &[[12., 18.5]]).is_err());
    }

    #[test]
    fn signed_balances_use_named_operands() {
        let b = balance(
            80.58,
            &[[12., 18.], [18., 26.], [10., 16.], [8., 14.], [8., 15.]],
        )
        .unwrap();
        assert_eq!(
            b,
            json!({"low":56.0,"high":89.0,"balance_at_low":24.58,"balance_at_high":-8.42})
        );
        assert!(balance(3., &[[2., 1.]]).is_err());
    }
}

#[cfg(test)]
mod row_tests {
    use super::*;
    #[test]
    fn scoped_pert_requires_the_enclosing_markdown_table() -> Result<()> {
        let table =
            "| Scope | Role | O | M | P |\n|---|---|---|---|---|\n| 課程 | 開發 | 1 | 2 | 3 |";
        let counts = table.replace(
            "Scope | Role | O | M | P",
            "Team | Role | Bugs | Issues | Tickets",
        );
        let text = format!("{counts}\n\n{table}\n\n```\n{table}\n```");
        for line in [3, 12] {
            assert!(estimate(&text, "asset", line).is_err());
        }
        assert_eq!(estimate(&text, "asset", 7)?["role"], "開發");
        assert!(estimate("| 課程 | 開發 | 1 | 2 | 3 |", "asset", 1).is_err());
        Ok(())
    }
    #[test]
    fn row_selection_preserves_scope_and_package_granularity() -> Result<()> {
        let scope =
            "首印（僅第一階段）～尚未確認重印方式，條件及工作範圍保留給下一次會議討論。".repeat(2);
        assert!(description(&scope));
        assert!(!description("bad\nline"));
        let value = estimate(
            &format!(
                "| 範圍 | 角色 | O | M | P |\n|---|---|---|---|---|\n| {scope} | 測試 | 0.5 | 1 | 1.5 |"
            ),
            "asset",
            3,
        )?;
        assert_eq!(value["scope"], scope);
        assert_eq!(value["role"], "測試");
        let pbi = "---\ntype: pbi\nid: PBI-MIX\n---\n\n| Role | O | M | P |\n|---|---|---|---|\n| dev | 1 | 2 | 3 |\n";
        for text in [pbi.to_owned(), pbi.replace('\n', "\r\n")] {
            let v = estimate(&text, "05_Backlog/PBI-MIX.md", 8)?;
            assert_eq!(v["scope"], "Whole PBI PBI-MIX");
            assert_eq!(v["operation"]["likely"], 2.0);
            assert!(estimate(&text, "05_Backlog/PBI-MIX.md", 6).is_err());
        }
        Ok(())
    }
}
