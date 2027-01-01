//! Author wire types end here. The lifecycle always sees a complete Vault note.
//! A patch may mention only fields advertised for its effective document kind.
use super::*;
use contract::{list, object, text};

const KINDS: &[&str] = &[
    "glossary",
    "system_analysis",
    "contract",
    "design",
    "brd",
    "prd",
    "requirement",
    "pbi",
    "testcase",
    "plan",
    "delivery_plan",
    "risk",
    "issue",
    "change",
    "action",
    "benefit",
    "decision",
    "evidence",
];
const RELATIONS: &[&str] = &[
    "parents",
    "contexts",
    "evidence",
    "basis",
    "satisfies",
    "depends_on",
    "origins",
    "items",
];
const GENERATED: &[&str] = &[
    "version",
    "sources",
    "evidence_paths",
    "evidence_ranges",
    "pending_decisions",
    "calculation_proofs",
];
fn reference() -> Value {
    json!({"type":"string","pattern":"^R[0-9a-f]{20}$","description":"Exact source_ref returned by read in this session. Never an ID, path, decision_ref or evidence_ref."})
}
fn line() -> Value {
    json!({"type":"integer","minimum":1})
}
fn calculation() -> Value {
    let periods = list(line());
    let interval =
        json!({"type":"array","items":{"type":"number","minimum":0},"minItems":2,"maxItems":2});
    let op = json!({"anyOf":[object(json!({"op":{"const":"capacity"},"periods":periods}),&["op","periods"]),object(json!({"op":{"const":"compare"},"periods":periods,"demand":list(interval)}),&["op","periods","demand"]),object(json!({"op":{"const":"pert"}}),&["op"])]});
    object(
        json!({"name":{"type":"string","pattern":"^[a-zA-Z0-9_-]+$"},"role":text(),"source_ref":reference(),"line":line(),"operation":op}),
        &["name", "source_ref", "line", "operation"],
    )
}
fn applies(field: &str, kind: &str) -> bool {
    match field {
        "context" => kind == "glossary",
        "requirement_kind" => kind == "requirement",
        "work_type" | "satisfies" | "depends_on" | "origins" | "ac_requirements" => kind == "pbi",
        "covers_ac" => kind == "testcase",
        "items" | "calculations" | "planning_refs" | "capacity_source" | "capacity_question"
        | "advisory_only" | "forecast_input" | "work_packages" => {
            matches!(kind, "plan" | "delivery_plan")
        }
        _ => true,
    }
}
fn fields() -> Value {
    let ac = object(
        json!({"source_ref":reference(),"ac":{"type":"string","pattern":"^AC-[0-9]+$"}}),
        &["source_ref", "ac"],
    );
    let planning = object(
        json!({"source_ref":reference(),"description":text()}),
        &["source_ref"],
    );
    let package = object(
        json!({"source_ref":reference(),"scope":line(),"estimate":line(),"dependency":line(),"periods":line(),"capacity":line()}),
        &[
            "source_ref",
            "scope",
            "estimate",
            "dependency",
            "periods",
            "capacity",
        ],
    );
    let mut v = json!({"type":{"enum":KINDS},"title":text(),"context":text(),"requirement_kind":{"enum":["FR","NFR"]},"work_type":{"enum":["feature","enabler","bug","spike","task"]},"covers_ac":list(ac.clone()),"ac_requirements":list(ac),"advisory_only":{"type":"boolean"},"planning_refs":list(planning),"calculations":list(calculation()),"capacity_source":reference(),"capacity_question":reference(),"forecast_input":text(),"work_packages":list(package)});
    for key in RELATIONS {
        v[*key] = list(reference());
    }
    v
}
pub(super) fn spec(citation: Value, native: bool) -> ToolSpec {
    let mut props = json!({"target":text(),"base_ref":{"type":["null","string"]},"content":text(),"citations":list(citation)});
    let mut required = vec!["target", "base_ref", "content"];
    if !native {
        let mut f = fields();
        let removable = f
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| !matches!(k.as_str(), "type" | "title" | "context"))
            .collect::<Vec<_>>();
        let removal = list(json!({"enum":removable}));
        f["remove"] = removal;
        props["metadata"] = object(f, &[]);
        required.push("metadata");
    } else {
        required.push("citations");
    }
    tools::spec(
        "write_draft",
        tool_text!(chat.write_draft),
        props,
        &required,
    )
}

pub(super) fn pin<'a>(chat: &'a State, w: &Workspace, key: &str) -> Result<&'a discovery::Pin> {
    let p=chat.pins.get(key).with_context(||format!("Unknown source_ref {key:?}. Copy source_ref from read for this source, not a document ID or path."))?;
    ensure!(
        hash(w.read(&p.path)?.as_bytes()) == p.sha256,
        "Stale reference to {}. Read again.",
        p.path
    );
    Ok(p)
}
fn identified(w: &Workspace, p: &discovery::Pin, field: &str) -> Result<Value> {
    let m = parse_note(&w.read(&p.path)?)
        .map(|v| v.0)
        .unwrap_or_default();
    ensure!(
        m["id"].is_string() && !crate::workspace::report_view(&p.path, &m),
        "{field}: {} is not an identified project document. Use raw text in citations or a link. For context select an identified document.",
        p.path
    );
    crate::records::lookup_id(tools::string(&m, "id")?)?;
    Ok(m)
}

fn resolve(chat: &State, w: &Workspace, path: &str, key: &str, value: &Value) -> Result<Value> {
    let get = |v: &Value| pin(chat, w, v.as_str().context("Expected source_ref")?);
    if matches!(key, "capacity_source" | "capacity_question") {
        return Ok(json!(get(value)?.path));
    }
    let Some(rows) = value.as_array() else {
        return Ok(value.clone());
    };
    let mut out = vec![];
    for (i, row) in rows.iter().enumerate() {
        let p = get(row.get("source_ref").unwrap_or(row))
            .with_context(|| format!("metadata.{key}[{i}]"))?;
        ensure!(
            p.path != path,
            "metadata.{key}[{i}] cannot refer to the edit target"
        );
        if matches!(key, "calculations" | "work_packages") {
            let mut def = row.clone();
            def.as_object_mut().unwrap().remove("source_ref");
            def["source"] = json!(p.path);
            if key == "calculations" {
                let n = row["line"].as_u64().context("Expected line")?;
                ensure!(
                    p.first <= n && n <= p.last,
                    "calculations[{i}].line {n} outside read range {}..{}",
                    p.first,
                    p.last
                );
                grounding::calculations::define(w, &mut def)?;
            }
            out.push(def);
            continue;
        }
        let m = identified(w, p, key)?;
        let id = tools::string(&m, "id")?;
        out.push(match key{
 "planning_refs"=>{let mut entry=json!({"id":id,"path":p.path,"version":m["version"],"sha256":p.sha256,"use":"context_only"});
 if let Some(description)=row.get("description"){entry["scope"]=description.clone();}
 entry},
 "covers_ac"=>json!(format!("{id}#{}",tools::string(row,"ac")?)),
 "ac_requirements"=>json!(format!("{}={id}",tools::string(row,"ac")?)),
 "contexts"=>{ensure!(m["type"]=="glossary","contexts requires a glossary");json!(tools::string(&m,"context")?)},
 "parents"=>json!(p.path),
 _=>json!(id)
 });
    }
    Ok(Value::Array(out))
}

pub(super) fn compile(
    chat: &State,
    w: &Workspace,
    path: &str,
    wire: &Value,
    base: Option<&String>,
) -> Result<(Value, String)> {
    let body = tools::string(wire, "content")?;
    ensure!(
        !body
            .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .lines()
            .next()
            .is_some_and(|s| s.trim() == "---"),
        "content must be Markdown body only. Put editable fields in metadata."
    );
    let patch = wire["metadata"]
        .as_object()
        .context("metadata object required")?;
    let mut meta = if let Some(expected) = base {
        let text = w.read(path)?;
        ensure!(
            hash(text.as_bytes()) == *expected,
            "Edit base changed. Read again."
        );
        let (mut m, _) = parse_note(&text)?;
        let obj = m.as_object_mut().unwrap();
        for k in GENERATED {
            obj.remove(*k);
        }
        if m["workflow_status"] == "draft" && crate::draft_lifecycle::controlled_status(&m) {
            m.as_object_mut().unwrap().remove("workflow_status");
        }
        m
    } else {
        let kind = tools::string(&wire["metadata"], "type")?;
        tools::string(&wire["metadata"], "title")?;
        let stem = path
            .rsplit('/')
            .next()
            .unwrap()
            .strip_suffix(".md")
            .context("Use a .md path")?;
        let id = if kind == "glossary" {
            format!("LANG-{}", tools::string(&wire["metadata"], "context")?)
        } else {
            stem.to_owned()
        };
        crate::records::identifier(&id)?;
        let mut m = json!({"id":id,"type":kind,"language":w.language()?,"doc_status":"draft"});
        if kind == "pbi" {
            m["delivery_status"] = json!("proposed");
        }
        m
    };
    let kind = tools::string(&meta, "type")?.to_owned();
    ensure!(
        patch.get("type").is_none_or(|v| v == &kind),
        "Preserve the existing document type"
    );
    for v in wire["metadata"]["remove"].as_array().into_iter().flatten() {
        let k = v.as_str().context("remove field name")?;
        ensure!(
            base.is_some() && applies(k, &kind) && !patch.contains_key(k),
            "Cannot remove {k} on create, on another kind or while replacing it"
        );
        meta.as_object_mut().unwrap().remove(k);
        if k == "forecast_input" {
            meta.as_object_mut().unwrap().remove("forecast_version");
        }
    }
    for (k, value) in patch {
        if k == "remove" {
            continue;
        }
        ensure!(applies(k, &kind), "metadata.{k} does not apply to {kind}");
        meta[k] = resolve(chat, w, path, k, value)?;
        if k == "forecast_input" {
            meta["forecast_version"] = json!(1);
        }
    }
    Ok((meta, links::render(w, chat, path, body)?))
}

// Never issue an implicit read of another document. Omit a relation from the
// editable patch until the session has a matching receipt for every member.
fn project(chat: &State, w: &Workspace, m: &Value, key: &str, value: &Value) -> Option<Value> {
    let handle = |target: &str, at: Option<u64>, digest: Option<&str>| {
        let locator = if key == "contexts" {
            format!("02_Domain/{target}/CONTEXT.md")
        } else {
            target.to_string()
        };
        let path = discovery::path(w, &locator).ok()?;
        let current = hash(w.read(&path).ok()?.as_bytes());
        let prior = m["evidence_ranges"]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["path"] == path))
            .and_then(|r| r["sha256"].as_str());
        if digest.or(prior).is_some_and(|d| d != current) {
            return None;
        }
        chat.pins
            .iter()
            .find(|(_, p)| {
                p.path == path
                    && p.sha256 == current
                    && at.is_none_or(|n| p.first <= n && n <= p.last)
            })
            .map(|(r, _)| json!(r))
    };
    if matches!(key, "capacity_source" | "capacity_question") {
        return handle(value.as_str()?, None, None);
    }
    if !value.is_array() {
        return Some(value.clone());
    }
    let mut items = vec![];
    for v in value.as_array()? {
        items.push(match key {
            "planning_refs" => {
                let mut row =
                    json!({"source_ref":handle(v["path"].as_str()?,None,v["sha256"].as_str())?});
                if let Some(s) = v.get("scope") {
                    row["description"] = s.clone();
                }
                row
            }
            "calculations" | "work_packages" => {
                let mut item = v.clone();
                let src = item.as_object_mut()?.remove("source")?;
                item["source_ref"] = handle(src.as_str()?, item["line"].as_u64(), None)?;
                if key == "calculations" {
                    item.as_object_mut()?.remove("scope");
                    if item["operation"]["op"] == "pert" {
                        item.as_object_mut()?.remove("role");
                        item["operation"] = json!({"op":"pert"});
                    }
                }
                item
            }
            "covers_ac" | "ac_requirements" => {
                let (id, ac) = if key == "covers_ac" {
                    v.as_str()?.split_once('#')?
                } else {
                    let (ac, id) = v.as_str()?.split_once('=')?;
                    (id, ac)
                };
                json!({"source_ref":handle(id,None,None)?,"ac":ac})
            }
            _ => handle(v.as_str()?, None, None)?,
        });
    }
    Some(Value::Array(items))
}

pub(super) fn inspect(chat: &State, w: &Workspace, text: &str, result: &mut Value) {
    result["citation"] = json!({"source_ref":result["source_ref"],"start_line":result["range"]["start_line"],"end_line":result["range"]["end_line"]});
    if result["next_line"].is_number() || result["range"]["start_line"] != 1 {
        return;
    }
    let Ok((m, body)) = parse_note(text) else {
        return;
    };
    if m["doc_status"] != "draft" || !KINDS.iter().any(|k| m["type"] == *k) {
        return;
    }
    let mut edit = json!({});
    let mut preserved = vec![];
    for k in fields().as_object().unwrap().keys() {
        if let Some(v) = m.get(k).filter(|v| !v.is_null()) {
            if let Some(projected) = project(chat, w, &m, k, v) {
                edit[k] = projected;
            } else {
                preserved.push(k.clone());
            }
        }
    }
    let mut lines = body
        .trim_matches('\n')
        .lines()
        .map(String::from)
        .collect::<Vec<_>>();
    let positions = lines
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.trim().is_empty())
        .map(|(n, _)| n)
        .collect::<Vec<_>>();
    if let Some(proofs) = m["calculation_proofs"].as_object() {
        for (name, p) in proofs {
            let Some(&ix) = p["unit_id"]
                .as_u64()
                .and_then(|id| id.checked_sub(1))
                .and_then(|n| positions.get(n as usize))
            else {
                return;
            };
            if p["rendered"] != lines[ix] {
                result["repair"] = json!(
                    "Calculation rendering changed. Check the source and restore the declared slot."
                );
                return;
            }
            lines[ix] = format!("{{{{calc:{name}}}}}");
        }
    }
    let stale=m["evidence_ranges"].as_array().into_iter().flatten().filter(|r|r["path"].as_str().is_none_or(|path|w.read(path).ok().is_none_or(|s|r["sha256"]!=hash(s.as_bytes())))).map(|r|json!({"path":r["path"],"start_line":r["start_line"],"end_line":r["end_line"],"repair":"Read the changed source and replace citations."})).take(32).collect::<Vec<_>>();
    result["editable_metadata"] = edit;
    result["editable_content"] = json!(lines.join("\n"));
    result["preserved_fields"] = json!(preserved);
    result["stale_citations"] = json!(stale);
}
