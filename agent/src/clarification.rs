//! Explicit question scopes and fail-closed Agent draft gates. No inferred answers.
pub(crate) mod correction;
pub(crate) mod draft_context;
pub mod execution;
pub mod force_withdrawal;
pub(crate) mod withdrawal;
use crate::{
    inspection,
    records::{self, Records},
    workspace::{self, Document, Workspace},
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const PROFILE: &str = "clarification-v1";
pub const DELIVERY_POLICY: &str = include_str!("../resources/prompts/shared/delivery-focused.md");
pub(crate) fn impact_schema() -> Value {
    json!({"type":"string","enum":["decision","operator_requested","incidental_management"],"description":tool_text!(clarification.decision_impact)})
}
const RESPONSE_FIELDS: &[&str] = &[
    "workflow_status",
    "previous_answers",
    "answer_path",
    "answer_sha256",
    "answer_source",
    "answer_received_at",
    "answer_for_sha256",
    "resolution",
    "resolution_at",
    "withdrawn_by",
    "withdrawn_at",
    "withdrawal_reason",
    "withdrawal_operation_id",
    "withdrawal_backup_path",
];
#[derive(Clone, Serialize)]
pub struct Blocker {
    pub id: String,
    pub path: String,
    pub reason: String,
}
#[derive(Serialize)]
pub struct Entry {
    pub document: Document,
    pub legacy: bool,
    pub blocked: Vec<String>,
    pub problem: Option<String>,
    pub answer: Option<String>,
}
#[derive(Serialize)]
pub struct Snapshot {
    pub loaded_at: String,
    pub entries: Vec<Entry>,
    pub problem: Option<String>,
}
impl Snapshot {
    pub fn load(w: &Workspace) -> Self {
        match Records::load(w) {
            Err(e) => Self {
                loaded_at: records::timestamp(),
                entries: vec![],
                problem: Some(format!("{e:#}")),
            },
            Ok(records) => Self::from_records(&records),
        }
    }
    pub(crate) fn from_records(records: &Records) -> Self {
        let entries = records
            .active
            .iter()
            .filter(|d| d.kind == "question")
            .map(|d| {
                let legacy = d.metadata.get("clarification_schema").is_none();
                let result = if legacy {
                    Ok(BTreeMap::new())
                } else {
                    effective_affected(records, d)
                };
                let (blocked, mut problem) = match result {
                    Ok(v) => (v.into_keys().collect(), None),
                    Err(e) => (vec![], Some(format!("{e:#}"))),
                };
                let answer = if legacy {
                    None
                } else {
                    answer(&records.workspace, d).ok()
                };
                if !legacy && d.metadata.get("answer_path").is_some() && answer.is_none() {
                    problem.get_or_insert_with(|| {
                        "The answer no longer matches the question, scope or source. Request a new response.".into()
                    });
                }
                Entry {
                    document: d.clone(),
                    legacy,
                    blocked,
                    problem,
                    answer,
                }
            })
            .collect();
        Self {
            loaded_at: records::timestamp(),
            entries,
            problem: None,
        }
    }
}

fn list(meta: &Value, key: &str) -> Result<Vec<String>> {
    meta[key]
        .as_array()
        .with_context(|| format!("{key} must be a list"))?
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .with_context(|| format!("{key} entries must be nonempty strings"))
        })
        .collect()
}
fn safe_target(w: &Workspace, path: &str) -> Result<()> {
    w.path(path)?;
    ensure!(
        path.ends_with(".md")
            && records::MANAGED
                .iter()
                .any(|r| path.starts_with(&format!("{r}/")))
            && !path
                .split('/')
                .any(|p| matches!(p, "Baselines" | "Snapshots" | "Assets")),
        "Affected path must be an exact managed Markdown path"
    );
    Ok(())
}
// Keep the two declarations separate. Paths can be planned, and even for
// existing records a path and an ID are distinct pins on a held question.
fn scope_members(meta: &Value) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    ensure!(
        meta["clarification_schema"] == PROFILE,
        "Unsupported clarification profile"
    );
    let ids = list(meta, "affected_ids")?;
    let paths = list(meta, "affected_paths")?;
    ensure!(
        ids.len() + paths.len() <= 100,
        "Question scope exceeds 100 explicit targets; split the question"
    );
    let counts = (ids.len(), paths.len());
    let ids = BTreeSet::from_iter(ids);
    let paths = BTreeSet::from_iter(paths);
    ensure!(
        counts == (ids.len(), paths.len()),
        "Question scope must not contain duplicate targets"
    );
    match meta["blocking_scope"].as_str() {
        Some("project") => ensure!(
            ids.is_empty() && paths.is_empty(),
            "Project scope has no record subset"
        ),
        Some("records") => ensure!(
            !ids.is_empty() || !paths.is_empty(),
            "Record scope needs affected_ids or exact affected_paths"
        ),
        _ => anyhow::bail!("blocking_scope must be project or records"),
    }
    Ok((ids, paths))
}

// The proposal has already passed ask_metadata, including live identity checks.
// Compare its declaration without changing either document or its receipt hash.
pub(crate) fn same_question_scope(existing: &Value, proposal: &Value) -> Result<bool> {
    Ok(["session_id", "decision_impact", "blocking_scope"]
        .iter()
        .all(|key| existing.get(*key) == proposal.get(*key))
        && scope_members(existing)? == scope_members(proposal)?)
}

pub fn scope(records: &Records, meta: &Value) -> Result<()> {
    let (ids, paths) = scope_members(meta)?;
    for id in ids {
        records::identifier(&id)?;
        records.by_id(&id).with_context(|| {
            format!("Missing scoped record {id}; repair scope or restore the record")
        })?;
    }
    for path in paths {
        safe_target(&records.workspace, &path)?;
        records.require_usable(&path)?;
    }
    Ok(())
}
/// Resolve only explicitly named, existing records. A downstream dependency
/// or a planned path cannot authorize an estimate or a discussion parent.
pub(crate) fn active_roots(records: &Records, meta: &Value) -> Result<BTreeSet<String>> {
    scope(records, meta)?;
    ensure!(
        meta["blocking_scope"] == "records",
        "Expected bounded record scope"
    );
    let mut paths = BTreeSet::new();
    for id in list(meta, "affected_ids")? {
        paths.insert(records.by_id(&id)?.path.clone());
    }
    // The same record may be identified by both its ID and exact path.
    // Preserve uniqueness checks within each representation before union.
    let mut explicit = BTreeSet::new();
    for path in list(meta, "affected_paths")? {
        let path = records.scope_path(&path)?;
        let doc = records
            .active
            .iter()
            .find(|d| d.path == path)
            .context("Expected existing affected record")?;
        ensure!(
            records
                .by_id(doc.id.as_deref().context("Missing affected record ID")?)?
                .path
                == path
                && explicit.insert(path),
            "Ambiguous or repeated affected record"
        );
    }
    paths.extend(explicit);
    Ok(paths)
}
#[derive(Debug)]
pub(crate) struct InvalidQuestionScope;
impl std::fmt::Display for InvalidQuestionScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Invalid question scope. Preserve the affected work: use records with existing IDs or exact planned document paths. Use project with no targets only for a genuinely project-wide decision.")
    }
}
pub fn ask_metadata(w: &Workspace, args: &Value, id: &str, session: &str) -> Result<Value> {
    let mut meta = json!({"type":"question","id":id,"title":crate::tools::string(args,"question")?,"language":w.language()?,
        "clarification_schema":PROFILE,"workflow_status":"open","blocking_scope":args["blocking_scope"].as_str().unwrap_or("project"),
        "affected_ids":args.get("affected_ids").cloned().unwrap_or(json!([])),"affected_paths":args.get("affected_paths").cloned().unwrap_or(json!([])),
        "owner":null,"due_date":null,"asked_at":records::timestamp(),"session_id":session});
    if let Some(impact) = args.get("decision_impact") {
        ensure!(
            matches!(
                impact.as_str(),
                Some("decision" | "operator_requested" | "incidental_management")
            ),
            "Unknown decision impact"
        );
        meta["decision_impact"] = impact.clone();
    }
    let records = Records::load(w)?;
    scope(&records, &meta).context(InvalidQuestionScope)?;
    // Validate new scope only. Historical Questions remain readable.
    for path in list(&meta, "affected_paths")? {
        ensure!(
            records.scope_path(&path)? == path
                && !path.contains('\\')
                && !path.chars().any(char::is_control),
            InvalidQuestionScope
        );
        let existing = records.active.iter().find(|d| d.path == path);
        if existing.map_or_else(
            || {
                path.rsplit('/')
                    .next()
                    .is_some_and(|n| n.starts_with("BRD-"))
            },
            |d| d.kind == "brd",
        ) {
            records.brd_target(&path).context(InvalidQuestionScope)?;
        }
    }
    for id in list(&meta, "affected_ids")? {
        let d = records.by_id(&id)?;
        if d.kind == "brd" {
            records.brd_target(&d.path).context(InvalidQuestionScope)?;
        }
    }
    if args.get("draft_context").is_some() {
        meta["draft_context"] =
            draft_context::capture(&records, &meta, list(args, "draft_context")?)
                .context(InvalidQuestionScope)?;
    }
    Ok(meta)
}
pub(crate) fn basis(d: &Document) -> Result<String> {
    let mut meta = d.metadata.clone();
    for key in RESPONSE_FIELDS {
        meta.as_object_mut()
            .context("Question metadata must be a mapping")?
            .remove(*key);
    }
    Ok(workspace::hash(
        records::canonical_json(&json!({"metadata":meta,"body":d.body.trim()} ))?.as_bytes(),
    ))
}
pub(crate) fn is_captured_input(path: &str) -> bool {
    path.strip_prefix("01_Sources/Assets/USER-")
        .and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(id, extension)| {
            !id.is_empty() && !id.contains(['/', '\\']) && matches!(extension, "md" | "txt")
        })
}

pub fn answer(w: &Workspace, d: &Document) -> Result<String> {
    ensure!(
        d.metadata["answer_for_sha256"] == basis(d)?,
        "Answer does not match the current question/scope; request a new response"
    );
    let path = records::string(&d.metadata, "answer_path")?;
    let summary = path
        .strip_prefix("01_Sources/Assets/CLARIFICATION-")
        .and_then(|s| s.strip_suffix(".md"))
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    ensure!(
        is_captured_input(&path) || summary,
        "Answer must cite the captured local user input"
    );
    let text = w.read(&path)?;
    ensure!(
        !text.trim().is_empty() && d.metadata["answer_sha256"] == workspace::hash(text.as_bytes()),
        "Answer source changed or is empty"
    );
    ensure!(
        d.metadata["answer_source"]
            == format!(
                "local-user/session/{}",
                records::string(&d.metadata, "session_id")?
            ),
        "Answer session provenance does not match"
    );
    chrono::DateTime::parse_from_rfc3339(&records::string(&d.metadata, "answer_received_at")?)?;
    if summary {
        let id = records::string(&d.metadata, "id")?;
        ensure!(
            d.metadata["resolution"] == format!("{path}#{id}"),
            "Missing reviewed conclusion locator"
        );
        return Ok(conclusion_section(&text, &id)?.to_owned());
    }
    Ok(text)
}

pub(crate) fn conclusion_section<'a>(text: &'a str, id: &str) -> Result<&'a str> {
    Ok(resolved_block(text, id)?.0)
}

fn resolved_block<'a>(text: &'a str, id: &str) -> Result<(&'a str, usize)> {
    let (section, line) = decision_block(text, id)?;
    if let Some(target) = section
        .strip_prefix("<!-- consolidated:")
        .and_then(|s| s.strip_suffix(" -->"))
    {
        ensure!(
            target.starts_with("QUESTION-")
                && target
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "Invalid consolidated locator"
        );
        let (body, start) = decision_block(text, target)?;
        ensure!(!body.contains("<!--"), "Invalid consolidated decision");
        return Ok((body, start));
    }
    Ok((section, line))
}
pub(crate) fn conclusion_lines(text: &str, id: &str) -> Result<std::ops::Range<usize>> {
    let (body, line) = resolved_block(text, id)?;
    Ok(line..line + body.lines().count())
}
fn decision_block<'a>(text: &'a str, id: &str) -> Result<(&'a str, usize)> {
    let start = format!("<!-- decision:{id} -->\n");
    let end = format!("\n<!-- end:{id} -->");
    ensure!(
        text.matches(&start).count() == 1 && text.matches(&end).count() == 1,
        "Ambiguous or missing conclusion section"
    );
    let (before, tail) = text.split_once(&start).context("Missing decision start")?;
    ensure!(
        before.is_empty() || before.ends_with('\n'),
        "Invalid decision locator"
    );
    let (decision, _) = tail.split_once(&end).context("Missing decision end")?;
    ensure!(!decision.trim().is_empty(), "Empty reviewed decision");
    Ok((decision, before.lines().count() + 2))
}
pub fn record_answer(w: &Workspace, path: &str, session: &str, source: &str) -> Result<()> {
    let d = records::read(w, path)?;
    ensure!(
        d.metadata.get("clarification_schema").is_some(),
        "Expected a scoped question"
    );
    ensure!(
        is_captured_input(source),
        "Answer must use a captured user input"
    );
    correction::ensure_current_source(w, source)?;
    write_answer(w, d, session, source, &w.read(source)?)
}

#[cfg(test)]
pub(crate) fn capture_answer(
    w: &Workspace,
    d: &Document,
    session: &str,
    text: &str,
) -> Result<String> {
    validate_recipient(&Records::load(w)?, d, session)?;
    if let Some(source) = existing_answer_source(w, d, session, text) {
        return Ok(source);
    }
    let source = format!("01_Sources/Assets/USER-{}.md", uuid::Uuid::new_v4());
    let note = prepare_answer_note(w, d, session, &source, text)?;
    let file = w.path(&source)?;
    workspace::atomic_create(&file, text.as_bytes())?;
    if let Err(error) = write_version(w, d, &note) {
        if let Err(cleanup) = std::fs::remove_file(file) {
            return Err(error.context(format!(
                "Could not remove unlinked answer {source}: {cleanup}"
            )));
        }
        return Err(error);
    }
    Ok(source)
}

pub(crate) fn existing_answer_source(
    w: &Workspace,
    d: &Document,
    session: &str,
    text: &str,
) -> Option<String> {
    if d.metadata["session_id"] == session && answer(w, d).is_ok_and(|saved| saved == text) {
        d.metadata["answer_path"].as_str().map(str::to_owned)
    } else {
        None
    }
}

pub(crate) fn validate_recipient(records: &Records, d: &Document, session: &str) -> Result<()> {
    ensure!(d.kind == "question", "Expected a question record");
    let owner = &d.metadata["session_id"];
    ensure!(
        owner.is_null() || owner == session,
        "Question belongs to another session"
    );
    if d.metadata.get("clarification_schema").is_some() {
        ensure!(
            d.metadata["workflow_status"] == "open",
            "Question is no longer open"
        );
        scope(records, &d.metadata)?;
    } else {
        ensure!(
            !matches!(
                d.metadata["workflow_status"].as_str(),
                Some("resolved" | "withdrawn")
            ),
            "Question is no longer open"
        );
    }
    Ok(())
}

pub(crate) fn prepare_answer_note(
    w: &Workspace,
    d: &Document,
    session: &str,
    source: &str,
    answer: &str,
) -> Result<String> {
    ensure!(
        is_captured_input(source),
        "Answer must use a captured user input"
    );
    ensure!(!answer.trim().is_empty(), "Answer cannot be empty");
    let mut d = d.clone();
    if d.metadata["clarification_schema"] == PROFILE && d.metadata["answer_path"].is_string() {
        let same_source = d.metadata["answer_path"] == source;
        ensure!(
            self::answer(w, &d).is_err()
                || (same_source && existing_answer_source(w, &d, session, answer).is_some()),
            "A current answer already exists. Preview its correction in Chat with /answer QUESTION-ID TEXT."
        );
        if !same_source {
            correction::archive_capture(&mut d, None)?;
        }
    }
    if d.metadata.get("clarification_schema").is_some() {
        validate_recipient(&Records::load(w)?, &d, session)?;
        d.metadata["session_id"] = json!(session);
        d.metadata["answer_for_sha256"] = json!(basis(&d)?);
        d.metadata["answer_sha256"] = json!(workspace::hash(answer.as_bytes()));
        d.metadata.as_object_mut().unwrap().remove("resolution");
        d.metadata.as_object_mut().unwrap().remove("resolution_at");
    }
    d.metadata["answer_received_at"] = json!(records::timestamp());
    d.metadata["answer_source"] = json!(format!("local-user/session/{session}"));
    d.metadata["answer_path"] = json!(source);
    if d.metadata.get("clarification_schema").is_some() {
        return workspace::note(d.metadata, &d.body);
    }
    let heading = if w.language()? == "zh-TW" {
        "使用者回覆（尚待確認是否足以釐清）"
    } else {
        "User response (resolution pending)"
    };
    workspace::note(
        d.metadata,
        &format!("{}\n\n## {heading}\n\n{answer}\n", d.body),
    )
}

pub(crate) fn write_answer(
    w: &Workspace,
    d: Document,
    session: &str,
    source: &str,
    answer: &str,
) -> Result<()> {
    let note = prepare_answer_note(w, &d, session, source, answer)?;
    ensure!(
        w.read(source)? == answer,
        "Captured answer changed before publication"
    );
    write_version(w, &d, &note)
}

pub(crate) fn write_version(w: &Workspace, d: &Document, text: &str) -> Result<()> {
    workspace::atomic_write_with(&w.path(&d.path)?, text.as_bytes(), |_| {
        ensure!(
            workspace::hash(w.read(&d.path)?.as_bytes()) == d.hash,
            "Question changed while recording the response: {}. Reopen the form to review it.",
            d.path
        );
        Ok(())
    })
}

pub fn resolve(w: &Workspace, path: &str, session: &str, resolution: &str) -> Result<()> {
    let d = records::read(w, path)?;
    ensure!(
        d.metadata["session_id"] == session && d.metadata["workflow_status"] == "open",
        "Question is not open in this session"
    );
    scope(&Records::load(w)?, &d.metadata)?;
    answer(w, &d)?;
    ensure!(
        !resolution.trim().is_empty(),
        "Explain which missing premise the response supplies"
    );
    let mut meta = d.metadata;
    ensure!(
        workspace::hash(w.read(path)?.as_bytes()) == d.hash,
        "Question changed while resolving; retry"
    );
    meta["workflow_status"] = json!("resolved");
    meta["resolution"] = json!(resolution);
    meta["resolution_at"] = json!(records::timestamp());
    workspace::atomic_write(&w.path(path)?, workspace::note(meta, &d.body)?.as_bytes())
}

pub(crate) fn withdrawn(d: &Document) -> bool {
    let operation = d.metadata.get("withdrawal_operation_id");
    let valid_operation = operation
        .and_then(Value::as_str)
        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
    let reason = d.metadata["withdrawal_reason"].as_str();
    let valid_provenance = match reason {
        Some(force_withdrawal::REASON) => {
            d.metadata["withdrawn_by"] == "local-user" && valid_operation
        }
        Some("user_withdrew" | "session_deleted" | "session_deletion_requested") => {
            d.metadata["session_id"].as_str().is_some_and(|id| {
                !id.is_empty() && d.metadata["withdrawn_by"] == format!("local-user/session/{id}")
            }) && (valid_operation
                || reason != Some("session_deletion_requested") && operation.is_none())
        }
        _ => false,
    };
    d.kind == "question"
        && d.metadata["workflow_status"] == "withdrawn"
        && valid_provenance
        && d.metadata["withdrawn_at"]
            .as_str()
            .is_some_and(|value| chrono::DateTime::parse_from_rfc3339(value).is_ok())
}

pub(crate) fn can_withdraw(d: &Document, session: &str, allow_unowned_legacy: bool) -> bool {
    let owner = &d.metadata["session_id"];
    let legacy = d.metadata.get("clarification_schema").is_none();
    d.kind == "question"
        && (owner == session || allow_unowned_legacy && owner.is_null() && legacy)
        && (d.metadata["workflow_status"] == "open"
            || d.metadata["workflow_status"].is_null() && legacy)
}

fn withdrawal_note(
    d: &Document,
    session: &str,
    reason: &str,
    at: &str,
    operation_id: &str,
) -> Result<String> {
    ensure!(
        can_withdraw(d, session, true),
        "Expected an open question owned by this session: {}",
        d.path
    );
    let mut meta = d.metadata.clone();
    meta["workflow_status"] = json!("withdrawn");
    meta["session_id"] = json!(session);
    meta["withdrawn_by"] = json!(format!("local-user/session/{session}"));
    meta["withdrawn_at"] = json!(at);
    meta["withdrawal_reason"] = json!(reason);
    meta["withdrawal_operation_id"] = json!(operation_id);
    workspace::note(meta, &d.body)
}

pub(crate) fn cleared(records: &Records, d: &Document) -> bool {
    withdrawn(d)
        || d.metadata.get("clarification_schema").is_some()
            && d.metadata["workflow_status"] == "resolved"
            && check(records, d).is_ok()
}

pub(crate) fn optional_context(records: &Records, d: &Document) -> bool {
    d.metadata["decision_impact"] == "incidental_management"
        && d.metadata["workflow_status"] == "open"
        && effective_affected(records, d).is_ok_and(|paths| paths.is_empty())
}

// Evaluate the original question contract even for optional management context.
fn effective_affected(records: &Records, d: &Document) -> Result<BTreeMap<String, String>> {
    let paths = affected(records, d)?;
    if d.metadata["workflow_status"] == "open"
        && d.metadata["decision_impact"] == "incidental_management"
        && records.workspace.delivery_focused()?
    {
        records.by_id(d.id.as_deref().context("Open question needs an ID")?)?;
        Ok(BTreeMap::new())
    } else {
        Ok(paths)
    }
}

// Keep the full diagnostic on the Question. Only a concrete target set can
// prove an answer failure irrelevant, never a missing or malformed scope.
pub(crate) fn affected_for_work(
    records: &Records,
    d: &Document,
    targets: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>> {
    let (impact, unavailable) = work_impact(records, d)?;
    if let Some(path) = unavailable {
        ensure!(
            !targets.is_empty()
                && !targets.contains(&d.path)
                && !targets.contains(&path)
                && !impact.contains_key("*")
                && !impact.keys().any(|p| targets.contains(p)),
            "Answer unavailable for a relevant question: {}",
            d.path
        );
    }
    Ok(impact)
}

// The declared impact survives an invalid response, even on a previously
// resolved record. It is never eligible for provisional or execution waivers.
fn work_impact(
    records: &Records,
    d: &Document,
) -> Result<(BTreeMap<String, String>, Option<String>)> {
    if !withdrawn(d)
        && d.metadata.get("answer_path").is_some()
        && answer(&records.workspace, d).is_err()
    {
        ensure!(
            matches!(
                d.metadata["workflow_status"].as_str(),
                Some("open" | "resolved")
            ),
            "Unexpected response on inactive question"
        );
        if d.metadata["workflow_status"] == "resolved" {
            ensure!(
                d.metadata["answer_for_sha256"] == basis(d)?,
                "Resolved question or scope changed"
            );
            records::string(&d.metadata, "resolution")?;
            chrono::DateTime::parse_from_rfc3339(&records::string(&d.metadata, "resolution_at")?)?;
        }
        scope(records, &d.metadata)?;
        let path = records.scope_path(&records::string(&d.metadata, "answer_path")?)?;
        return Ok((declared_impact(records, d)?, Some(path)));
    }
    Ok((effective_affected(records, d)?, None))
}

pub(crate) fn affected(records: &Records, d: &Document) -> Result<BTreeMap<String, String>> {
    if d.metadata["workflow_status"] == "withdrawn" {
        ensure!(
            withdrawn(d),
            "Withdrawn question lacks valid withdrawal provenance"
        );
        return Ok(BTreeMap::new());
    }
    scope(records, &d.metadata)?;
    match d.metadata["workflow_status"].as_str() {
        Some("resolved") => {
            records.by_id(d.id.as_deref().context("Resolved question needs an ID")?)?;
            answer(&records.workspace, d)?;
            records::string(&d.metadata, "resolution")?;
            chrono::DateTime::parse_from_rfc3339(&records::string(&d.metadata, "resolution_at")?)?;
            return Ok(BTreeMap::new());
        }
        Some("open") => {}
        _ => anyhow::bail!(
            "Scoped questions must be open, resolved with an actual response, or withdrawn by the user"
        ),
    }
    declared_impact(records, d)
}

// Caller has validated the explicit scope. Include descendants even for an
// invalidated resolution. A stale answer can never establish independence.
pub(crate) fn declared_impact(records: &Records, d: &Document) -> Result<BTreeMap<String, String>> {
    let mut paths = BTreeMap::new();
    if d.metadata["blocking_scope"] == "project" {
        paths.insert("*".into(), "Project-wide information gap".into());
        return Ok(paths);
    }
    let mut roots = list(&d.metadata, "affected_ids")?;
    for path in list(&d.metadata, "affected_paths")? {
        let path = records.scope_path(&path)?;
        paths.insert(path.clone(), "Explicit affected path".into());
        if let Some(id) = records
            .active
            .iter()
            .find(|r| r.path == path)
            .and_then(|r| r.id.clone())
        {
            roots.push(id);
        }
    }
    for id in roots {
        let root = records.by_id(&id)?;
        paths.insert(root.path.clone(), format!("Explicit affected record {id}"));
        for c in inspection::dependency_graph(records, &id, false)?.0 {
            paths.entry(c.path).or_insert_with(|| {
                format!(
                    "Recorded dependency: {}",
                    c.chain
                        .iter()
                        .map(|e| format!("{} → {} ({})", e.from, e.to, e.basis))
                        .collect::<Vec<_>>()
                        .join("; ")
                )
            });
        }
    }
    records.by_id(d.id.as_deref().context("Open question needs an ID")?)?;
    let blocked = paths.keys().cloned().collect();
    crate::validation::check_invalid_dependents(records, &blocked)?;
    dependency_closure(records, blocked)?;
    Ok(paths)
}

/// Describe the same recorded dependency closure that protects proposed writes.
pub(crate) fn work_scope(w: &Workspace) -> Result<(String, bool)> {
    let records = Records::for_edit(w)?;
    let mut lines = Vec::new();
    let mut scoped = true;
    for q in records
        .active
        .iter()
        .filter(|d| d.kind == "question" && !cleared(&records, d))
    {
        if q.metadata["workflow_status"] == "resolved"
            && q.metadata["clarification_schema"].is_null()
        {
            continue;
        }
        lines.push(format!(
            "{} — {}",
            q.id.as_deref().unwrap_or(&q.path),
            q.title
        ));
        match work_impact(&records, q).map(|(impact, unavailable)| {
            if unavailable.is_some() {
                lines.push(
                    "  Answer unavailable. Recheck this question before relying on it.".into(),
                );
            }
            impact
        }) {
            Ok(paths) if !paths.is_empty() && !paths.contains_key("*") => {
                lines.extend(
                    paths
                        .into_iter()
                        .map(|(path, reason)| format!("  {path}: {reason}")),
                );
            }
            Ok(paths)
                if paths.is_empty() && q.metadata["decision_impact"] == "incidental_management" =>
            {
                lines.push("  Open management context; no delivery decision depends on it.".into());
            }
            Ok(_) => {
                scoped = false;
                lines.push("  Project-wide or undetermined scope.".into());
            }
            Err(error) => {
                scoped = false;
                lines.push(format!("  Scope unavailable: {error}"));
            }
        }
    }
    let eligible = scoped && !lines.is_empty();
    let mut next = if eligible {
        "Can continue: evidence-backed work outside the listed dependencies. For an explicitly affected BRD or provisional plan, resubmit the original record and path for ordinary grounding review. Preserve pending decisions and qualify conditional work. Each proposed write is checked against its targets, sources and dependencies."
    } else {
        "Independent writes cannot be established. Inspect existing evidence and clarify the scope first."
    }.to_string();
    if eligible {
        let mut examples = Vec::new();
        for doc in records.active.iter().filter(|doc| {
            matches!(
                doc.kind.as_str(),
                "brd" | "prd" | "requirement" | "pbi" | "testcase"
            )
        }) {
            if blockers_in(&records, &doc.path, None, &[])?.is_empty() {
                examples.push(format!("  {} — {}", doc.path, doc.title));
                if examples.len() == 5 {
                    break;
                }
            }
        }
        if !examples.is_empty() {
            next.push_str(
                "\nExisting records outside the recorded blockers, available to inspect:\n",
            );
            next.push_str(&examples.join("\n"));
        }
    }
    Ok((
        format!("{next}\n\nAwaiting clarification\n{}", lines.join("\n")),
        eligible,
    ))
}

/// Evaluate both current and proposed dependencies; removing a link cannot bypass a gate.
pub fn blockers(
    w: &Workspace,
    path: &str,
    content: Option<&str>,
    citations: &[Value],
) -> Result<Vec<Blocker>> {
    let records = Records::for_edit(w)?;
    blockers_in(&records, path, content, citations)
}

/// Follow dependencies from the proposed version, the persisted version and citations.
pub(crate) fn candidate_scope(
    records: &Records,
    path: &str,
    content: Option<&str>,
    citations: &[Value],
) -> Result<BTreeSet<String>> {
    let mut seeds = BTreeSet::from([path.to_owned()]);
    let mut scoped = BTreeSet::new();
    if let Some(text) = content {
        let mut candidate = records::parse_document(path, text)?;
        if crate::traceability::declares_scope(&candidate) {
            scoped = crate::claims::scoped_sources(&records.workspace, path, &candidate.metadata);
            // Strip only evidence projections from the temporary impact graph.
            // A parent, item, AC or other explicit edge to the same path survives.
            for key in ["evidence_paths", "sources"] {
                if let Some(rows) = candidate.metadata[key].as_array_mut() {
                    rows.retain(|row| {
                        !row.as_str()
                            .or_else(|| row["resource"].as_str())
                            .is_some_and(|p| scoped.contains(p))
                    });
                }
            }
        }
        seeds.extend(crate::validation::scope_dependencies(records, &candidate)?);
        if let Some(id) = &candidate.id
            && records
                .active
                .iter()
                .chain(records.invalid.iter().map(|(d, _)| d))
                .any(|d| d.id.as_ref() == Some(id))
        {
            seeds.insert(records.by_id(id)?.path.clone());
        }
    }
    seeds.extend(
        citations
            .iter()
            .filter_map(|c| c["path"].as_str())
            .filter(|p| !scoped.contains(*p))
            .map(str::to_owned),
    );
    dependency_closure(records, seeds)
}

pub(crate) fn dependency_closure(
    records: &Records,
    seeds: BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    let mut pending: Vec<_> = seeds.into_iter().collect();
    let mut visited = BTreeSet::new();
    while let Some(path) = pending.pop() {
        let path = records.scope_path(&path)?;
        if !visited.insert(path.clone()) {
            continue;
        }
        records.require_usable(&path)?;
        if let Some(d) = records.active.iter().find(|d| d.path == path) {
            if let Some(id) = &d.id {
                records.by_id(id)?;
            }
            pending.extend(crate::validation::scope_dependencies(records, d)?);
        }
    }
    Ok(visited)
}

pub(crate) fn saved_design_clear(
    records: &Records,
    packet: &crate::grounding::Packet,
    before: Option<&str>,
) -> Result<bool> {
    if execution::kind(&packet.path).is_none() {
        return Ok(blockers_in(records, &packet.path, None, &[])?.is_empty());
    }
    let citations = packet
        .pins()
        .map(|(path, sha)| json!({"path":path,"sha256":sha}))
        .collect::<Vec<_>>();
    Ok(blockers_at(
        records,
        &packet.path,
        Some(&packet.candidate),
        &citations,
        execution::Target::BeforeSave(before),
    )?
    .is_empty())
}

pub(crate) fn blockers_in(
    records: &Records,
    path: &str,
    content: Option<&str>,
    citations: &[Value],
) -> Result<Vec<Blocker>> {
    blockers_at(records, path, content, citations, execution::Target::Live)
}

// A sibling REQ question may reach the owner through satisfies. Only
// exclude it for a case whose old and proposed criteria both prove separation.
fn independent_case(
    r: &Records,
    q: &Document,
    path: &str,
    text: &str,
    citations: &[Value],
) -> Result<bool> {
    if q.metadata["workflow_status"] != "open"
        || q.metadata["blocking_scope"] != "records"
        || q.metadata.get("answer_path").is_some()
    {
        return Ok(false);
    }
    let Some(CaseReachability { siblings, seen }) = case_reachability(r, path, text, citations)?
    else {
        return Ok(false);
    };
    let roots = VerifiedDecisionContext::resolve(r, q)?.direct;
    Ok(!roots.is_empty()
        && roots.is_subset(&siblings)
        && roots.is_disjoint(&seen)
        && !seen.contains(&q.path))
}

struct CaseReachability {
    siblings: BTreeSet<String>,
    seen: BTreeSet<String>,
}

/// Keep direct citations and all alternate routes to an unselected sibling.
fn case_reachability(
    r: &Records,
    path: &str,
    text: &str,
    citations: &[Value],
) -> Result<Option<CaseReachability>> {
    let tc = records::parse_document(path, text)?;
    let mut excluded = crate::traceability::excluded_edges(r, &tc)?;
    if let Some(old) = r.active.iter().find(|d| d.path == path) {
        let prior = crate::traceability::excluded_edges(r, old)?;
        for (owner, targets) in &mut excluded {
            targets.retain(|p| prior.get(owner).is_some_and(|paths| paths.contains(p)));
        }
    }
    let siblings = excluded
        .values()
        .flatten()
        .cloned()
        .collect::<BTreeSet<_>>();
    if siblings.is_empty() {
        return Ok(None);
    }
    let mut direct = crate::validation::scope_dependencies(r, &tc)?;
    direct.extend(
        citations
            .iter()
            .filter_map(|c| c["path"].as_str().map(str::to_owned)),
    );
    // Suppress only the owner's unselected satisfies edges. A second
    // dependency reaching that same REQ still blocks the candidate.
    if let Some(old) = r.active.iter().find(|d| d.path == path) {
        direct.extend(crate::validation::scope_dependencies(r, old)?);
    }
    let mut seen = BTreeSet::new();
    while let Some(p) = direct.pop_first() {
        if !seen.insert(p.clone()) {
            continue;
        }
        if let Some(doc) = r.active.iter().find(|d| d.path == p) {
            let mut edges = crate::validation::scope_dependencies(r, doc)?;
            if let Some(omitted) = excluded.get(&p) {
                edges.retain(|target| !omitted.contains(target));
            }
            direct.extend(edges);
        }
    }
    Ok(Some(CaseReachability { siblings, seen }))
}

fn blockers_at(
    records: &Records,
    path: &str,
    content: Option<&str>,
    citations: &[Value],
    version: execution::Target<'_>,
) -> Result<Vec<Blocker>> {
    let questions: Vec<_> = records
        .active
        .iter()
        .filter(|d| d.kind == "question" && d.metadata.get("clarification_schema").is_some())
        .collect();
    if questions.is_empty() {
        return Ok(vec![]);
    }
    let targets = candidate_scope(records, path, content, citations);
    let mut found = vec![];
    for q in questions {
        // A path-only preflight has no proposed dependency graph. Preserve
        // its conservative diagnostic on broken resolutions.
        let result = match (&targets, content) {
            (Ok(paths), Some(_)) => affected_for_work(records, q, paths),
            _ => effective_affected(records, q),
        };
        let reason = match result {
            Err(e) => Some(format!("Question contract unavailable: {e:#}")),
            Ok(paths) if paths.is_empty() => None,
            Ok(paths) if paths.contains_key("*") => paths.get("*").cloned(),
            Ok(paths) => match &targets {
                Err(error) => Some(format!("Cannot establish independence: {error:#}")),
                Ok(targets) => {
                    let hit = targets
                        .iter()
                        .find_map(|p| paths.get(p).map(|r| format!("{p}: {r}")));
                    if hit.is_some()
                        && let Some(text) = content
                        && independent_case(records, q, path, text, citations).unwrap_or(false)
                    {
                        continue;
                    }
                    if hit.is_some()
                        && let Some(text) = content
                        && execution::permits_at(
                            &records.workspace,
                            q,
                            path,
                            text,
                            citations,
                            version,
                        )?
                    {
                        continue;
                    }
                    hit
                }
            },
        };
        if let Some(reason) = reason {
            found.push(Blocker {
                id: q.id.clone().unwrap(),
                path: q.path.clone(),
                reason,
            });
        }
    }
    Ok(found)
}
/// Determine whether the only intersections are explicit open questions on this
/// exact draft. Project, inherited, invalid and ambiguous scopes stay blocked.
// A joint decision round can cover the existing BRD and its discussion plan.
// Only explicit record IDs count here, never a transitive hit or a title.
fn joint_scope(records: &Records, q: &Document, brd: &str, plan: &str) -> Result<bool> {
    if q.metadata["blocking_scope"] != "records" || !list(&q.metadata, "affected_paths")?.is_empty()
    {
        return Ok(false);
    }
    let ids = list(&q.metadata, "affected_ids")?;
    let paths = ids
        .iter()
        .map(|id| Ok(records.by_id(id)?.path.clone()))
        .collect::<Result<BTreeSet<_>>>()?;
    Ok(paths == BTreeSet::from([brd.to_owned(), plan.to_owned()]))
}

/// Live facts for a pinned Question, rechecked on review and confirmation.
pub(crate) trait PlanQuestions {
    fn ordinary_chat(&self) -> bool {
        false
    }
    fn unanswered(&self, question: &Document) -> bool;
    fn held_remainder(&self, path: &str) -> Option<String>;
    fn split_targets(
        &self,
        records: &Records,
        question: &Document,
        citations: &[Value],
    ) -> Result<Option<BTreeSet<String>>>;
}

pub(crate) enum Discussion<'a> {
    Independent(&'a dyn PlanQuestions),
    Existing(&'a str, &'a str),
    First(&'a crate::runtime::FirstDiscussion),
}

/// A legacy singular path can identify one anchor, never grant scope.
/// The complete set is always recomputed from the Question and its graph.
pub(crate) fn matches_pending_roots(row: &Value, roots: &BTreeSet<String>) -> bool {
    match (row.get("affected_path"), row.get("affected_paths")) {
        (Some(Value::String(anchor)), None) => roots.contains(anchor),
        (None, Some(paths)) => roots.len() > 1 && paths == &json!(roots),
        _ => false,
    }
}

pub(crate) struct ProvisionalScope {
    pub impact_only: BTreeMap<String, Value>,
    pub roots: BTreeMap<String, BTreeSet<String>>,
    pub questions: Vec<(String, String, String)>,
    // A publication may contain several decisions. Bind eligibility to the
    // exact pinned Question, not just its shared conclusion asset.
    pub advisory_pins: BTreeMap<String, String>,
}

pub(crate) fn provisional_questions(
    w: &Workspace,
    path: &str,
    affected_path: &str,
    parents: &[Document],
    discussion: Discussion<'_>,
    content: &str,
    citations: &[Value],
) -> Result<ProvisionalScope> {
    let records = Records::for_edit(w)?;
    let targets = candidate_scope(&records, path, Some(content), citations)?;
    let case = case_reachability(&records, path, content, citations)?;
    let meta = records::parse_document(path, content)?.metadata;
    let mut questions = Vec::new();
    let mut impact_only = BTreeMap::new();
    let mut advisory_pins = BTreeMap::new();
    let lineage: BTreeSet<_> = parents.iter().map(|d| d.path.as_str()).collect();
    let mut roots = BTreeMap::new();
    for q in records
        .active
        .iter()
        .filter(|q| q.kind == "question" && q.metadata.get("clarification_schema").is_some())
    {
        let affected = affected_for_work(&records, q, &targets)?;
        ensure!(
            !affected.contains_key("*"),
            "Project clarification still blocks this draft"
        );
        let intersections: Vec<_> = targets
            .iter()
            .filter(|p| affected.contains_key(*p))
            .collect();
        if intersections.is_empty()
            || independent_case(&records, q, path, content, citations)?
            || execution::permits(w, q, path, content, citations)?
        {
            continue;
        }
        let advisory = crate::draft_lifecycle::conditional_plan(&meta, path)
            == Some(crate::draft_lifecycle::ConditionalPlan::Proposal);
        if let Discussion::Independent(session) = discussion
            && session.ordinary_chat()
            && !advisory
        {
            let context = VerifiedDecisionContext::resolve(&records, q)?;
            ensure!(
                // An existing draft can itself be a recorded descendant. The
                // declared root and inherited pins are checked below in either case.
                intersections.iter().all(|p| p.as_str() == path
                    || lineage.contains(p.as_str())
                    || case
                        .as_ref()
                        .is_some_and(|c| c.siblings.contains(*p) && !c.seen.contains(*p))),
                "Unresolved dependency outside the draft lineage: {}",
                q.path
            );
            let kind = records::string(&meta, "type")?;
            let inherited = context.inherited_roots(&records, &kind, parents)?;
            // A later impact list is not a retroactive edit to a pinned ancestor.
            // Keep explicit, existing and split holds in the normal admission path.
            if inherited.is_empty()
                && crate::grounding::design_parent(&kind).is_some()
                && parents.iter().any(|p| context.direct.contains(&p.path))
                && !records
                    .active
                    .iter()
                    .any(|d| d.path == path && context.registered(d))
                && !citations.iter().any(|pin| pin["path"] == q.path)
                && context.unpublished_scope(&records)
            {
                impact_only.insert(q.path.clone(), json!({"title":q.title,"sha256":q.hash}));
                continue;
            }
            let paths = context
                .roots(path, inherited)
                .with_context(|| format!("Unresolved dependency blocks this draft: {}", q.path))?;
            context.admit(&records, session, &paths, citations)?;
            if crate::draft_lifecycle::discussion(&meta, path) {
                for root in &paths {
                    advisory_pins.extend(context.published_basis(&records, root, citations)?);
                }
            }
            roots.insert(records::string(&q.metadata, "id")?, paths);
        } else if advisory {
            let pins = |d: &Document| {
                citations
                    .iter()
                    .any(|c| c["path"] == d.path && c["sha256"] == d.hash)
            };
            ensure!(
                questions.is_empty() && intersections.iter().all(|p| p.as_str() == path),
                "Only the proposal itself may intersect this pinned open scope"
            );
            advisory_pins.extend(proposal_basis(&records, q, path, pins)?);
        } else if let Discussion::First(pair) = discussion {
            let pinned = |path: &str, digest: &str| {
                citations
                    .iter()
                    .any(|c| c["path"] == path && c["sha256"] == digest)
            };
            advisory_pins.extend(
                pair.published
                    .iter()
                    .filter(|(p, h)| pinned(p, h))
                    .map(|(p, h)| (p.clone(), h.clone())),
            );
            ensure!(
                pair.held.get(&q.path) == Some(&q.hash)
                    && pinned(&q.path, &q.hash)
                    && intersections
                        .iter()
                        .all(|p| p.as_str() == pair.brd || p.as_str() == pair.plan)
                    && !advisory_pins.is_empty(),
                "Pin the deferred Questions and published decision for exactly this draft pair. Other dependencies remain blocked."
            );
        } else if crate::grounding::standalone_discussion(&meta, path) {
            let only_parent = |d: &Document| {
                active_roots(&records, &d.metadata)
                    .is_ok_and(|roots| roots.len() == 1 && roots.contains(affected_path))
            };
            let pinned = |d: &Document| {
                citations
                    .iter()
                    .any(|c| c["path"] == d.path && c["sha256"] == d.hash)
            };
            ensure!(
                q.metadata["workflow_status"] == "open"
                    && only_parent(q)
                    && pinned(q)
                    && intersections.iter().all(|p| p.as_str() == affected_path),
                "Pin the open BRD decision; other dependencies remain blocked"
            );
            let session = records::string(&q.metadata, "session_id")?;
            let mut found = false;
            for d in records.active.iter().filter(|d| {
                d.kind == "question"
                    && d.metadata["session_id"] == session
                    && d.metadata["workflow_status"] == "resolved"
                    && pinned(d)
                    && only_parent(d)
            }) {
                if cleared(&records, d)
                    && crate::runtime::Session::verify_published_source(w, &records, d).is_ok()
                {
                    advisory_pins.insert(d.path.clone(), d.hash.clone());
                    found = true;
                }
            }
            if !found {
                // No published premise exists. Never use this route to omit a
                // sibling, reclassify a staged answer or spend a deferral.
                ensure!(
                    matches!(discussion,Discussion::Independent(s) if s.unanswered(q))
                        && !records.active.iter().any(|d| d.kind == "question"
                            && d.metadata["session_id"] == session
                            && d.metadata["workflow_status"] == "resolved"
                            && only_parent(d)),
                    "Pin a published decision on this same BRD"
                );
            }
        } else if let Discussion::Existing(brd, plan) = discussion {
            ensure!(
                q.metadata["workflow_status"] == "open"
                    && joint_scope(&records, q, brd, plan)?
                    && intersections
                        .iter()
                        .all(|p| p.as_str() == brd || p.as_str() == plan)
                    && citations
                        .iter()
                        .any(|c| c["path"] == q.path && c["sha256"] == q.hash),
                "Pin each open decision on exactly this BRD and plan. Other dependencies remain blocked."
            );
            let session = records::string(&q.metadata, "session_id")?;
            ensure!(
                records.active.iter().any(|r| r.kind == "question"
                    && r.metadata["session_id"] == session
                    && r.metadata["workflow_status"] == "resolved"
                    && joint_scope(&records, r, brd, plan).unwrap_or(false)
                    && citations
                        .iter()
                        .any(|c| c["path"] == r.path && c["sha256"] == r.hash)
                    && cleared(&records, r)
                    && crate::runtime::Session::verify_published_source(w, &records, r).is_ok()),
                "Pin the verified published sibling decision for this exact pair"
            );
        } else if let Discussion::Independent(state) = discussion {
            // A split retains the whole published impact set. Admit one direct
            // member at a time, never a descendant merely reached by the graph.
            let direct = if let Some(targets) = state.split_targets(&records, q, citations)? {
                targets.contains(affected_path)
            } else {
                list(&q.metadata, "affected_paths")? == [affected_path]
                    && list(&q.metadata, "affected_ids")?.is_empty()
            };
            ensure!(
                intersections.iter().any(|p| p.as_str() == affected_path)
                    && intersections
                        .iter()
                        .all(|p| p.as_str() == affected_path || lineage.contains(p.as_str()))
                    && q.metadata["workflow_status"] == "open"
                    && q.metadata["blocking_scope"] == "records"
                    && direct,
                "Unresolved dependency blocks this draft: {}",
                q.path
            );
        }
        let id = q.id.as_deref().context("Question has no ID")?;
        ensure!(
            q.path == format!("07_Decisions/{id}.md") && records.by_id(id)?.path == q.path,
            "Question identity mismatch"
        );
        questions.push((
            id.to_owned(),
            q.title.clone(),
            workspace::hash(w.read(&q.path)?.as_bytes()),
        ));
    }
    questions.sort();
    Ok(ProvisionalScope {
        impact_only,
        roots,
        questions,
        advisory_pins,
    })
}

pub fn ensure_draft(w: &Workspace, path: &str, content: &str, citations: &[Value]) -> Result<()> {
    let blocked = blockers(w, path, Some(content), citations)?;
    ensure!(
        blocked.is_empty(),
        "Unresolved clarification blocks this draft: {}",
        blocked
            .iter()
            .map(|b| format!("{} ({}): {}", b.id, b.path, b.reason))
            .collect::<Vec<_>>()
            .join("; ")
    );
    Ok(())
}
pub fn check(records: &Records, d: &Document) -> Result<()> {
    affected(records, d).map(|_| ())
}
pub fn has_open(w: &Workspace) -> Result<bool> {
    let r = Records::load(w)?;
    for d in r
        .active
        .iter()
        .filter(|d| d.kind == "question" && d.metadata.get("clarification_schema").is_some())
    {
        if !effective_affected(&r, d)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Direct scope includes declared future paths. Only a current, unique record
/// can resolve an ID. Dependency scope can block work but never grants adoption.
pub(crate) struct VerifiedDecisionContext<'a> {
    pub question: &'a Document,
    pub direct: BTreeSet<String>,
    dependencies: BTreeSet<String>,
}
impl<'a> VerifiedDecisionContext<'a> {
    pub fn resolve(records: &Records, question: &'a Document) -> Result<Self> {
        let meta = &question.metadata;
        scope(records, meta)?;
        ensure!(
            question.kind == "question"
                && records
                    .by_id(question.id.as_deref().context("Missing Question ID")?)?
                    .path
                    == question.path,
            "Invalid Question identity"
        );
        let mut direct = BTreeSet::new();
        if meta["blocking_scope"] == "project" {
            direct.insert("*".into());
        }
        for id in list(meta, "affected_ids")? {
            direct.insert(records.by_id(&id)?.path.clone());
        }
        for path in list(meta, "affected_paths")? {
            direct.insert(records.scope_path(&path)?);
        }
        let dependencies = if direct.contains("*") {
            BTreeSet::new()
        } else {
            dependency_closure(records, direct.clone())?
        };
        Ok(Self {
            question,
            direct,
            dependencies,
        })
    }
    // Parents run from the immediate dependency to the design root. Only
    // the segment descended from a declared target inherits this Question.
    pub(crate) fn pending_roots(
        &self,
        records: &Records,
        target: &Document,
        parents: &[Document],
    ) -> Result<Option<BTreeSet<String>>> {
        Ok(self.roots(
            &target.path,
            self.inherited_roots(records, &target.kind, parents)?,
        ))
    }
    fn roots(&self, path: &str, mut inherited: BTreeSet<String>) -> Option<BTreeSet<String>> {
        if inherited.is_empty() && self.direct.contains(path) {
            inherited.insert(path.into());
        }
        (!inherited.is_empty()).then_some(inherited)
    }
    // Impact is a property of the current public ledger. Private answers
    // and deferrals neither create a dependency nor clear one. Any split,
    // including a damaged sibling, still requires normal admission.
    fn unpublished_scope(&self, records: &Records) -> bool {
        let q = self.question;
        let m = &q.metadata;
        m["workflow_status"] == "open"
            && m["blocking_scope"] == "records"
            && m.get("answer_path").is_none()
            && m["previous_answers"].is_null()
            && m["partial_of"].is_null()
            && !records
                .active
                .iter()
                .any(|d| d.kind == "question" && d.metadata["partial_of"]["path"] == q.path)
    }
    fn registered(&self, d: &Document) -> bool {
        let q = self.question;
        let m = &d.metadata;
        crate::traceability::recorded_paths(m).any(|p| p == q.path)
            || m["pending_decisions"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|row| row["id"] == q.metadata["id"])
            || m["evidence_ranges"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|pin| pin["path"] == q.path)
    }
    fn inherited_roots(
        &self,
        records: &Records,
        kind: &str,
        parents: &[Document],
    ) -> Result<BTreeSet<String>> {
        let q = self.question;
        let mut merged = BTreeSet::new();
        for (d, roots) in crate::claims::lineage::pending_branches(records, parents, |d| {
            // Design edges select requirements or ACs. Joint discussions
            // instead pin the whole parent ledger as a planning premise.
            self.direct.contains(&d.path)
                && (crate::grounding::design_parent(kind).is_none() || self.registered(d))
        })? {
            // A case selects a subset of the owner's requirements. Verify the
            // complete owner row but propagate only the selected branches.
            let owner_scope;
            let recorded = if d.kind == "pbi" {
                let upstream = crate::claims::lineage::recorded_design(records, d)?;
                owner_scope = self
                    .pending_roots(records, d, &upstream)?
                    .context("Missing acceptance owner scope")?;
                &owner_scope
            } else {
                &roots
            };
            let matching = d.metadata["pending_decisions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["id"] == q.metadata["id"])
                .collect::<Vec<_>>();
            let pins = d.metadata["sources"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|pin| pin["resource"] == q.path)
                .collect::<Vec<_>>();
            ensure!(
                matches!(matching.as_slice(), [row] if row["question_sha256"]==q.hash
                    && row["question"]==q.title && matches_pending_roots(row,recorded))
                    && matches!(pins.as_slice(),[pin] if pin["sha256"]==q.hash),
                "Each upstream design record must already record this exact pending decision: {} at {}",
                q.path,
                d.path
            );
            merged.extend(roots);
        }
        Ok(merged)
    }

    fn admit(
        &self,
        records: &Records,
        session: &dyn PlanQuestions,
        roots: &BTreeSet<String>,
        citations: &[Value],
    ) -> Result<()> {
        let q = self.question;
        ensure!(
            q.metadata["workflow_status"] == "open"
                && q.metadata["blocking_scope"] == "records"
                && !roots.is_empty()
                && roots.is_subset(&self.direct),
            "Unresolved dependency blocks this draft: {}",
            q.path
        );
        ensure!(
            citations
                .iter()
                .any(|c| c["path"] == q.path && c["sha256"] == q.hash),
            "Read and cite the current pending Question {}",
            q.path
        );
        match session.split_targets(records, q, citations)? {
            Some(targets) => ensure!(
                targets == self.direct,
                "Partial decision scope changed for {}",
                q.path
            ),
            None => ensure!(
                session.unanswered(q),
                "An explicit deferral or unresolved-only proposal for the current Question is required: {}",
                q.path
            ),
        }
        Ok(())
    }

    fn published_basis(
        &self,
        records: &'a Records,
        root: &str,
        citations: &[Value],
    ) -> Result<BTreeMap<String, String>> {
        let mut basis = BTreeMap::new();
        let mut relevant = false;
        for d in records.active.iter().filter(|d| {
            d.kind == "question"
                && d.metadata["session_id"] == self.question.metadata["session_id"]
                && d.metadata["workflow_status"] == "resolved"
        }) {
            if !Self::resolve(records, d)?.direct.contains(root) {
                continue;
            }
            relevant = true;
            if citations
                .iter()
                .any(|c| c["path"] == d.path && c["sha256"] == d.hash)
            {
                ensure!(cleared(records, d), "Stale published premise {}", d.path);
                crate::runtime::Session::verify_published_source(&records.workspace, records, d)?;
                basis.insert(d.path.clone(), d.hash.clone());
            }
        }
        ensure!(
            !relevant || !basis.is_empty(),
            "Pin a published decision on this same BRD"
        );
        Ok(basis)
    }
    // Check both directions. Sharing a glossary alone does not make
    // either record an upstream dependency of the other.
    pub fn intersects(&self, targets: &BTreeSet<String>, closure: &BTreeSet<String>) -> bool {
        self.direct.contains("*")
            || !self.direct.is_disjoint(closure)
            || !self.dependencies.is_disjoint(targets)
    }
}

pub(crate) fn proposal_basis(
    records: &Records,
    q: &Document,
    path: &str,
    pins: impl Fn(&Document) -> bool,
) -> Result<BTreeMap<String, String>> {
    let targets = list(&q.metadata, "affected_paths")?;
    let future = targets
        .iter()
        .find(|p| p.starts_with("05_Backlog/"))
        .context("Expected a scoped future work item")?;
    ensure!(
        pins(q)
            && q.metadata["workflow_status"] == "open"
            && q.metadata["blocking_scope"] == "records"
            && list(&q.metadata, "affected_ids")?.is_empty()
            && targets.len() == 2
            && targets.iter().any(|p| p == path)
            && !records.workspace.path(future)?.exists(),
        "Only the proposal itself may intersect this pinned open scope"
    );
    let session = records::string(&q.metadata, "session_id")?;
    let advisory_pins: BTreeMap<_, _> = records
        .active
        .iter()
        .filter(|r| {
            r.kind == "question"
                && pins(r)
                && r.metadata["session_id"] == session
                && r.metadata["workflow_status"] == "resolved"
                && list(&r.metadata, "affected_paths").is_ok_and(|paths| paths.contains(future))
                && cleared(records, r)
                && crate::runtime::Session::verify_published_source(&records.workspace, records, r)
                    .is_ok()
        })
        .map(|r| (r.path.clone(), r.hash.clone()))
        .collect();
    ensure!(
        !advisory_pins.is_empty(),
        "Pin the published decision for the same proposed work. This does not settle the open question."
    );
    Ok(advisory_pins)
}
