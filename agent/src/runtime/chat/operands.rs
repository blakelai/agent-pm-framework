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
pub(super) fn offer(w: &Workspace, p: &discovery::Pin, key: &str, result: &mut Value) {
    match choices(w, &p.path, key, p.first, p.last) {
        Ok(choices) if !choices.is_empty() => {
            result["operands"] = json!(choices.into_iter().map(|o| o.row).collect::<Vec<_>>())
        }
        Err(e) => result["operand_issue"] = json!(e.to_string()),
        _ => (),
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
                row["role"] == capacity["role"],
                "Capacity and demand roles must match"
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
