//! Rebuild selections from the original read, never a model-provided value.
//! The handle binds the session read and the complete input footprint.
use super::*;
#[derive(Default)]
pub(crate) struct Selection {
    pub row: Value,
    pub pins: BTreeMap<String, (String, BTreeSet<usize>)>,
}
impl Selection {
    fn pin(&mut self, path: &str, text: &str, line: usize) {
        self.pins
            .entry(path.into())
            .or_insert_with(|| (hash(text.as_bytes()), BTreeSet::new()))
            .1
            .insert(line);
    }
    fn issue(mut self, handle: &str) -> Self {
        let digest = hash(json!([handle, self.row, self.pins]).to_string().as_bytes());
        self.row["operand_ref"] = json!(format!("O{handle}.{}", &digest[..24]));
        self.row["authority"] = json!("scenario_only");
        self.row["unit"] = json!("person_days");
        self
    }
}
fn capacities(w: &Workspace, text: &str, first: usize, end: usize) -> Result<Vec<Selection>> {
    let project = w.read(PROJECT)?;
    let meta = parse_note(&project)?.0;
    let calendar = w.read(CALENDAR)?;
    let settings = w.read(PLANNING)?;
    let formula = allocation::formula_line(&settings, false).context("Missing planning formula")?;
    let idline = project
        .lines()
        .position(|l| l.starts_with("id:"))
        .context("Missing project ID")?
        + 1;
    let rows = crate::planning::scenario(text, tools::string(&meta, "id")?, &calendar, &settings)?;
    let mut roles = BTreeMap::<String, Vec<&Value>>::new();
    for r in rows.as_array().context("Missing capacity inputs")? {
        roles
            .entry(tools::string(r, "role")?.into())
            .or_default()
            .push(r);
    }
    let mut results = vec![];
    for (role, mut periods) in roles {
        periods.sort_by_key(|r| r["start"].as_str());
        for group in periods
            .chunks(1)
            .chain(std::iter::once(periods.as_slice()).filter(|x| x.len() > 1 && x.len() <= 64))
        {
            let mut item = Selection::default();
            item.pin(PROJECT, &project, idline);
            item.pin(PLANNING, &settings, formula);
            let mut total = 0.;
            for r in group {
                total += r["person_days"].as_f64().context("Missing capacity")?;
                item.pin(
                    CALENDAR,
                    &calendar,
                    r["calendar_line"]
                        .as_u64()
                        .context("Missing calendar line")? as usize,
                );
                for cell in r["operands"].as_array().context("Missing allocation")? {
                    item.pin(
                        PEOPLE,
                        text,
                        cell["line"].as_u64().context("Missing People row")? as usize,
                    );
                }
            }
            let Some((_, lines)) = item.pins.get(PEOPLE) else {
                continue;
            };
            if !lines.iter().all(|l| (first..=end).contains(l)) {
                continue;
            }
            item.row = json!({"kind":"capacity","role":role,"periods":group.iter().map(|r|&r["period"]).collect::<Vec<_>>(),"start":group[0]["start"],"end":group.last().unwrap()["end"],"value":round(total),"line":lines.first(),"lines":lines});
            results.push(item);
        }
    }
    Ok(results)
}
// Re-select a verified result through its live inputs. Do not use the
// rendered prose or the old numeric answer as a new original source.
fn previous(
    w: &Workspace,
    path: &str,
    handle: &str,
    first: u64,
    last: u64,
) -> Result<Vec<Selection>> {
    let text = w.read(path)?;
    let (meta, body) = parse_note(&text)?;
    if meta.get("calculation_proofs").is_none()
        || crate::claims::handoff(w, path, &hash(text.as_bytes()))["state"] != "current"
    {
        return Ok(vec![]);
    }
    let offset = text.lines().count() - body.lines().count();
    let mut offers = vec![];
    for proof in meta["calculation_proofs"]
        .as_object()
        .into_iter()
        .flat_map(|o| o.values())
    {
        let Some((line, _)) = proof["unit_id"]
            .as_u64()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| unit_lines(&body).nth(i as usize))
        else {
            continue;
        };
        if !(first..=last).contains(&((offset + line) as u64)) {
            continue;
        }
        let def = &proof["definition"];
        let original = tools::string(def, "source")?;
        let periods = &def["operation"]["periods"];
        for src in [PEOPLE, original] {
            if src == PEOPLE && periods.is_null() {
                continue;
            }
            if src != PEOPLE
                && (def["operation"]["op"] == "capacity"
                    || !(src.starts_with("05_Backlog/") || src.starts_with("01_Sources/Assets/")))
            {
                continue;
            }
            for mut o in direct(w, src, handle, 1, u64::MAX)? {
                if src == PEOPLE {
                    if o.row["role"] != def["role"] || o.row["periods"] != *periods {
                        continue;
                    }
                } else if o.row["line"] != def["line"] {
                    continue;
                }
                o.row["origin"] = json!(src);
                o.row["verified_result"] = def["name"].clone();
                offers.push(o.issue(handle));
            }
            if original == PEOPLE {
                break;
            }
        }
    }
    Ok(offers)
}
pub(crate) fn choices(
    w: &Workspace,
    path: &str,
    handle: &str,
    first: u64,
    last: u64,
) -> Result<Vec<Selection>> {
    if path.starts_with("09_Operations/") && first > 0 {
        return previous(w, path, handle, first, last);
    }
    direct(w, path, handle, first, last)
}
fn direct(
    w: &Workspace,
    path: &str,
    handle: &str,
    first: u64,
    last: u64,
) -> Result<Vec<Selection>> {
    if first == 0
        || !(path == PEOPLE
            || path.starts_with("05_Backlog/")
            || path.starts_with("01_Sources/Assets/"))
    {
        return Ok(vec![]);
    }
    let text = w.read(path)?;
    let sha = hash(text.as_bytes());
    let first = first as usize;
    let last = last as usize;
    let mut rows = vec![];
    if path == PEOPLE {
        rows = capacities(w, &text, first, last)?;
    } else {
        let package = path.starts_with("05_Backlog/");
        if !package && path != format!("01_Sources/Assets/{sha}.md") {
            return Ok(vec![]);
        }
        let normalized = text.replace("\r\n", "\n");
        let scoped = (!package && normalized.contains('|'))
            .then(|| crate::planning::scoped_estimate_rows(&normalized));
        let settings = std::cell::OnceCell::new();
        for (i, line) in normalized.lines().enumerate().take(last).skip(first - 1) {
            let n = i + 1;
            let mut item = Selection::default();
            if (line.contains('|') || !package && material::candidate(line))
                && let Ok(e) = estimate_at(&normalized, path, n, scoped.as_ref())
            {
                if package && crate::claims::reviewed_estimate(w, path, &sha, n).is_err() {
                    continue;
                }
                let a = &e["operation"];
                let expected = crate::planning::pert(
                    a["optimistic"].as_f64().unwrap(),
                    a["likely"].as_f64().unwrap(),
                    a["pessimistic"].as_f64().unwrap(),
                )?;
                item.row = json!({"kind":"pert","role":e["role"],"line":n,"scope":e["scope"],"inputs":a,"value":expected});
                if let Some(span) = material::span(&e) {
                    if *span.start() < first || *span.end() > last {
                        continue;
                    }
                    item.row["material"] = e["material"].clone();
                    for at in span {
                        item.pin(path, &text, at);
                    }
                }
            } else if !package
                && let Ok((pairs, spans)) = intervals(line)
                && !pairs.is_empty()
                && pairs.len() <= 64
                && balance(0., &pairs).is_ok()
            {
                let Some(role) = settings
                    .get_or_init(|| scenario(w))
                    .as_ref()
                    .and_then(|rs| interval_role(rs, line, &spans).ok().and_then(Demand::offer))
                else {
                    continue;
                };
                item.row = json!({"role":role,"kind":"intervals","line":n,"demand":pairs,"scope":"Entire cited line. Verify person-days, role and scope in the source before selecting."});
            } else {
                continue;
            }
            item.pin(path, &text, n);
            rows.push(item);
        }
    }
    Ok(rows.into_iter().take(64).map(|x| x.issue(handle)).collect())
}

fn scenario(w: &Workspace) -> Option<Value> {
    let project = parse_note(&w.read(PROJECT).ok()?).ok()?.0;
    crate::planning::scenario(
        &w.read(PEOPLE).ok()?,
        project["id"].as_str()?,
        &w.read(CALENDAR).ok()?,
        &w.read(PLANNING).ok()?,
    )
    .ok()
}

/// Role constraints survive even when a line cannot be offered automatically.
/// Only a complete labelled list can issue a handle. An explicit request can
/// supply a missing role but cannot override a conflicting role or dimension.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Demand<'a> {
    Labelled(&'a str),
    ExplicitOnly(Option<&'a str>),
}
impl<'a> Demand<'a> {
    fn offer(self) -> Option<&'a str> {
        match self {
            Self::Labelled(role) => Some(role),
            Self::ExplicitOnly(_) => None,
        }
    }

    pub(super) fn check(self, selected: &str) -> Result<()> {
        match self {
            Self::Labelled(role) | Self::ExplicitOnly(Some(role)) => ensure!(
                role == selected,
                "Demand role {role} differs from selected capacity role {selected}"
            ),
            Self::ExplicitOnly(None) => (),
        }
        Ok(())
    }
}

/// Identify dimensions independently of their position relative to a number.
/// Never interpret a recognised incompatible unit as an omitted one.
pub(super) fn person_days(line: &str) -> Result<Vec<std::ops::Range<usize>>> {
    static UNIT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)(?P<pd>人[日天]|(?:pd|person[- ]?days?))",
            r"|人[時月週周年分]|小時|小时|工時|工时|萬人日|万人日|%|％",
            r"|(?:kpd|(?:person[- ]?)?(?:hrs?|hours?|days?|weeks?|months?|years?|minutes?)|fte)"
        ))
        .unwrap()
    });
    let mut units = Vec::new();
    for matched in UNIT.captures_iter(line) {
        let span = matched.get(0).unwrap().range();
        if token(line, span.start, span.end) {
            ensure!(
                matched.name("pd").is_some(),
                "Incompatible unit {:?}. Select unscaled person-day inputs",
                &line[span.clone()]
            );
            units.push(span);
        }
    }
    Ok(units)
}

fn token(text: &str, at: usize, end: usize) -> bool {
    let latin = |c: char| c.is_ascii_alphabetic();
    !(text[at..end].starts_with(latin) && text[..at].ends_with(latin)
        || text[at..end].ends_with(latin) && text[end..].starts_with(latin))
}

/// Match configured names, longest first at a shared position. Latin role
/// names must be tokens, so a short role cannot match inside ordinary prose.
fn role_labels<'a>(rows: &'a Value, text: &str) -> Result<Vec<(usize, &'a str)>> {
    let roles = rows
        .as_array()
        .context("Missing capacity inputs")?
        .iter()
        .filter_map(|r| r["role"].as_str())
        .filter(|r| !r.is_empty())
        .collect::<BTreeSet<_>>();
    let mut found = Vec::new();
    let lower = text.to_ascii_lowercase();
    for role in roles {
        for (at, _) in lower.match_indices(&role.to_ascii_lowercase()) {
            let end = at + role.len();
            if !token(text, at, end) {
                continue;
            }
            found.push((at, role));
        }
    }
    found.sort_by_key(|(at, r)| (*at, std::cmp::Reverse(r.len())));
    let mut end = 0;
    found.retain(|(at, r)| {
        if *at < end {
            return false;
        }
        end = *at + r.len();
        true
    });
    Ok(found)
}

pub(super) fn interval_role<'a>(
    rows: &'a Value,
    line: &str,
    spans: &[[usize; 2]],
) -> Result<Demand<'a>> {
    let first = spans.first().context("Missing demand intervals")?[0];
    let end = spans.last().unwrap()[1];
    let units = person_days(line)?;
    // Include every range and every unit, even a later correction. Separate
    // sentences without measures (e.g. other unestimated work) are context.
    let last = units.last().map_or(end, |u| end.max(u.end));
    let boundary = last
        + line[last..]
            .find(['。', '.', '!', '！', '?', '？'])
            .unwrap_or(line.len() - last);
    let labels = role_labels(rows, &line[..boundary])?;
    let role = labels.first().map(|(_, r)| *r);
    ensure!(
        labels.iter().all(|(_, r)| Some(*r) == role),
        "Multiple demand dimensions: conflicting roles. Select one role per demand line"
    );
    let Some(&(at, role)) = labels.first() else {
        return Ok(Demand::ExplicitOnly(None));
    };
    let Some(unit) = units.first().filter(|unit| {
        unit.end <= first
            && unit.start >= at + role.len()
            && line[at + role.len()..unit.start].trim().is_empty()
    }) else {
        return Ok(Demand::ExplicitOnly(Some(role)));
    };
    ensure!(
        units.len() == 1,
        "Multiple demand dimensions on one source line. Select an unambiguous role and unit"
    );
    let suffix = &line[unit.end..first];
    let named = suffix.contains([':', '：']);
    ensure!(suffix.trim().is_empty() || named, "Ambiguous demand label");
    let separator = |c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、' | ';' | '；');
    for window in spans.windows(2) {
        let between = &line[window[0][1]..window[1][0]];
        ensure!(
            between.contains(separator)
                && (between.trim_matches(separator).is_empty()
                    || named && between.contains([';', '；'])),
            "Ambiguous demand intervals. Select one role and person-day scope per source line"
        );
    }
    let tail = line[end..].trim_start();
    ensure!(
        tail.is_empty() || tail.starts_with(['。', '.', ';', '；']),
        "Ambiguous demand units"
    );
    Ok(Demand::Labelled(role))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_role_fills_only_missing_dimensions() -> Result<()> {
        let rows = json!([{"role":"開發"},{"role":"測試"},{"role":"Dev"},{"role":"QA"}]);
        for line in [
            "開發 2–3、4–5 hours",
            "測試 2–3、4–5 人日",
            "開發 2–3、4–5；更正：上述區間是測試人日",
            "2–3 測試",
            "2–3 person-hours",
            "人時 2–3",
            "2–3 萬人日",
            "2–3 工時",
            "2–3 PD, 4–5 hrs",
            "2–3、4–5。QA PD",
            "2–3 qa",
        ] {
            let result = interval_role(&rows, line, &intervals(line)?.1);
            assert!(
                result.is_err() || result.as_ref().unwrap().offer().is_none(),
                "{line}"
            );
            assert!(result.and_then(|d| d.check("開發")).is_err(), "{line}");
        }
        for line in [
            "2–3、4–5",
            "2–3 PD",
            "開發 2–3、4–5 人日",
            "2–3 開發",
            "開發 2–3",
            "12–18 PD catalog, 18–26 PD registration.",
        ] {
            let input = interval_role(&rows, line, &intervals(line)?.1)?;
            assert_eq!(input.offer(), None, "{line}");
            input.check("開發")?;
        }
        assert_eq!(
            interval_role(&rows, "DEV PD 2–3", &intervals("DEV PD 2–3")?.1)?.offer(),
            Some("Dev")
        );
        Ok(())
    }

    #[test]
    fn only_one_dimension_can_govern_a_range_list() -> Result<()> {
        let roles = json!([{"role":"開發"},{"role":"測試"}]);
        for line in [
            "開發人日 2–3、4–5；更正：上述區間是測試人日",
            "開發人日 2–3、4–5。改用測試 PD",
            "開發人日 2–3、4–5. Units: hours",
            "開發人日 2–3，測試人日 4–5",
            "開發人日 2–3、測試 4–5",
            "開發人日：工作 2–3；其他人時 4–5",
            "開發人日 2–3，4–5 小時",
            "開發人日 2–3，4–5 tickets",
            "開發人日 2–3，票數 4–5",
        ] {
            assert!(
                interval_role(&roles, line, &intervals(line)?.1).is_err(),
                "{line}"
            );
        }
        for line in [
            "開發人日 2–3、4–5",
            "開發人日 2–3、4–5；僅供初估",
            "開發人日：課程 2–3；補位 4–5。測試未估。",
        ] {
            assert_eq!(
                interval_role(&roles, line, &intervals(line)?.1)?,
                Demand::Labelled("開發")
            );
        }
        Ok(())
    }
}
