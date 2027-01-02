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
            if line.contains('|')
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
            } else if !package
                && let Ok((pairs, spans)) = intervals(line)
                && !pairs.is_empty()
                && pairs.len() <= 64
                && balance(0., &pairs).is_ok()
            {
                let Some(role) = settings
                    .get_or_init(|| scenario(w))
                    .as_ref()
                    .and_then(|rs| interval_role(rs, line, &spans).ok().flatten())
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

/// A typed label governs a single list of ranges. A colon can introduce
/// named work items. A competing dimension or role ends that authority.
/// Unlabelled originals still need explicit role selection and review.
pub(super) fn interval_role<'a>(
    rows: &'a Value,
    line: &str,
    spans: &[[usize; 2]],
) -> Result<Option<&'a str>> {
    let Some([first, _]) = spans.first() else {
        return Ok(None);
    };
    let roles = rows
        .as_array()
        .context("Missing capacity inputs")?
        .iter()
        .filter_map(|r| r["role"].as_str())
        .collect::<BTreeSet<_>>();
    let prefix = &line[..*first];
    let mut labels = roles.iter().copied().flat_map(|role| {
        prefix.match_indices(role).filter_map(move |(i, _)| {
            let rest = prefix[i + role.len()..].trim_start();
            ["人日", "PD", "person-days"].into_iter().find_map(|unit| {
                rest.strip_prefix(unit)
                    .filter(|s| !s.starts_with(|c: char| c.is_ascii_alphabetic()))
                    .map(|suffix| (role, i, suffix))
            })
        })
    });
    let Some((role, start, suffix)) = labels.next() else {
        return Ok(None);
    };
    ensure!(
        labels.next().is_none() && !roles.iter().any(|r| *r != role && prefix.contains(*r)),
        "Ambiguous demand role"
    );
    // A source citation authorizes the whole physical line. A sentence
    // boundary cannot discard a second dimension or a corrected label.
    let label_end = prefix.len() - suffix.len();
    ensure!(
        !has_dimension(&line[..start]) && !has_dimension(&line[label_end..]),
        "Multiple demand dimensions on one source line. Select an unambiguous role and unit"
    );
    let named = suffix.contains([':', '：']);
    ensure!(suffix.trim().is_empty() || named, "Ambiguous demand label");
    let separator = |c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、' | ';' | '；');
    for window in spans.windows(2) {
        let between = &line[window[0][1]..window[1][0]];
        ensure!(between.contains(separator), "Separate demand intervals");
        if between.trim_matches(separator).is_empty() {
            continue;
        }
        ensure!(
            named && between.contains([';', '；']) && !roles.iter().any(|r| between.contains(*r)),
            "Ambiguous demand intervals. Select one role and person-day scope per source line"
        );
    }
    let tail = &line[spans.last().unwrap()[1]..];
    ensure!(
        tail.trim_start().is_empty() || tail.trim_start().starts_with(['。', '.', ';', '；']),
        "Ambiguous demand units"
    );
    Ok(Some(role))
}
fn has_dimension(value: &str) -> bool {
    static UNIT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)人[日天時月週]|小時|工時|(?-u:\b)(?:PD|person[- ]?days?|hours?|days?|weeks?|months?|FTE)(?-u:\b)|%").unwrap()
    });
    UNIT.is_match(value)
}

#[cfg(test)]
mod tests {
    use super::*;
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
                Some("開發")
            );
        }
        Ok(())
    }
}
