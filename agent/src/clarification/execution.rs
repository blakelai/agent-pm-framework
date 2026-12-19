//! An operator can classify one open question for one named design output.
//! Receipts live outside model-writable paths. No question or source is edited.
use super::*;
use crate::workspace::{WorkspaceLock, atomic_write, hash};
use std::io::{BufReader, Write};

fn kind(target: &str) -> Option<&'static str> {
    let (dir, file) = target.rsplit_once('/')?;
    let id = file.strip_suffix(".md")?;
    records::identifier(id).ok()?;
    match (dir, id.split_once('-')?.0) {
        ("04_Requirements" | "04_Requirements/Items", "REQ") => Some("requirement"),
        ("05_Backlog", "PBI") => Some("pbi"),
        ("08_Verification/Cases", "TC") => Some("testcase"),
        _ => None,
    }
}

fn receipt(w: &Workspace, q: &Document, target: &str, evidence: &str, sha: &str) -> Result<Value> {
    let prior = w
        .path(target)?
        .try_exists()?
        .then(|| w.read(target))
        .transpose()?
        .map(|text| hash(text.as_bytes()));
    Ok(
        json!({"target_before_sha256":prior,"version":1,"classification":"execution_only","question":q.path,"question_sha256":q.hash,
           "target":target,"kind":kind(target),"evidence":evidence,"evidence_sha256":sha}),
    )
}
fn location(w: &Workspace, receipt: &Value) -> Result<std::path::PathBuf> {
    w.path(&format!(
        ".pm-agent/execution-scope/v1/{}.json",
        hash(receipt.to_string().as_bytes())
    ))
}

fn evidence_text(w: &Workspace, path: &str) -> Result<(String, String)> {
    let text = w.read(path)?;
    let sha = hash(text.as_bytes());
    if path == format!("01_Sources/Assets/{sha}.md") {
        return Ok((sha, text));
    }
    let d = records::read(w, path)?;
    ensure!(
        d.kind == "question"
            && d.metadata["clarification_schema"] == PROFILE
            && d.metadata["workflow_status"] == "resolved"
            && d.metadata["answer_path"]
                .as_str()
                .is_some_and(|p| p.starts_with("01_Sources/Assets/CLARIFICATION-"))
            && d.id
                .as_ref()
                .is_some_and(|id| path == format!("07_Decisions/{id}.md")),
        "Use a content-addressed Markdown original or a resolved Question with its published decision"
    );
    let result = answer(w, &d)?;
    let records = Records::for_edit(w)?;
    crate::runtime::Session::verify_published_source(w, &records, &d)?;
    Ok((sha, result))
}

fn snapshot(w: &Workspace, question: &str, target: &str, evidence: &str) -> Result<Value> {
    ensure!(
        kind(target).is_some(),
        "Expected an exact REQ, PBI or TC Markdown path with its record ID as filename"
    );
    super::safe_target(w, target)?;
    let records = Records::for_edit(w)?;
    let q = records::read(w, question)?;
    ensure!(
        q.kind == "question"
            && q.metadata["workflow_status"] == "open"
            && q.metadata["answer_path"].is_null()
            && q.metadata["blocking_scope"] == "records"
            && q.id
                .as_ref()
                .is_some_and(|id| question == format!("07_Decisions/{id}.md")),
        "Expected a current open record-scoped Question"
    );
    super::affected(&records, &q)?;
    let (sha, text) = evidence_text(w, evidence)?;
    Ok(
        json!({"scope":receipt(w,&q,target,evidence,&sha)?,"question_note":w.read(question)?,"behavior_evidence":text}),
    )
}

pub fn classify(
    w: &Workspace,
    question: &str,
    target: &str,
    evidence: &str,
    expect: Option<&str>,
) -> Result<Value> {
    use crate::operator_terminal::{ask, display, open};
    let view = snapshot(w, question, target, evidence)?;
    let digest = hash(view.to_string().as_bytes());
    let Some(expect) = expect else {
        return Ok(json!({"review_sha256":digest,"review":view}));
    };
    ensure!(expect == digest, "Scope review changed; preview again");
    let mut tty = open()?;
    let mut input = BufReader::new(tty.try_clone()?);
    writeln!(
        tty,
        "{}\nClassify only if this question concerns execution prerequisites and does not change the evidenced behavior for this exact draft. The question remains open.",
        display(&serde_json::to_string_pretty(&view)?)
    )?;
    let phrase = format!("CLASSIFY {}", uuid::Uuid::new_v4().simple());
    ensure!(
        ask(
            &mut input,
            &mut tty,
            &format!("Type {phrase} to confirm, or press Enter to cancel:")
        )? == phrase,
        "Classification cancelled"
    );
    let _lock = WorkspaceLock::acquire(w)?;
    ensure!(
        snapshot(w, question, target, evidence)? == view,
        "Scope or source changed during review"
    );
    let scope = &view["scope"];
    let dest = location(w, scope)?;
    if dest.try_exists()? {
        let prior: Value = serde_json::from_slice(&std::fs::read(&dest)?)?;
        ensure!(
            prior["scope"] == *scope,
            "Existing receipt differs; inspect private scope state"
        );
    } else {
        atomic_write(
            &dest,
            serde_json::to_string_pretty(
                &json!({"scope":scope,"confirmed_at":records::timestamp()}),
            )?
            .as_bytes(),
        )?;
    }
    Ok(json!({"classified":true,"scope":scope}))
}

/// Advertise only receipts that still match the question, target and verified source.
pub(crate) fn current_targets(
    w: &Workspace,
    session: &str,
    paths: &BTreeSet<&str>,
) -> Result<Vec<Value>> {
    let dir = w.path(".pm-agent/execution-scope/v1")?;
    let mut scopes = Vec::new();
    if paths.is_empty() || !dir.try_exists()? {
        return Ok(scopes);
    }
    for (index, entry) in std::fs::read_dir(dir)?.enumerate() {
        ensure!(
            index < 4096,
            "Too many execution-scope receipts to inspect safely"
        );
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_ok_and(|kind| kind.is_file())
            || !entry.metadata().is_ok_and(|m| m.len() <= 65536)
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let Ok(stored) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let scope = &stored["scope"];
        let (Some(q), Some(target), Some(source)) = (
            scope["question"].as_str(),
            scope["target"].as_str(),
            scope["evidence"].as_str(),
        ) else {
            continue;
        };
        if !paths.contains(q) || entry.path() != location(w, scope)? {
            continue;
        }
        let question = records::read(w, q)?;
        if question.metadata["session_id"] != session {
            continue;
        }
        if let Ok(view) = snapshot(w, q, target, source)
            && view["scope"] == *scope
        {
            scopes.push(scope.clone());
            ensure!(
                scopes.len() <= 64,
                "Too many current design scopes to present together"
            );
        }
    }
    scopes.sort_by(|a, b| {
        a["target"]
            .as_str()
            .cmp(&b["target"].as_str())
            .then_with(|| a.to_string().cmp(&b.to_string()))
    });
    Ok(scopes)
}

pub(super) fn permits(
    w: &Workspace,
    q: &Document,
    target: &str,
    content: &str,
    citations: &[Value],
) -> Result<bool> {
    let Some(kind) = kind(target) else {
        return Ok(false);
    };
    let (m, _) = workspace::parse_note(content)?;
    if q.metadata["workflow_status"] != "open"
        || q.metadata["blocking_scope"] != "records"
        || m["doc_status"] != "draft"
        || m["type"] != kind
        || m["id"].as_str()
            != std::path::Path::new(target)
                .file_stem()
                .and_then(|s| s.to_str())
    {
        return Ok(false);
    }
    if !w.path(".pm-agent/execution-scope/v1")?.try_exists()? {
        return Ok(false);
    }
    for c in citations {
        let (Some(path), Some(sha)) = (c["path"].as_str(), c["sha256"].as_str()) else {
            continue;
        };
        let expected = receipt(w, q, target, path, sha)?;
        let dest = location(w, &expected)?;
        if dest.try_exists()? {
            let saved: Value = serde_json::from_slice(&std::fs::read(dest)?)
                .with_context(|| format!("Invalid execution-scope receipt for {} and {target}; review the scope again", q.path))?;
            ensure!(
                saved["scope"] == expected,
                "Changed execution-scope receipt"
            );
            ensure!(
                evidence_text(w, path)?.0 == sha,
                "Execution-scope evidence changed"
            );
            // Only design metadata is eligible. Operational, execution and formal records
            // and unrecognized fields continue through the existing blocking policy.
            for (key, v) in m.as_object().context("Expected draft metadata")? {
                if v.is_null() {
                    continue;
                }
                let allowed = match key.as_str() {
                    "id" | "type" | "version" | "title" | "doc_status" | "language"
                    | "contexts" | "evidence" | "sources" | "evidence_paths" => true,
                    "parents" => kind == "requirement" || kind == "pbi",
                    "requirement_kind" => {
                        kind == "requirement" && matches!(v.as_str(), Some("FR" | "NFR"))
                    }
                    "depends_on" => kind == "pbi" && v.as_array().is_some_and(Vec::is_empty),
                    "work_type" | "satisfies" => kind == "pbi",
                    "delivery_status" => kind == "pbi" && v == "proposed",
                    "workflow_status" => v == "draft",
                    "requirements" | "covers_ac" => kind == "testcase",
                    _ => false,
                };
                if !allowed {
                    anyhow::bail!(
                        "Execution-only design scope does not permit field {} with this value. Preserve real dependencies and use the ordinary decision workflow.",
                        serde_json::to_string(key)?
                    );
                }
            }
            return Ok(true);
        }
    }
    Ok(false)
}

/// Only include receipts whose exact pinned input is present and whose question
/// actually intersects the candidate through the normal design gate.
pub(crate) fn review_bindings(
    w: &Workspace,
    session: &str,
    paths: &BTreeSet<&str>,
    packet: &crate::grounding::Packet,
    args: &Value,
) -> Result<Vec<Value>> {
    let pins = args["citations"]
        .as_array()
        .context("Missing draft citations")?;
    let scopes = current_targets(w, session, paths)?;
    let mut bound = Vec::new();
    for mut scope in scopes {
        if scope["kind"] != "pbi"
            || scope["target"] != packet.path
            || !pins
                .iter()
                .any(|c| c["path"] == scope["evidence"] && c["sha256"] == scope["evidence_sha256"])
        {
            continue;
        }
        let q = records::read(w, crate::tools::string(&scope, "question")?)?;
        let records = Records::for_edit(w)?;
        let affected = effective_affected(&records, &q)?;
        if candidate_scope(&records, &packet.path, Some(&packet.candidate), pins)?
            .iter()
            .any(|p| affected.contains_key(p))
            && permits(w, &q, &packet.path, &packet.candidate, pins)?
        {
            scope["title"] = json!(q.title);
            bound.push(scope);
        }
    }
    Ok(bound)
}
