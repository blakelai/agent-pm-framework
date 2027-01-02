//! Author wire types end here. The lifecycle always sees a complete Vault note.
//! A patch may mention only fields advertised for its effective document kind.
use super::*;
use contract::{list, object, text};

use crate::draft_lifecycle::KINDS;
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
        "estimates" | "work_type" | "satisfies" | "depends_on" | "origins" | "ac_requirements" => {
            kind == "pbi"
        }
        "covers_ac" => kind == "testcase",
        "items"
        | "calculations"
        | "planning_refs"
        | "capacity_source"
        | "capacity_observation"
        | "capacity_question"
        | "advisory_only"
        | "forecast_input"
        | "work_packages" => {
            matches!(kind, "plan" | "delivery_plan")
        }
        _ => true,
    }
}
fn observation() -> Value {
    let number = json!({"type":"number"});
    let scenario = json!({"schema":{"const":"development-window-v1"},"condition":text(),"start_month":text(),"workdays":list(line()),"developers":line(),"fte_each":number,"focus":number,"reserve":number,"absence_each":list(number.clone()),"development_ranges":list(json!({"type":"array","items":{"type":["string","number"]},"minItems":3,"maxItems":3}))});
    let keys = scenario
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let schema = object(scenario.clone(), &keys);
    object(
        json!({"start_line":line(),"end_line":line(),"scenario":schema}),
        &["start_line", "end_line", "scenario"],
    )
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
    let mut v = json!({"type":{"enum":KINDS},"title":text(),"context":text(),"requirement_kind":{"enum":["FR","NFR"]},"work_type":{"enum":["feature","enabler","bug","spike","migration"]},"covers_ac":list(ac.clone()),"ac_requirements":list(ac),"advisory_only":{"type":"boolean"},"planning_refs":list(planning),"calculations":list(json!({"anyOf":[operands::schema(),calculation()]})),"owner":text(),"due_date":text(),"capacity_observation":observation(),"capacity_source":reference(),"capacity_question":reference(),"forecast_input":text(),"work_packages":list(package)});
    let amount = json!({"type":"number","minimum":0});
    v["estimates"] = list(object(
        json!({"role":text(),"optimistic":amount,"likely":amount,"pessimistic":amount}),
        &["role", "optimistic", "likely", "pessimistic"],
    ));
    for key in RELATIONS {
        v[*key] = list(reference());
    }
    v
}
// Report locator mistakes before the JSON schema's generic pattern error.
// Do not recursively interpret arbitrary user text or link examples as refs.
pub(super) fn check_form(a: &Value) -> Result<()> {
    let m = a.get("metadata").context("Supply metadata ({} to preserve a revision). Move all properties out of content and send Markdown body only.")?;
    ensure!(
        m["type"] != "evidence",
        "Use pm evidence with a mnemonic for an evidence record. Select existing evidence with source_ref."
    );
    let check = |field: &str, v: &Value| -> Result<()> {
        let Some(key) = v.as_str() else { return Ok(()) };
        ensure!(
            key.strip_prefix('R').is_some_and(|s| s.len() == 20
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
            "{field}: got {:.80?}. Expected the current source_ref from read (R + 20 lowercase hex digits). IDs and paths locate documents for read. Use evidence_ref and decision_ref only in citations.",
            key
        );
        Ok(())
    };
    for k in RELATIONS.iter().copied().chain([
        "planning_refs",
        "calculations",
        "work_packages",
        "covers_ac",
        "ac_requirements",
    ]) {
        for (i, r) in m[k].as_array().into_iter().flatten().enumerate() {
            check(
                &format!("metadata.{k}[{i}]"),
                r.get("source_ref").unwrap_or(r),
            )?;
        }
    }
    for k in ["capacity_source", "capacity_question"] {
        check(k, &m[k])?;
    }
    for (field, list) in [
        ("citations", &a["citations"]),
        ("citations.add", &a["citations"]["add"]),
        ("citations.replace", &a["citations"]["replace"]),
    ] {
        for (i, r) in list.as_array().into_iter().flatten().enumerate() {
            check(&format!("{field}[{i}].source_ref"), &r["source_ref"])?;
        }
    }
    Ok(())
}
pub(super) fn spec(citation: Value, native: bool) -> ToolSpec {
    let mut props = json!({"target":text(),"base_ref":{"type":["null","string"]},"content":text(),"citations":list(citation)});
    let mut required = vec!["target", "base_ref", "content"];
    if !native {
        props["citations"] = citations::schema(props["citations"]["items"].clone());
        let mut f = fields();
        let removable = f
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| !matches!(k.as_str(), "type" | "title" | "context"))
            .collect::<Vec<_>>();
        let removal = list(json!({"enum":removable}));
        f["remove"] = removal;
        let mut restrictions = BTreeMap::<Vec<&str>, Value>::new();
        for k in f.as_object().unwrap().keys() {
            let allowed = KINDS
                .iter()
                .copied()
                .filter(|kind| applies(k, kind))
                .collect::<Vec<_>>();
            if allowed.len() < KINDS.len() {
                restrictions.entry(allowed).or_insert_with(|| json!({}))[k] = json!(false);
            }
        }
        props["metadata"] = object(f, &[]);
        props["metadata"]["allOf"] = Value::Array(
            restrictions
                .into_iter()
                .map(|(allowed, forbidden)| {
                    json!({
                        "if":{"required":["type"],"properties":{"type":{"not":{"enum":allowed}}}},
                        "then":{"properties":forbidden}
                    })
                })
                .collect(),
        );
        props["metadata"]["description"] = json!(
            "Create: provide type and title. Revision: patch only changed fields. PBI uses work_type, satisfies or origins and ac_requirements. Testcase uses covers_ac. Requirement uses requirement_kind. Plan fields apply only to plan or delivery_plan. For contexts read the glossary. Use source_ref tokens from read, never names or paths."
        );
        required.push("metadata");
    } else {
        required.push("citations");
    }
    let mut spec = tools::spec(
        "write_draft",
        &format!(tool_text!(fmt chat.write_draft), read = contract::READ),
        props,
        &required,
    );
    if !native {
        spec.parameters["if"] = json!({"properties":{"base_ref":{"type":"null"}}});
        spec.parameters["then"] = json!({"required":["citations"],"properties":{"citations":{"type":"array"},"metadata":{"required":["type","title"],"properties":{"remove":false}}}});
    }
    spec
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
fn identified(catalog: &discovery::Catalog<'_>, p: &discovery::Pin, field: &str) -> Result<Value> {
    let w = catalog.workspace;
    let m = parse_note(&w.read(&p.path)?)
        .map(|v| v.0)
        .unwrap_or_default();
    ensure!(
        m["id"].is_string() && !crate::workspace::report_view(&p.path, &m),
        "{field}: {} is not an identified project document. Use raw text in citations or a link. For context select an identified document.",
        p.path
    );
    let id = tools::string(&m, "id")?;
    crate::records::lookup_id(id)?;
    let doc = catalog.by_id(id)?;
    ensure!(
        doc.path == p.path && doc.hash == p.sha256,
        "{field}: {} does not own active document {id}",
        p.path
    );
    Ok(m)
}

pub(super) fn resolve(
    chat: &State,
    catalog: &discovery::Catalog<'_>,
    path: &str,
    key: &str,
    value: &Value,
) -> Result<Value> {
    let w = catalog.workspace;
    if key == "estimates" {
        return Ok(value.clone());
    }
    let get = |v: &Value| pin(chat, w, v.as_str().context("Expected source_ref")?);
    if matches!(key, "capacity_source" | "capacity_question") {
        return Ok(json!(get(value)?.path));
    }
    let Some(rows) = value.as_array() else {
        return Ok(value.clone());
    };
    let mut out = vec![];
    for (i, row) in rows.iter().enumerate() {
        if key == "calculations" && operands::selected(row) {
            out.push(row.clone());
            continue;
        }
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
        let m = identified(catalog, p, key)?;
        let id = tools::string(&m, "id")?;
        let resolved = match key {
            "planning_refs" => {
                let mut entry = json!({"id":id,"path":p.path,"version":m["version"],"sha256":p.sha256,"use":"context_only"});
                if let Some(description) = row.get("description") {
                    entry["scope"] = description.clone();
                }
                entry
            }
            "covers_ac" => json!(format!("{id}#{}", tools::string(row, "ac")?)),
            "ac_requirements" => json!(format!("{}={id}", tools::string(row, "ac")?)),
            "contexts" => {
                ensure!(m["type"] == "glossary", "contexts requires a glossary");
                json!(tools::string(&m, "context")?)
            }
            "parents" => json!(p.path),
            _ => json!(id),
        };
        out.push(resolved);
    }
    Ok(Value::Array(out))
}

pub(super) fn compile(
    chat: &State,
    catalog: &discovery::Catalog<'_>,
    path: &str,
    wire: &Value,
    base: Option<&String>,
) -> Result<(Value, String)> {
    let w = catalog.workspace;
    let body = tools::string(wire, "content")?;
    ensure!(
        body.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .lines()
            .next()
            .is_none_or(|s| s.trim() != "---"),
        "content must be Markdown body only. Put editable fields in metadata."
    );
    let patch = wire["metadata"]
        .as_object()
        .context("metadata object required")?;
    let mut legacy_table = None;
    let mut meta = if let Some(expected) = base {
        let text = w.read(path)?;
        ensure!(
            hash(text.as_bytes()) == *expected,
            "Edit base changed. Read again."
        );
        let (mut m, prior_body) = parse_note(&text)?;
        if m["type"] == "pbi" && m.get("estimates").is_none() {
            legacy_table = crate::planning::estimates::original_table(&prior_body)
                .ok()
                .flatten()
                .map(str::to_owned);
        }
        if m.get("calculations").is_some()
            && !patch.contains_key("calculations")
            && !wire["metadata"]["remove"]
                .as_array()
                .is_some_and(|r| r.iter().any(|k| k == "calculations"))
        {
            let mut prior = m.clone();
            prior.as_object_mut().unwrap().remove("planning_refs");
            grounding::calculations::audit(w,&prior,&prior_body).context("Preserved calculations no longer verify. Select current inputs and explicitly replace calculations.")?;
        }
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
        KINDS.contains(&kind.as_str()),
        "Use the registered native operation for {kind}"
    );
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
    if kind == "glossary"
        && let Some(c) = patch.get("context")
        && base.is_some()
    {
        ensure!(c == &meta["context"], "Preserve glossary identity");
    }
    if (patch.get("advisory_only").unwrap_or(&meta["advisory_only"]) == true)
        && patch
            .get("items")
            .is_some_and(|v| v.as_array().is_some_and(|l| !l.is_empty()))
    {
        anyhow::bail!(
            "items schedules work. Omit it for an advisory draft. Use optional planning_refs for context."
        );
    }
    for (k, value) in patch {
        if k == "remove" {
            continue;
        }
        ensure!(applies(k, &kind), "metadata.{k} does not apply to {kind}");
        let replacement = resolve(chat, catalog, path, k, value)?;
        // Legacy notes may spell a parent as an ID. Keep that representation
        // only when its exact ordered targets are unchanged.
        if k == "parents"
            && base.is_some()
            && let Some(old) = meta[k].as_array()
            && let Some(new) = replacement.as_array()
            && old.len() == new.len()
            && old.iter().zip(new).all(|(a, b)| {
                a.as_str()
                    .and_then(|id| catalog.path(id).ok())
                    .as_deref()
                    .is_some_and(|path| b == path)
            })
        {
            continue;
        }
        meta[k] = replacement;
        if k == "forecast_input" {
            meta["forecast_version"] = json!(1);
        }
    }
    let body = links::render(w, chat, path, body)?;
    let body = if kind == "pbi" {
        if meta.get("estimates").is_none()
            && let Some(raw) = crate::planning::estimates::original_table(&body)?
        {
            ensure!(
                legacy_table.as_deref() == Some(raw),
                "For new or changed PBI estimates send metadata.estimates and put {{{{estimates}}}} under ## Estimates"
            );
        }
        crate::planning::estimates::render(&meta, &body)?
    } else {
        body
    };
    Ok((meta, body))
}

// Never issue an implicit read of another document. Omit a relation from the
// editable patch until the session has a matching receipt for every member.
fn project(
    chat: &State,
    catalog: &discovery::Catalog<'_>,
    m: &Value,
    key: &str,
    value: &Value,
) -> Option<Value> {
    let w = catalog.workspace;
    if key == "estimates" {
        return Some(value.clone());
    }
    let handle = |target: &str, at: Option<u64>, digest: Option<&str>| {
        let locator = if key == "contexts" {
            format!("02_Domain/{target}/CONTEXT.md")
        } else {
            target.to_string()
        };
        let path = catalog.path(&locator).ok()?;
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
                    if item["operation"].get("estimate").is_some() {
                        return None;
                    }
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

pub(super) fn inspect(
    chat: &State,
    catalog: &discovery::Catalog<'_>,
    text: &str,
    result: &mut Value,
) {
    let w = catalog.workspace;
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
            if let Some(projected) = project(chat, catalog, &m, k, v) {
                edit[k] = projected;
            } else {
                preserved.push(k.clone());
            }
        }
    }
    let body = match crate::planning::estimates::editable(&m, &body) {
        Ok(v) => v,
        Err(e) => {
            result["estimate_issue"] = json!(e.to_string());
            return;
        }
    };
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
    let ranges = m["evidence_ranges"].as_array().into_iter().flatten();
    let mut stale = Vec::new();
    for row in ranges {
        let Some(path) = row["path"].as_str() else {
            continue;
        };
        if w.read(path)
            .is_ok_and(|s| row["sha256"] == hash(s.as_bytes()))
        {
            continue;
        }
        stale.push(json!({"path":path,"start_line":row["start_line"],"end_line":row["end_line"],"repair":"Read the changed source and replace citations."}));
        if stale.len() == 32 {
            break;
        }
    }
    if !stale.is_empty() {
        crate::claims::locate_stale(w, result, &mut stale);
    }
    result["editable_metadata"] = edit;
    result["editable_content"] = json!(lines.join("\n"));
    result["preserved_fields"] = json!(preserved);
    result["stale_citations"] = json!(stale);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn structured_patch_is_closed_and_preserves_the_exact_base() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let w = Workspace::at(temp.path().to_path_buf());
        let path = "05_Backlog/PBI-1.md";
        let note = "---\nid: PBI-1\ntype: pbi\ntitle: Initial\ndoc_status: draft\nwork_type: feature\nowner: User\nsatisfies: [REQ-1]\nx-user: [one,two]\nversion: 4\n---\nBody\n";
        crate::workspace::atomic_write(&w.path(path)?, note.as_bytes())?;
        let chat = State::default();
        let catalog = discovery::Catalog::new(&w);
        let schema = chat
            .specs()
            .into_iter()
            .find(|s| s.name == "write_draft")
            .unwrap()
            .parameters;
        let base = hash(note.as_bytes());
        let mut wire = json!({"target":path,"base_ref":"R01234567890123456789","content":"New body","metadata":{"title":"Changed","remove":["owner"],"satisfies":[]}});
        tools::validate_arguments(&schema, &wire)?;
        let (m, body) = compile(&chat, &catalog, path, &wire, Some(&base))?;
        assert_eq!(body, "New body");
        assert_eq!(m["satisfies"], json!([]));
        assert_eq!(m["work_type"], "feature");
        assert_eq!(m["x-user"], json!(["one", "two"]));
        assert!(m.get("owner").is_none() && m.get("version").is_none());
        assert!(compile(&chat, &catalog, path, &wire, Some(&String::new())).is_err());
        for invalid in [
            json!({"version":1}),
            json!({"sha256":"x"}),
            json!({"id":"PBI-2"}),
            json!({"remove":["title"]}),
            json!({"title":null}),
            json!({"parents":["BRD-1"]}),
            json!({"approved":true}),
        ] {
            wire["metadata"] = invalid;
            assert!(tools::validate_arguments(&schema, &wire).is_err());
        }
        for invalid in [
            json!({"type":"prd"}),
            json!({"covers_ac":[]}),
            json!({"owner":"x","remove":["owner"]}),
        ] {
            wire["metadata"] = invalid;
            assert!(compile(&chat, &catalog, path, &wire, Some(&base)).is_err());
        }
        wire["metadata"] = json!({});
        assert_eq!(
            compile(&chat, &catalog, path, &wire, Some(&base))?.0["satisfies"],
            json!(["REQ-1"])
        );
        wire["content"] = json!(note);
        assert!(compile(&chat, &catalog, path, &wire, Some(&base)).is_err());
        Ok(())
    }

    #[test]
    fn typed_estimate_patch_keeps_only_the_checked_projection() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let w = Workspace::at(dir.path().to_path_buf());
        crate::workspace::atomic_write(
            &w.path("00_Governance/Settings.md")?,
            b"---\nagent_language: en\ndocument_language: en\n---\n",
        )?;
        let chat = State::default();
        let catalog = discovery::Catalog::new(&w);
        let path = "05_Backlog/PBI-1.md";
        let mut input = json!({"target":path,"base_ref":null,"citations":[],"metadata":{"type":"pbi","title":"First","work_type":"feature","estimates":[{"role":"dev","optimistic":1,"likely":2,"pessimistic":3}]},"content":"# First\n## Estimates\n{{estimates}}"});
        let schema = chat
            .specs()
            .into_iter()
            .find(|s| s.name == "write_draft")
            .unwrap()
            .parameters;
        tools::validate_arguments(&schema, &input)?;
        let (mut m, body) = compile(&chat, &catalog, path, &input, None)?;
        assert!(body.contains("| dev | 1 | 2 | 3 |"));
        m["version"] = json!(1);
        let text = crate::workspace::note(m.clone(), &body)?;
        crate::workspace::atomic_write(&w.path(path)?, text.as_bytes())?;
        let mut view = json!({"range":{"start_line":1}});
        inspect(&chat, &catalog, &text, &mut view);
        assert_eq!(view["editable_content"], input["content"]);
        assert_eq!(view["editable_metadata"]["estimates"], m["estimates"]);
        input["metadata"] = json!({});
        let (same, result) = compile(&chat, &catalog, path, &input, Some(&hash(text.as_bytes())))?;
        assert_eq!(same["estimates"], m["estimates"]);
        assert_eq!(result, body);
        input["content"] = json!(body);
        assert!(compile(&chat, &catalog, path, &input, Some(&hash(text.as_bytes()))).is_err());
        Ok(())
    }
    #[test]
    fn large_parent_replacement_and_projection_use_fresh_invocation_snapshots() -> Result<()> {
        use discovery::Catalog;
        let tmp = tempfile::tempdir()?;
        let w = Workspace::at(tmp.path().to_owned());
        let mut chat = State::default();
        let mut parents = vec![];
        let mut handles = vec![];
        for n in 0..96 {
            let id = format!("BRD-{n}");
            let path = format!("04_Requirements/{id}.md");
            let note = format!(
                "---\nid: {id}\ntype: brd\ntitle: Parent\nversion: 1\ndoc_status: draft\n---\nBody\n"
            );
            crate::workspace::atomic_write(&w.path(&path)?, note.as_bytes())?;
            let key = format!("R{n:020x}");
            chat.pins.insert(
                key.clone(),
                discovery::Pin {
                    document_id: None,
                    path,
                    sha256: hash(note.as_bytes()),
                    first: 1,
                    last: 8,
                    proof_base: None,
                },
            );
            parents.push(id);
            handles.push(key);
        }
        let path = "04_Requirements/PRD-1.md";
        let base = format!(
            "---\nid: PRD-1\ntype: prd\ndoc_status: draft\ntitle: Product\nversion: 1\nparents: {}\n---\nBody\n",
            serde_json::to_string(&parents)?
        );
        crate::workspace::atomic_write(&w.path(path)?, base.as_bytes())?;
        let wire = json!({"metadata":{"parents":handles},"content":"Body"});
        let digest = hash(base.as_bytes());
        let prepare = |catalog: &Catalog<'_>| compile(&chat, catalog, path, &wire, Some(&digest));
        let write = Catalog::new(&w);
        let (meta, _) = prepare(&write)?;
        assert_eq!(meta["parents"], json!(parents));
        assert_eq!(write.loads.get(), 1);
        let read = Catalog::new(&w);
        let mut result = json!({"range":{"start_line":1}});
        inspect(&chat, &read, &base, &mut result);
        assert_eq!(result["editable_metadata"]["parents"], json!(handles));
        assert_eq!(read.loads.get(), 1);
        let original = w.path("04_Requirements/BRD-95.md")?;
        let duplicate = w.path("04_Requirements/duplicate.md")?;
        std::fs::copy(&original, &duplicate)?;
        assert!(prepare(&Catalog::new(&w)).is_err());
        std::fs::remove_file(duplicate)?;
        let changed = std::fs::read_to_string(&original)?.replace("Body", "Changed");
        crate::workspace::atomic_write(&original, changed.as_bytes())?;
        assert!(format!("{:#}", prepare(&Catalog::new(&w)).unwrap_err()).contains("Stale"));
        Ok(())
    }

    #[test]
    fn navigation_uses_a_current_pin_without_granting_authority() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let w = Workspace::at(temp.path().to_path_buf());
        let path = "04_Requirements/BRD-1.md";
        let note = "---\nid: BRD-1\ntype: brd\ntitle: 試辦\nversion: 2\n---\nBody\n";
        crate::workspace::atomic_write(&w.path(path)?, note.as_bytes())?;
        let mut chat = State::default();
        let key = "R01234567890123456789";
        chat.pins.insert(
            key.into(),
            discovery::Pin {
                document_id: None,
                path: path.into(),
                sha256: hash(note.as_bytes()),
                first: 1,
                last: 7,
                proof_base: None,
            },
        );
        let body =
            "{{link:R01234567890123456789}} and `{{link:example}}`\n\n[web](https://example.org)";
        let target = "09_Operations/PLAN-1.md";
        let out = links::render(&w, &chat, target, body)?;
        assert_eq!(
            out,
            "[試辦](../04_Requirements/BRD-1.md) and `{{link:example}}`\n\n[web](https://example.org)"
        );
        for invalid in [
            format!("[DEV]({key})"),
            format!("[DEV]({{{{link:{key}}}}})"),
            format!("[DEV][dev]\n\n[dev]: {key}"),
            format!("![]({key})"),
            format!("[[{key}|DEV]]"),
            "[unknown](Raaaaaaaaaaaaaaaaaaaa)".into(),
        ] {
            let err = links::render(&w, &chat, target, &invalid).unwrap_err();
            assert!(err.to_string().contains("content"), "{err}");
        }
        let literals = format!(
            "\n[real](../04_Requirements/BRD-1.md) [web](https://example.org/{key}) `[demo]({key})`\n\n~~~\n[x]({key})\n~~~"
        );
        assert_eq!(links::render(&w, &chat, target, &literals)?, literals);
        assert_eq!(links::render(&w, &chat, target, &out)?, out);
        assert!(
            check_form(&json!({"metadata":{"planning_refs":[{"source_ref":"BRD-1"}]}}))
                .unwrap_err()
                .to_string()
                .contains("planning_refs[0]")
        );
        crate::workspace::atomic_write(&w.path(path)?, b"changed")?;
        assert!(
            links::render(&w, &chat, target, body)
                .unwrap_err()
                .to_string()
                .contains("Stale")
        );
        Ok(())
    }
}
