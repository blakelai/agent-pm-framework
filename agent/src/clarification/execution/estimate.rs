use super::*;
use crate::{freshness::Inventory, traceability};

pub(super) fn view(w: &Workspace, question: &str) -> Result<Value> {
    let r = Records::for_edit(w)?;
    let q = records::read(w, question)?;
    ensure!(
        q.kind == "question"
            && q.metadata["workflow_status"] == "open"
            && q.metadata["answer_path"].is_null()
            && !withdrawn(&q),
        "Expected an unanswered question"
    );
    let (target, plan, publication) = crate::runtime::Session::design_pair(w, &r, &q)?;
    let d = records::read(w, &target)?;
    let m = &d.metadata;
    ensure!(
        d.kind == "pbi"
            && m["doc_status"] == "draft"
            && m["delivery_status"] == "proposed"
            && m["baseline"].is_null()
            && m["baseline_id"].is_null()
            && m["sprint"].is_null()
            && m["owner"].is_null()
            && Inventory::scan(&r).upstream(&d).is_empty(),
        "Requires a current proposed unassigned draft package"
    );
    let id = d.id.as_ref().context("Missing PBI ID")?;
    ensure!(r.by_id(id)?.path == target, "Ambiguous package");
    let ac = traceability::declared_criteria(&d.body);
    let mut requirements = BTreeMap::new();
    let mut originals = BTreeMap::new();
    let mut texts = BTreeMap::new();
    let rows = m["sources"]
        .as_array()
        .context("No pinned behavior sources")?;
    for req in r.targets(m.get("satisfies"), &["requirement"])? {
        ensure!(
            rows.iter()
                .any(|v| v["resource"] == req.path && v["sha256"] == req.hash),
            "Pin the current satisfied requirement {}",
            req.path
        );
        texts.insert(req.path.clone(), req.body);
        requirements.insert(req.path, req.hash);
    }
    for row in rows {
        let path = crate::tools::string(row, "resource")?;
        if let Ok((sha, text)) = evidence_text(w, path) {
            ensure!(row["sha256"] == sha, "Behavior evidence changed");
            originals.insert(path, sha);
            texts.insert(path.to_string(), text);
        }
    }
    ensure!(
        !originals.is_empty() && !requirements.is_empty() && !ac.is_empty(),
        "Need pinned original behavior evidence, requirements and declared AC"
    );
    let scope = json!({"version":1,"classification":"estimate_only","kind":"case_design","target":target,"target_before_sha256":d.hash,"pbi":id,"criteria":ac,"requirements":requirements,"originals":originals,"plan":plan,"publication":publication,"question":question,"question_sha256":q.hash});
    ensure!(scope.to_string().len() < 64000, "Scope too large");
    Ok(
        json!({"scope":scope,"question_note":w.read(question)?,"package":d.body,"behavior_evidence":texts,
 "review_instruction":"Confirm only if the open decision affects effort alone and every listed acceptance criterion is already evidenced. Permits ordinary review of draft test design only. No acceptance, execution or assignment."}),
    )
}

pub(super) fn permits(
    w: &Workspace,
    q: &Document,
    target: &str,
    m: &Value,
    citations: &[Value],
) -> Result<bool> {
    let Ok(view) = view(w, &q.path) else {
        return Ok(false);
    };
    let s = &view["scope"];
    let Some(bytes) = receipt_bytes(&location(w, s)?)? else {
        return Ok(false);
    };
    ensure!(
        serde_json::from_slice::<Value>(&bytes)?["scope"] == *s,
        "Changed design receipt"
    );
    let pinned = |p: &str, h: &str| citations.iter().any(|c| c["path"] == p && c["sha256"] == h);
    let scoped = m["covers_ac"].as_array().is_some_and(|a| !a.is_empty());
    if !pinned(
        crate::tools::string(s, "target")?,
        crate::tools::string(s, "target_before_sha256")?,
    ) || !scoped
        && !s["originals"]
            .as_object()
            .unwrap()
            .iter()
            .any(|(p, h)| pinned(p, h.as_str().unwrap()))
        || citations
            .iter()
            .any(|c| c["path"] == s["plan"] || c["path"] == q.path)
    {
        return Ok(false);
    }
    let r = Records::for_edit(w)?;
    let reqs = traceability::case_scope(&r, m)?.requirements;
    if reqs.is_empty()
        || !reqs
            .iter()
            .all(|d| s["requirements"][&d.path] == d.hash && (scoped || pinned(&d.path, &d.hash)))
    {
        return Ok(false);
    }

    if w.path(target)?.try_exists()? {
        let case = records::read(w, target)?;
        if case.kind != "testcase"
            || case.metadata["doc_status"] != "draft"
            || case.metadata["id"] != m["id"]
            || !case.metadata["baseline"].is_null()
            || !case.metadata["baseline_id"].is_null()
            || case.metadata["workflow_status"]
                .as_str()
                .is_some_and(|s| s != "draft")
        {
            return Ok(false);
        }
        for key in ["requirements", "covers_ac"] {
            if case.metadata[key].as_array().is_some_and(|old| {
                !m[key]
                    .as_array()
                    .is_some_and(|new| old.iter().all(|v| new.contains(v)))
            }) {
                return Ok(false);
            }
        }
    }
    let links = traceability::metadata_criteria(&r, m)?;
    let inventory = Inventory::scan(&r);
    for (id, _) in &links {
        let d = r.by_id(id)?;
        if !pinned(&d.path, &d.hash) || !inventory.upstream(d).is_empty() {
            return Ok(false);
        }
    }
    Ok(links.iter().any(|(id, _)| s["pbi"] == *id))
}
