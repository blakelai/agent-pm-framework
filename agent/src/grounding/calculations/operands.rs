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
        for (i, line) in text.lines().enumerate().take(last).skip(first - 1) {
            let n = i + 1;
            let mut item = Selection::default();
            if line.contains('|')
                && let Ok(e) = estimate(&text, path, n)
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
                // Only offer a typed interval when its dimension and one
                // registered role are explicitly co-located in the label.
                let prefix = &line[..spans[0][0]];
                let Some(role) = role_label(w, prefix) else {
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

fn role_label(w: &Workspace, prefix: &str) -> Option<String> {
    let people = w.read(PEOPLE).ok()?;
    let project = parse_note(&w.read(PROJECT).ok()?).ok()?.0;
    let rows = crate::planning::scenario(
        &people,
        project["id"].as_str()?,
        &w.read(CALENDAR).ok()?,
        &w.read(PLANNING).ok()?,
    )
    .ok()?;
    let labels = rows
        .as_array()?
        .iter()
        .filter_map(|r| r["role"].as_str())
        .filter(|r| {
            prefix.match_indices(r).any(|(i, _)| {
                let rest = prefix[i + r.len()..].trim_start();
                ["人日", "PD", "person-days"].iter().any(|unit| {
                    rest.strip_prefix(unit)
                        .is_some_and(|s| !s.starts_with(|c: char| c.is_ascii_alphabetic()))
                })
            })
        })
        .collect::<BTreeSet<_>>();
    (labels.len() == 1).then(|| labels.first().unwrap().to_string())
}
