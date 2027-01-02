//! An operator can classify one open question for one named design output.
//! Receipts live outside model-writable paths. No question or source is edited.
use super::*;
mod estimate;
use crate::workspace::{WorkspaceLock, atomic_write, hash};
use std::io::{BufReader, Write};

pub(super) fn kind(target: &str) -> Option<&'static str> {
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

// A scope receipt binds the target *before* the write. Only the read-only
// projection of a completed native write may use its historical preimage.
#[derive(Clone, Copy)]
pub(super) enum Target<'a> {
    Live,
    BeforeSave(Option<&'a str>),
}

fn receipt(
    w: &Workspace,
    q: &Document,
    target: &str,
    evidence: &str,
    sha: &str,
    version: Target<'_>,
) -> Result<Value> {
    let prior = match version {
        Target::BeforeSave(sha) => sha.map(str::to_owned),
        Target::Live => w
            .path(target)?
            .try_exists()?
            .then(|| w.read(target))
            .transpose()?
            .map(|text| hash(text.as_bytes())),
    };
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
        json!({"scope":receipt(w,&q,target,evidence,&sha,Target::Live)?,"question_note":w.read(question)?,"behavior_evidence":text}),
    )
}

fn receipt_bytes(path: &std::path::Path) -> Result<Option<Vec<u8>>> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        metadata.is_file() && metadata.len() <= 65536,
        "Expected a regular scope receipt of at most 64 KiB"
    );
    Ok(Some(std::fs::read(path)?))
}

fn classification_review(w: &Workspace, mut view: Value) -> Result<(Value, Option<Vec<u8>>)> {
    let scope = &view["scope"];
    let dest = location(w, scope)?;
    if let Some(bytes) = receipt_bytes(&dest)? {
        if serde_json::from_slice::<Value>(&bytes).is_ok_and(|prior| prior["scope"] == *scope) {
            view["existing_receipt_sha256"] = json!(hash(&bytes));
            return Ok((view, None));
        }
        let sha = hash(&bytes);
        let backup = format!(
            ".pm-agent/execution-scope/repairs/{}-{sha}.bak",
            hash(scope.to_string().as_bytes())
        );
        view["repair"] = json!({"action":"Back up and replace this damaged exact-target receipt","prior_sha256":sha,"backup":backup});
        return Ok((view, Some(bytes)));
    }
    Ok((view, None))
}

pub fn classify(
    w: &Workspace,
    question: &str,
    target: &str,
    evidence: &str,
    expect: Option<&str>,
) -> Result<Value> {
    confirm_scope(
        w,
        || snapshot(w, question, target, evidence),
        expect,
        "Classify only if this question concerns execution prerequisites and does not change the evidenced behavior for this exact draft. The question remains open.",
    )
}
pub fn classify_estimate(w: &Workspace, question: &str, expect: Option<&str>) -> Result<Value> {
    confirm_scope(
        w,
        || estimate::view(w, question),
        expect,
        "Classify only if effort alone is pending. Cancel for any uncertain behavior, criterion or missing evidence.",
    )
}
fn confirm_scope(
    w: &Workspace,
    view_fn: impl Fn() -> Result<Value>,
    expect: Option<&str>,
    message: &str,
) -> Result<Value> {
    use crate::operator_terminal::{ask, display, open};
    let (view, _) = classification_review(w, view_fn()?)?;
    let digest = hash(view.to_string().as_bytes());
    let Some(expect) = expect else {
        return Ok(json!({"review_sha256":digest,"review":view}));
    };
    ensure!(expect == digest, "Scope review changed; preview again");
    let mut tty = open()?;
    let mut input = BufReader::new(tty.try_clone()?);
    writeln!(
        tty,
        "{}\n{message}",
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
    let (current, damaged) = classification_review(w, view_fn()?)?;
    ensure!(current == view, "Scope or source changed during review");
    let scope = &view["scope"];
    let dest = location(w, scope)?;
    if let Some(bytes) = &damaged {
        let backup = w.path(crate::tools::string(&view["repair"], "backup")?)?;
        if let Some(existing) = receipt_bytes(&backup)? {
            ensure!(
                existing == *bytes,
                "Repair backup conflicts; inspect private scope state"
            );
        } else {
            atomic_write(&backup, bytes)?;
        }
    }
    if view.get("existing_receipt_sha256").is_none() {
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
            scope["evidence"]
                .as_str()
                .or_else(|| (scope["kind"] == "case_design").then_some("")),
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
        if let Ok(view) = (if scope["kind"] == "case_design" {
            estimate::view(w, q)
        } else {
            snapshot(w, q, target, source)
        }) && view["scope"] == *scope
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
    permits_at(w, q, target, content, citations, Target::Live)
}

pub(super) fn permits_at(
    w: &Workspace,
    q: &Document,
    target: &str,
    content: &str,
    citations: &[Value],
    version: Target<'_>,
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
        let expected = receipt(w, q, target, path, sha, version)?;
        let dest = location(w, &expected)?;
        if let Some(bytes) = receipt_bytes(&dest)? {
            let saved: Value = serde_json::from_slice(&bytes)
                .with_context(|| format!("Invalid execution-scope receipt for {} and {target}; preview questions execution-scope again to review a repair", q.path))?;
            ensure!(
                saved["scope"] == expected,
                "Changed execution-scope receipt; preview questions execution-scope again to review a repair"
            );
            ensure!(
                evidence_text(w, path)?.0 == sha,
                "Execution-scope evidence changed"
            );
            return design_fields(&m, kind);
        }
    }
    if kind == "testcase" && estimate::permits(w, q, target, &m, citations)? {
        return design_fields(&m, kind);
    }
    Ok(false)
}
fn design_fields(m: &Value, kind: &str) -> Result<bool> {
    // Only design metadata is eligible. Operational, execution and formal records
    // and unrecognized fields continue through the existing blocking policy.
    for (key, v) in m.as_object().context("Expected draft metadata")? {
        if v.is_null() {
            continue;
        }
        let allowed = match key.as_str() {
            "id" | "type" | "version" | "title" | "doc_status" | "language" | "contexts"
            | "evidence" | "sources" | "evidence_paths" => true,
            "parents" => kind == "requirement" || kind == "pbi",
            "requirement_kind" => kind == "requirement" && matches!(v.as_str(), Some("FR" | "NFR")),
            "depends_on" => kind == "pbi" && v.as_array().is_some_and(Vec::is_empty),
            "work_type" | "satisfies" | "ac_requirements" => kind == "pbi",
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
    Ok(true)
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
