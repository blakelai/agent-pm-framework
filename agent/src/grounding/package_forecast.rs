//! Operator-confirmed interpretations of pinned estimate inputs. No model tool can
//! create confirmations. Each packet reconstruction checks their bytes and lineage.
use crate::workspace::{Workspace, atomic_write, hash};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) const TITLE: &str = "Conditional package forecast";
pub(super) const REQUEST: &str = "# Conditional package forecast";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sheet {
    version: u64,
    parent: String,
    parent_sha256: String,
    source: String,
    source_sha256: String,
    periods: Vec<Period>,
    packages: Vec<Package>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Period {
    id: String,
    // Net available role capacity in thousandths of a person-day.
    capacity: BTreeMap<String, u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    id: String,
    role: String,
    scope: String,
    exceptions: String,
    prerequisite: String,
    state: State,
    after: Vec<String>,
    independent_of: BTreeMap<String, String>,
    estimate: [u64; 3],
    lines: BTreeMap<String, u64>,
}
#[derive(Deserialize, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
enum State {
    Satisfied,
    Open,
    Unknown,
}

fn text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 2048 && !s.chars().any(char::is_control)
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
fn receipt(id: &str) -> Result<String> {
    ensure!(digest(id), "Invalid forecast confirmation fingerprint");
    Ok(format!(".pm-agent/forecast-inputs/terminal-v1/{id}.json"))
}
fn inputs(w: &Workspace, bytes: &[u8]) -> Result<(Sheet, String)> {
    ensure!(bytes.len() <= 128 * 1024, "Forecast input exceeds 128 KiB");
    let sheet: Sheet = serde_json::from_slice(bytes)?;
    ensure!(
        sheet.version == 1
            && sheet.source == format!("01_Sources/Assets/{}.md", sheet.source_sha256)
            && digest(&sheet.source_sha256),
        "Expected a v1 content-addressed Markdown source"
    );
    let original = w.read(&sheet.source)?;
    let brd = w.read(&sheet.parent)?;
    let (meta, _) = crate::workspace::parse_note(&brd)?;
    ensure!(
        meta["type"] == "brd"
            && hash(brd.as_bytes()) == sheet.parent_sha256
            && hash(original.as_bytes()) == sheet.source_sha256
            && meta["sources"].as_array().is_some_and(|p| p
                .iter()
                .any(|x| x["resource"] == sheet.source && x["sha256"] == sheet.source_sha256)),
        "Forecast BRD or source pin changed"
    );
    ensure!(
        !sheet.periods.is_empty()
            && sheet.periods.len() <= 64
            && !sheet.packages.is_empty()
            && sheet.packages.len() <= 20,
        "Unsupported number of periods or packages"
    );
    let mut seen = BTreeSet::new();
    for p in &sheet.periods {
        ensure!(
            text(&p.id)
                && seen.insert(&p.id)
                && !p.capacity.is_empty()
                && p.capacity.keys().all(|r| text(r)),
            "Invalid period or role"
        );
    }
    let mut seen = BTreeSet::new();
    for p in &sheet.packages {
        ensure!(
            [&p.id, &p.role, &p.scope, &p.exceptions, &p.prerequisite]
                .iter()
                .all(|s| text(s))
                && p.after.iter().all(|id| seen.contains(id))
                && seen.insert(p.id.clone()),
            "Use distinct packages in prerequisite order with explicit scope, exceptions and prerequisite"
        );
        ensure!(
            p.estimate[0] > 0
                && p.estimate.is_sorted()
                && p.lines.len() == super::PACKAGE_FIELDS.len()
                && sheet
                    .periods
                    .iter()
                    .any(|period| period.capacity.contains_key(&p.role)),
            "Invalid package estimate, evidence or role"
        );
        for key in super::PACKAGE_FIELDS {
            let n = p.lines.get(key).copied().unwrap_or(0);
            ensure!(
                n > 0
                    && original
                        .lines()
                        .nth((n - 1) as usize)
                        .is_some_and(|s| !s.trim().is_empty()),
                "Missing source line for {key}"
            );
        }
        ensure!(
            p.independent_of
                .iter()
                .all(|(id, sha)| id.starts_with("QUESTION-") && digest(sha)),
            "Invalid decision fingerprint"
        );
    }
    Ok((sheet, original))
}

/// Shell-only operator action. Preview shows the actual source, not just a model's
/// transcription. Confirmation binds all scope, estimates and explicit decisions.
fn prepare(w: &Workspace, file: &Path) -> Result<(Value, Vec<u8>)> {
    use std::io::Read;
    ensure!(
        file != Path::new("-"),
        "Forecast input requires a regular file"
    );
    let input = std::fs::File::open(file)?;
    ensure!(
        input.metadata()?.is_file(),
        "Forecast input requires a regular file"
    );
    let mut bytes = Vec::new();
    input.take(128 * 1024 + 1).read_to_end(&mut bytes)?;
    let (sheet, original) = inputs(w, &bytes)?;
    let (brd, _) = crate::workspace::parse_note(&w.read(&sheet.parent)?)?;
    let mut pending = Vec::new();
    let mut questions = Vec::new();
    for entry in brd["pending_decisions"]
        .as_array()
        .context("No pinned pending decisions in the parent BRD")?
    {
        let id = crate::tools::string(entry, "id")?;
        let q = w.read(&format!("07_Decisions/{id}.md"))?;
        let (m, body) = crate::workspace::parse_note(&q)?;
        questions
            .push(json!({"path":format!("07_Decisions/{id}.md"),"title":m["title"],"body":body}));
        let sha = hash(q.as_bytes());
        ensure!(
            m["id"] == id && m["workflow_status"] == "open" && entry["question_sha256"] == sha,
            "Open decision changed since the parent was reviewed"
        );
        pending.push((
            id.to_owned(),
            crate::tools::string(&m, "title")?.to_owned(),
            sha,
        ));
    }
    ensure!(!pending.is_empty(), "No open BRD decision");
    for p in &sheet.packages {
        ensure!(
            p.independent_of
                .iter()
                .all(|(id, d)| pending.iter().any(|(qid, _, sha)| qid == id && d == sha)),
            "Unverified decision independence mapping"
        );
    }
    let locators: Vec<_> = sheet
        .packages
        .iter()
        .map(|p| {
            let mut v = json!(p.lines);
            v["source"] = json!(sheet.source);
            v
        })
        .collect();
    let preview = compose(
        &sheet,
        &original,
        &locators,
        &pending,
        w.language()? == "zh-TW",
    )?;

    let id = hash(&bytes);
    Ok((
        json!({"confirmed":false,"fingerprint":id,"operator_input":serde_json::from_slice::<Value>(&bytes)?,"original":original,"work_packages":locators,"pending_decisions":pending,"questions":questions,"preview":preview}),
        bytes,
    ))
}

pub fn preview(w: &Workspace, file: &Path) -> Result<Value> {
    Ok(prepare(w, file)?.0)
}

pub fn review(w: &Workspace, file: &Path) -> Result<Value> {
    use crate::operator_terminal::{ask, display, open};
    use std::io::{BufReader, Write};
    let mut tty = open()?;
    let mut input = BufReader::new(tty.try_clone()?);
    let (snapshot, bytes) = prepare(w, file)?;
    let id = crate::tools::string(&snapshot, "fingerprint")?;
    writeln!(
        tty,
        "Forecast input review · {id}\nOperator interpretation and source locations\n{}",
        display(&serde_json::to_string_pretty(&snapshot["operator_input"])?)
    )?;
    writeln!(
        tty,
        "Original source\n{}",
        display(crate::tools::string(&snapshot, "original")?)
    )?;
    for q in snapshot["questions"]
        .as_array()
        .context("Missing question inventory")?
    {
        writeln!(
            tty,
            "Open question: {}\n{}\n{}",
            display(crate::tools::string(q, "path")?),
            display(crate::tools::string(q, "title")?),
            display(crate::tools::string(q, "body")?)
        )?;
    }
    writeln!(
        tty,
        "Proposed disposition\n{}",
        display(crate::tools::string(&snapshot, "preview")?)
    )?;
    let phrase = format!("CONFIRM {}", uuid::Uuid::new_v4().simple());
    ensure!(
        ask(
            &mut input,
            &mut tty,
            &format!("Type {phrase} to record this interpretation, or press Enter to cancel:")
        )? == phrase,
        "Forecast review cancelled"
    );
    let _lock = crate::workspace::WorkspaceLock::acquire(w)?;
    let (mut current, current_bytes) = prepare(w, file)?;
    ensure!(
        current == snapshot && current_bytes == bytes,
        "Forecast input or project changed during review; review again"
    );
    atomic_write(&w.path(&receipt(id)?)?, &bytes)?;
    current["confirmed"] = json!(true);
    Ok(current)
}

pub(crate) fn render(
    w: &Workspace,
    meta: &Value,
    parent: &str,
    pending: &[(String, String, String)],
) -> Result<String> {
    let id = meta["forecast_input"]
        .as_str()
        .context("Supply the fingerprint from forecast-input")?;
    // The confirmation namespace is private application state. Do not expose it to read_document.
    let path = w.path(&receipt(id)?)?;
    ensure!(
        std::fs::metadata(&path)?.len() <= 128 * 1024,
        "Invalid confirmation size"
    );
    let bytes = std::fs::read_to_string(path)?;
    ensure!(
        hash(bytes.as_bytes()) == id && meta["forecast_version"] == 1,
        "Invalid forecast confirmation"
    );
    let (sheet, original) = inputs(w, bytes.as_bytes())?;
    ensure!(
        sheet.parent == parent,
        "Confirmed input belongs to another BRD"
    );
    let (brd, _) = crate::workspace::parse_note(&w.read(parent)?)?;
    let ledger = brd["pending_decisions"]
        .as_array()
        .context("Missing confirmed BRD holds")?;
    ensure!(
        ledger.len() == pending.len()
            && pending
                .iter()
                .all(|(id, title, sha)| ledger.iter().any(|row| row["id"] == *id
                    && row["question_sha256"] == *sha
                    && row["question"] == *title
                    && row["affected_path"] == parent)),
        "Package holds differ from the confirmed BRD"
    );
    let requested = meta["work_packages"]
        .as_array()
        .context("Missing package locators")?;
    compose(
        &sheet,
        &original,
        requested,
        pending,
        w.language()? == "zh-TW",
    )
}

fn compose(
    sheet: &Sheet,
    original: &str,
    requested: &[Value],
    pending: &[(String, String, String)],
    zh: bool,
) -> Result<String> {
    ensure!(
        requested.len() == sheet.packages.len(),
        "Package inventory changed"
    );
    let mut capacity: Vec<_> = sheet
        .periods
        .iter()
        .map(|p| {
            p.capacity
                .iter()
                .map(|(r, n)| (r.clone(), 6 * u128::from(*n)))
                .collect::<BTreeMap<_, _>>()
        })
        .collect();
    let mut placement: BTreeMap<String, Option<usize>> = BTreeMap::new();
    let mut body = String::from(if zh {
        "# 條件式工作包試算\n\n依操作者核對的輸入供討論，尚無排程承諾。依清單順序分配容量；調整獨立工作包的順序可能得到不同結果。"
    } else {
        "# Conditional package forecast\n\nOperator-confirmed inputs. Conditional discussion only. Capacity is allocated in list order; changing independent package priorities may yield another placement."
    });
    let mut rows = Vec::new();
    for (p, r) in sheet.packages.iter().zip(requested) {
        ensure!(
            r["source"] == sheet.source && p.lines.iter().all(|(k, n)| r[k] == *n),
            "Package locators differ from the operator confirmation"
        );
        use std::fmt::Write;
        write!(
            body,
            "\n\n    {}: {}\n    {}: {}\n    {}: {}\n    {}: {} ({:?})\n    {}: {:?}",
            if zh { "工作包" } else { "Package" },
            p.id,
            if zh { "範圍" } else { "Scope" },
            p.scope,
            if zh { "例外" } else { "Exceptions" },
            p.exceptions,
            if zh { "前置條件" } else { "Prerequisite" },
            p.prerequisite,
            p.state,
            if zh { "前置工作包" } else { "After" },
            p.after
        )?;
        for key in super::PACKAGE_FIELDS {
            let line = p.lines[key];
            write!(
                body,
                "\n    {key} [{} L{line}]: {}",
                sheet.source,
                original.lines().nth((line - 1) as usize).unwrap()
            )?;
        }
        let mut reasons = Vec::new();
        if p.state != State::Satisfied {
            reasons.push(if zh {
                format!("前置條件尚未確認：{}", p.prerequisite)
            } else {
                format!("prerequisite not confirmed: {}", p.prerequisite)
            });
        }
        let mut start = 0;
        for (qid, title, sha) in pending {
            let independent = p.independent_of.get(qid) == Some(sha);
            write!(
                body,
                "\n    {qid} ({title}): {}",
                if independent {
                    if zh {
                        "操作者已確認此工作包可獨立試算"
                    } else {
                        "operator confirmed independent"
                    }
                } else {
                    if zh { "待決" } else { "pending" }
                }
            )?;
            if !independent {
                reasons.push(if zh {
                    format!("仍待決策 {qid}")
                } else {
                    format!("decision pending: {qid}")
                });
            }
        }
        for dep in &p.after {
            match placement[dep] {
                Some(t) => start = start.max(t + 1),
                None => reasons.push(if zh {
                    format!("前置工作包尚未排入：{dep}")
                } else {
                    format!("predecessor pending: {dep}")
                }),
            }
        }
        let [o, m, h] = p.estimate.map(u128::from);
        let demand = o + 4 * m + h;
        let fit = reasons
            .is_empty()
            .then(|| {
                (start..capacity.len())
                    .find(|&i| capacity[i].get(&p.role).is_some_and(|n| *n >= demand))
            })
            .flatten();
        placement.insert(p.id.clone(), fit);
        let row = if let Some(i) = fit {
            let available = capacity[i].get_mut(&p.role).unwrap();
            let row = format!(
                "    {} | {} | {} | {} | {}",
                p.id,
                p.role,
                sheet.periods[i].id,
                demand as f64 / 6000.,
                *available as f64 / 6000.
            );
            *available -= demand;
            row
        } else {
            if reasons.is_empty() {
                reasons.push(
                    match (start >= capacity.len(), zh) {
                        (true, true) => "前置工作包之後已無試算期間",
                        (true, false) => {
                            "no period follows the assigned predecessors in this order"
                        }
                        (false, true) => "依目前優先順序，沒有剩餘角色容量足夠的可用期間",
                        (false, false) => {
                            "no eligible period with enough remaining role capacity in this order"
                        }
                    }
                    .to_owned(),
                );
            }
            write!(
                body,
                "\n    {}: {}",
                if zh {
                    "待排原因"
                } else {
                    "Pending because"
                },
                reasons.join("; ")
            )?;
            format!("    {} | {} | pending | — | —", p.id, p.role)
        };
        rows.push(row);
    }
    Ok(format!(
        "{body}\n\n    Package | Role | Possible period | PERT days | Available days\n{}",
        rows.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_or_unmapped_work_keeps_scope_and_cannot_feed_later_work() {
        let question = (
            "QUESTION-X".to_owned(),
            "Permission to export".to_owned(),
            "a".repeat(64),
        );
        let package = |id: &str, state: &str, independent: bool, after: Vec<&str>| json!({"id":id,"scope":"Local report","exceptions":"No customer exports","role":"Designer","prerequisite":"Permission boundary","state":state,"after":after,"independent_of":if independent {json!({question.0.clone():question.2.clone()})}else{json!({})},"estimate":[1000,1000,1000],"lines":{"scope":1,"estimate":1,"dependency":1,"periods":1,"capacity":1}});
        let sheet:Sheet=serde_json::from_value(json!({"version":1,"source":"original","source_sha256":"","parent":"","parent_sha256":"","periods":[{"id":"Launch window","capacity":{"Designer":1000}},{"id":"Autumn","capacity":{"Designer":1000}}],"packages":[package("local","satisfied",true,vec![]),package("open","open",true,vec![]),package("unknown","unknown",true,vec![]),package("unmapped","satisfied",false,vec![]),package("child","satisfied",true,vec!["open"]),package("next","satisfied",true,vec!["local"])]})).unwrap();
        let rows: Vec<_> = sheet
            .packages
            .iter()
            .map(|p| {
                let mut v = json!(p.lines);
                v["source"] = json!("original");
                v
            })
            .collect();
        let result = compose(
            &sheet,
            "Original scope and exception",
            &rows,
            std::slice::from_ref(&question),
            false,
        )
        .unwrap();
        for id in ["open", "unknown", "unmapped", "child"] {
            assert!(result.contains(&format!("{id} | Designer | pending | — | —")));
        }
        assert!(
            result.contains("local | Designer | Launch window | 1 | 1")
                && result.contains("next | Designer | Autumn | 1 | 1")
        );
        assert_eq!(result.matches("Exceptions: No customer exports").count(), 6);
        for reason in [
            "prerequisite not confirmed: Permission boundary",
            "decision pending: QUESTION-X",
            "predecessor pending: open",
        ] {
            assert!(result.contains(reason));
        }
        // One day in A, two days in B. Q must follow D strictly.
        let mut ordered: Sheet=serde_json::from_value(json!({"version":1,"source":"original","source_sha256":"","parent":"","parent_sha256":"","periods":[{"id":"A","capacity":{"Designer":1000}},{"id":"B","capacity":{"Designer":2000}}],"packages":[package("I","satisfied",true,vec![]),package("D","satisfied",true,vec![]),package("Q","satisfied",true,vec!["D"])]})).unwrap();
        let render = |s: &Sheet| {
            compose(
                s,
                "Original scope and exception",
                &rows[..3],
                std::slice::from_ref(&question),
                false,
            )
            .unwrap()
        };
        let first = render(&ordered);
        assert!(
            first.contains("Q | Designer | pending")
                && first.contains("no period follows the assigned predecessors in this order")
        );
        ordered.packages.swap(0, 1);
        let other = render(&ordered);
        for row in ["D | Designer | A", "I | Designer | B", "Q | Designer | B"] {
            assert!(other.contains(row));
        }
        ordered.packages[2].estimate = [3000; 3];
        assert!(
            render(&ordered)
                .contains("no eligible period with enough remaining role capacity in this order")
        );
        let changed = (question.0, question.1, "b".repeat(64));
        let result = compose(
            &sheet,
            "Original scope and exception",
            &rows,
            &[changed],
            false,
        )
        .unwrap();
        assert_eq!(result.matches(" | pending | — | —").count(), 6);
    }
}
