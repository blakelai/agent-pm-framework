//! Session handles are projections, not stored authority. Re-derive the
//! offered value under the exact read and expand only its physical inputs.
use super::*;
use contract::{object, text};
use grounding::calculations::{
    self,
    operands::{Selection, choices},
};

pub(super) fn schema() -> Value {
    let reference = json!({"type":"string","pattern":"^OR[0-9a-f]{20}[.][0-9a-f]{24}$"});
    let simple = object(
        json!({"op":{"enum":["capacity","pert"]},"operand_ref":reference}),
        &["op", "operand_ref"],
    );
    let compare = object(
        json!({"op":{"const":"compare"},"capacity_ref":reference,"demand_ref":reference}),
        &["op", "capacity_ref", "demand_ref"],
    );
    object(
        json!({"name":text(),"operation":{"anyOf":[simple,compare]}}),
        &["name", "operation"],
    )
}
pub(super) fn offer(
    chat: &State,
    w: &Workspace,
    p: &discovery::Pin,
    key: &str,
    result: &mut Value,
) {
    let rows = match choices(w, &p.path, key, p.first, p.last) {
        Ok(rows) if !rows.is_empty() => rows,
        Ok(_) => return,
        Err(e) => {
            result["operand_issue"] = json!(e.to_string());
            return;
        }
    };
    let mut current = rows.into_iter().map(|s| s.row).collect::<Vec<_>>();
    let size = current.len();
    // Reconstruct a bounded projection from current reads. Only the chosen
    // operands are expanded and pinned by submit, including the original scope.
    let capacity = current.iter().any(|r| r["kind"] == "capacity");
    let demand = current.iter().any(|r| r["kind"] != "capacity");
    for (handle, other) in chat
        .pins
        .iter()
        .filter(|(_, q)| {
            q.path != p.path
                && ((capacity
                    && (q.path.starts_with("05_Backlog/")
                        || q.path.starts_with("01_Sources/Assets/")))
                    || (demand && q.path == crate::schedule::PEOPLE)
                    || q.path.starts_with("09_Operations/"))
        })
        .take(24)
    {
        if authoring::pin(chat, w, handle).is_ok()
            && let Ok(prior) = choices(w, &other.path, handle, other.first, other.last)
        {
            current.extend(prior.into_iter().map(|s| s.row));
        }
    }
    let mut templates = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for (i, c) in current
        .iter()
        .enumerate()
        .filter(|(_, c)| c["kind"] == "capacity")
    {
        for (j, d) in current
            .iter()
            .enumerate()
            .filter(|(_, d)| d["kind"] != "capacity")
        {
            if i >= size && j >= size || templates.len() >= 24 || !compatible(c, d) {
                continue;
            }
            let operation = json!({"op":"compare","capacity_ref":c["operand_ref"],"demand_ref":d["operand_ref"]});
            if seen.insert(operation.to_string()) {
                templates.push(json!({"operation":operation,"role":c["role"],"periods":c["periods"],"unit":c["unit"],"demand_scope":d["scope"],"demand_line":d["line"]}));
            }
        }
    }
    result["comparison_guidance"] = if templates.is_empty() {
        json!(
            "Read original person-day demand or a reviewed PBI and use pm plan for current capacity. Match role and period. Missing demand is unknown."
        )
    } else {
        json!(
            "Scenario candidates only. Check the whole demand scope and conditions against the selected periods. Supply a unique name and copy operation. Do not add overlapping packages."
        )
    };
    result["comparison_templates"] = json!(templates);
    current.truncate(size);
    result["operands"] = json!(current);
}

fn compatible(c: &Value, d: &Value) -> bool {
    c["kind"] == "capacity"
        && matches!(d["kind"].as_str(), Some("pert" | "intervals"))
        && c["role"] == d["role"]
        && c["unit"] == "person_days"
        && d["unit"] == c["unit"]
        && d.get("periods").is_none_or(|v| v == &c["periods"])
}
#[test]
fn comparison_preserves_dimensions() {
    let c = json!({"kind":"capacity","role":"dev","unit":"person_days","periods":[1]});
    let mut d = json!({"kind":"pert","role":"dev","unit":"person_days"});
    assert!(compatible(&c, &d));
    for (k, v) in [
        ("role", json!("qa")),
        ("unit", json!("hours")),
        ("periods", json!([2])),
    ] {
        d[k] = v;
        assert!(!compatible(&c, &d));
        d.as_object_mut().unwrap().remove(k);
    }
}
pub(super) fn selected(row: &Value) -> bool {
    let op = &row["operation"];
    op.get("operand_ref").is_some() || op.get("capacity_ref").is_some()
}
type Pins = BTreeMap<(String, u64, u64), Value>;
fn select(
    chat: &State,
    w: &Workspace,
    key: &str,
    target: &str,
    ranges: &mut Pins,
) -> Result<(String, Value)> {
    let handle = key
        .strip_prefix('O')
        .and_then(|s| s.split_once('.'))
        .context("Copy operand_ref from read or pm plan")?
        .0;
    let pin = authoring::pin(chat, w, handle)?;
    ensure!(pin.path != target, "Self-referential calculation");
    let Selection { row, pins } = choices(w, &pin.path, handle, pin.first, pin.last)?
        .into_iter()
        .find(|o| o.row["operand_ref"] == key)
        .context("Unknown or stale operand_ref. Read current operands again.")?;
    for (path, (sha, lines)) in pins {
        ensure!(path != target, "Self-referential calculation");
        let current = w.read(&path)?;
        ensure!(hash(current.as_bytes()) == sha, "Changed operand at {path}");
        let version = parse_note(&current).ok().map(|v| v.0["version"].clone());
        for n in lines {
            let line = n as u64;
            if ranges.iter().any(|((p, lo, hi), r)| {
                p == &path && r["sha256"] == sha && (*lo..=*hi).contains(&line)
            }) {
                continue;
            }
            ranges.insert((path.clone(),line,line),json!({"path":path,"version":version,"sha256":sha,"start_line":line,"end_line":line}));
        }
    }
    Ok((row["origin"].as_str().unwrap_or(&pin.path).to_owned(), row))
}
pub(super) fn expand(
    chat: &State,
    w: &Workspace,
    target: &str,
    meta: &mut Value,
    ranges: &mut Pins,
) -> Result<()> {
    let Some(defs) = meta.get_mut("calculations").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for def in defs.iter_mut().filter(|d| selected(d)) {
        let op = &def["operation"];
        let kind = tools::string(op, "op")?;
        let name = tools::string(def, "name")?;
        let compare = kind == "compare";
        let (path, row) = select(
            chat,
            w,
            tools::string(op, if compare { "demand_ref" } else { "operand_ref" })?,
            target,
            ranges,
        )?;
        let mut out = json!({"name":name,"source":path,"line":row["line"],"role":row["role"],"operation":{"op":kind}});
        if compare {
            let (_, capacity) =
                select(chat, w, tools::string(op, "capacity_ref")?, target, ranges)?;
            ensure!(
                capacity["kind"] == "capacity",
                "capacity_ref requires a calendar capacity operand"
            );
            out["role"] = capacity["role"].clone();
            out["operation"]["periods"] = capacity["periods"].clone();
            ensure!(
                compatible(&capacity, &row),
                "Capacity and demand roles must match, with compatible periods and person-day units"
            );
            match row["kind"].as_str() {
                Some("pert") => {
                    let exact = calculations::estimate(
                        &w.read(&path)?,
                        &path,
                        row["line"].as_u64().context("Estimate line")? as usize,
                    )?;
                    out["operation"]["estimate"] = exact;
                    out["operation"]["demand"] = json!([[row["value"], row["value"]]]);
                }
                Some("intervals") => out["operation"]["demand"] = row["demand"].clone(),
                _ => anyhow::bail!(
                    "demand_ref needs one complete original demand line or one scoped estimate"
                ),
            }
        } else {
            ensure!(
                row["kind"] == kind && matches!(kind, "capacity" | "pert"),
                "Wrong operand kind for {kind}"
            );
            if kind == "capacity" {
                out["operation"]["periods"] = row["periods"].clone();
            }
        }
        calculations::define(w, &mut out)?;
        *def = out;
    }
    Ok(())
}
