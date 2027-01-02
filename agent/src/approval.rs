//! Operator tool permissions. Grants authorize execution, never business approval.
use crate::{
    config::McpConfig,
    pm_command,
    provider::{Call, ToolSpec},
    workspace::{MAX_FILE, WriterLease, atomic_write, hash},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Once,
    Conversation,
    Always,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub tool: String,
    pub operation: String,
    pub binding_sha256: String,
}
impl Grant {
    pub fn pm(operation: &str, spec: &ToolSpec) -> Result<Self> {
        let permission = pm_command::find(operation)
            .and_then(|op| op.permission)
            .context("This PM operation does not require a reusable approval")?;
        Self::pm_revision(operation, spec, permission.revision)
    }

    fn pm_revision(operation: &str, spec: &ToolSpec, revision: u32) -> Result<Self> {
        let mut schema = spec.parameters.clone();
        let names = schema
            .pointer_mut("/properties/command/enum")
            .and_then(|value| value.as_array_mut())
            .context("Missing PM command enum")?;
        ensure!(
            spec.name == "pm" && names.iter().any(|name| name.as_str() == Some(operation)),
            "PM operation is absent from its tool contract"
        );
        // Only this operation and the wire format for its arguments belong to the grant.
        *names = vec![json!(operation)];
        let binding = json!({"version":2,"tool":"pm","operation":operation,"permission_revision":revision,"schema":schema});
        let digest = hash(&serde_json::to_vec(&binding)?);
        Ok(Self {
            tool: "pm".into(),
            operation: operation.into(),
            binding_sha256: compatible_pm_digest(digest),
        })
    }

    pub fn mcp(
        alias: &str,
        server: &str,
        tool: &str,
        config: &McpConfig,
        spec: &ToolSpec,
    ) -> Result<Self> {
        Ok(Self { tool:alias.into(), operation:format!("{server}/{tool}"), binding_sha256:hash(serde_json::to_vec(&json!({"version":1,"server":server,"tool":tool,"config":config,"schema":spec.parameters}))?.as_slice()) })
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            (self.tool == "pm" || self.tool.starts_with("mcp_"))
                && self.tool.len() <= 64
                && self
                    .tool
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                && !self.operation.is_empty()
                && self.binding_sha256.len() == 64
                && self.binding_sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid global tool approval"
        );
        Ok(())
    }
}
// Saved conversation, pending and global grants compare binding hashes by equality.
// These four released contracts retain their original on-disk identity. A different
// argument schema or permission revision produces a new digest and cannot match.
fn compatible_pm_digest(digest: String) -> String {
    match digest.as_str() {
        // settings
        "e18ea1e38d49b57fc9e0a842aaeef5ed8609491b28d908fde5936a140c69ba55" => {
            "4553f0f314af45d2fd630076e2d91da3a7dec5bd7bf32662cb5b926f6af4cbc2".into()
        }
        // ingest
        "047774f2749ac2ea574bc6857aa83c080663833db1de61deacbde11352fc29ec" => {
            "01f9cc98dfbc330aa16c9f0d2eae21326c2f64bb81da992bdf8e49cbf0100a71".into()
        }
        // repo-add
        "bb3c910c2c6d3fd2e411d7abb0fcd719aa53fcdecf79f277b4438615629382a5" => {
            "86f05d159e82e8526e33ba69dce86fb62f11f40844e2b3e8d4f3ba3524db5128".into()
        }
        // okf-export
        "e5e7c4a445511e73a34d39668ba441385f643fbf7646b89375385bfb46fb099d" => {
            "e3811319139cdcd72f49bccfdecac4119fcc0822024022f32adbb9e44289cf86".into()
        }
        _ => digest,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    pub decision: Decision,
    pub grant: Option<Grant>,
    pub at: String,
}

/// Denial needs only local saved state; no provider configuration or MCP connection.
pub fn deny(
    workspace: &crate::workspace::Workspace,
    store: &crate::store::Store,
    session: &mut crate::runtime::Session,
    expected: &Call,
) -> Result<()> {
    use crate::runtime::Status;
    ensure!(
        matches!(
            session.status,
            Status::WaitingApproval | Status::WaitingDraftReview
        ) && session.pending.first() == Some(expected),
        "Pending tool changed; review the current approval request"
    );
    session.clear_interaction(true);
    for (index, call) in std::mem::take(&mut session.pending).into_iter().enumerate() {
        let result = if session.is_chat() {
            json!({"status":"denied"})
        } else if index == 0 {
            json!({"status":"denied_by_user","instruction":include_str!("../resources/prompts/task/denied.md")})
        } else {
            json!({"status":"cancelled_by_user","instruction":include_str!("../resources/prompts/task/cancelled.md")})
        };
        append_pending_output(session, &call, &result.to_string());
    }
    session.status = Status::Cancelled;
    session.pending_approval = None;
    session.draft_preview = None;
    session.error = None;
    session.approval_decisions.push(Record {
        call_id: expected.id.clone(),
        execution_id: expected.execution_id.clone(),
        decision: Decision::Deny,
        grant: None,
        at: chrono::Utc::now().to_rfc3339(),
    });
    save_pending_stop(
        workspace,
        store,
        session,
        &format!(
            "## Tool approval denied\n\nThe user denied tool {} (call {}). The response stopped without dispatching this call or requesting another model response. Remaining pending calls were cancelled. Exact history remains in the private session database.\n",
            expected.name, expected.id
        ),
    )
}

/// CLI recovery holds the exclusive writer lock from load through discard.
pub fn discard_reopened(
    workspace: &crate::workspace::Workspace,
    lock: &crate::workspace::WorkspaceLock,
    store: &crate::store::Store,
    id: &str,
) -> Result<crate::runtime::Session> {
    lock.verify(workspace)?;
    discard_idle_session(workspace, store, id)
}

// The TUI holds the writer lock for its lifetime and checks that its worker
// has stopped. Reload under that lock, never reclassify a live Session.
pub(crate) fn discard_idle_session(
    workspace: &crate::workspace::Workspace,
    store: &crate::store::Store,
    id: &str,
) -> Result<crate::runtime::Session> {
    let mut saved: crate::runtime::Session = store.load(id)?;
    saved.inspect_interruption(store)?;
    let interrupted = saved.interrupted_decision_draft();
    discard_queue(workspace, store, &mut saved, interrupted)?;
    Ok(saved)
}

/// Close an obsolete queue locally while preserving any actual tool results.
pub fn discard_pending(
    workspace: &crate::workspace::Workspace,
    store: &crate::store::Store,
    session: &mut crate::runtime::Session,
) -> Result<()> {
    discard_queue(workspace, store, session, false)
}

fn discard_queue(
    workspace: &crate::workspace::Workspace,
    store: &crate::store::Store,
    session: &mut crate::runtime::Session,
    interrupted_decision: bool,
) -> Result<()> {
    use crate::runtime::Status;
    crate::runtime::protect_question_intent(store, session)?;
    let call = session
        .pending
        .first()
        .context("No pending tools to discard")?;
    if let Some(expected) = &session.discard_after_reconcile {
        ensure!(
            session.status == Status::NeedsReconciliation && expected == call.local_id(),
            "Pending tool changed since discard was requested"
        );
        return Ok(());
    }
    ensure!(
        matches!(
            session.status,
            Status::Ready
                | Status::WaitingApproval
                | Status::WaitingDraftReview
                | Status::NeedsReconciliation
                | Status::Failed
                | Status::Cancelled
                | Status::LimitReached
        ) || interrupted_decision,
        "Stop the active turn before discarding pending tools"
    );
    let saved = session
        .pending
        .iter()
        .map(|call| store.call_result_for(&session.id, call))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        session.status != Status::NeedsReconciliation || saved[0].is_some(),
        "Missing interrupted tool receipt"
    );
    // Dispatch is serial. An interrupted head must have an undispatched tail.
    let interrupted = saved[0]
        .as_ref()
        .is_some_and(|(state, _)| state == "started");
    ensure!(
        if interrupted {
            saved[1..].iter().all(Option::is_none)
        } else {
            saved.iter().flatten().all(|(state, result)| {
                matches!(state.as_str(), "completed" | "reconciled") && result.is_some()
            })
        },
        "Pending tool ledger is out of order; inspect the saved calls before continuing"
    );
    session.pending_approval = None;
    session.draft_preview = None;
    session.error = None;
    let record = if interrupted {
        session.discard_after_reconcile = Some(call.local_id().to_owned());
        session.status = Status::NeedsReconciliation;
        "## Pending tool recovery\n\nThe discard request is saved. Record the interrupted tool's actual outcome to close the remaining calls.\n"
    } else {
        session.clear_interaction(false);
        for (call, entry) in std::mem::take(&mut session.pending).into_iter().zip(saved) {
            let output = entry.and_then(|(_, result)| result);
            append_pending_output(
                session,
                &call,
                output.as_deref().unwrap_or(DISCARDED_OUTPUT),
            );
        }
        session.status = Status::Cancelled;
        "## Pending tools discarded\n\nThe user discarded undispatched calls and previews. Saved tool results remain in the private session database and Chat history. Continue the session to plan again under current guidance.\n"
    };
    save_pending_stop(workspace, store, session, record)
}

const DISCARDED_OUTPUT: &str = concat!(
    r#"{"status":"discarded_before_dispatch","instruction":""#,
    include_str!("../resources/prompts/task/discarded.md"),
    r#""}"#
);

pub(crate) fn observed_tool_outcome(session_id: &str, observed_result: &str) -> Result<String> {
    ensure!(
        !observed_result.trim().is_empty(),
        "Provide the actual observed outcome; the call will not be repeated"
    );
    Ok(json!({
        "status": "reconciled_by_user",
        "observed_result": observed_result,
        "source": format!("local-user/session/{session_id}"),
        "at": chrono::Utc::now().to_rfc3339(),
    })
    .to_string())
}

/// Record the operator's observation and close the saved discard request without resuming Chat.
pub fn reconcile_before_discard(
    workspace: &crate::workspace::Workspace,
    store: &crate::store::Store,
    session: &mut crate::runtime::Session,
    observed_result: &str,
) -> Result<()> {
    use crate::runtime::Status;
    crate::runtime::protect_question_intent(store, session)?;
    let [call, tail @ ..] = session.pending.as_slice() else {
        anyhow::bail!("No pending tool to reconcile");
    };
    ensure!(
        session.status == Status::NeedsReconciliation
            && session.discard_after_reconcile.as_deref() == Some(call.local_id()),
        "No saved discard awaiting this tool's reconciliation"
    );
    ensure!(
        store
            .call_result_for(&session.id, call)?
            .is_some_and(|(state, _)| state == "started"),
        "Missing started tool receipt"
    );
    let result = observed_tool_outcome(&session.id, observed_result)?;
    for queued in tail {
        ensure!(
            store.call_result_for(&session.id, queued)?.is_none(),
            "The remaining tool queue contains a saved receipt; inspect it before continuing"
        );
    }
    let mut next = session.clone();
    // Complete the protocol exchange in call order without dispatching anything.
    append_pending_output(&mut next, call, &result);
    for queued in tail {
        append_pending_output(&mut next, queued, DISCARDED_OUTPUT);
    }
    next.pending.clear();
    next.pending_approval = None;
    next.draft_preview = None;
    next.discard_after_reconcile = None;
    next.error = None;
    next.status = Status::Cancelled;
    store.finish_call_with_session(&session.id, call.local_id(), "reconciled", &result, &next)?;
    *session = next;
    write_pending_stop(
        workspace,
        store,
        session,
        "## Pending tools discarded\n\nThe interrupted tool's observed outcome was recorded. The remaining calls were discarded before dispatch. Continue the session explicitly to plan again.\n",
    )
}

pub(crate) fn append_pending_output(
    session: &mut crate::runtime::Session,
    call: &Call,
    result: &str,
) {
    let item = crate::provider::replay::tool_result(
        &session.history,
        &crate::config::Protocol::ChatCompletions,
        &call.id,
        result,
    );
    session.history.push(item);
}

fn save_pending_stop(
    workspace: &crate::workspace::Workspace,
    store: &crate::store::Store,
    session: &crate::runtime::Session,
    record: &str,
) -> Result<()> {
    store.save(&session.id, session)?;
    write_pending_stop(workspace, store, session, record)
}

fn write_pending_stop(
    workspace: &crate::workspace::Workspace,
    store: &crate::store::Store,
    session: &crate::runtime::Session,
    record: &str,
) -> Result<()> {
    use crate::workspace::{note, parse_note};
    if !session.needs_project_run(workspace, store)? {
        return Ok(());
    }
    let path = workspace.path(&session.run_path())?;
    let (mut meta, mut body) = if path.exists() {
        parse_note(&fs::read_to_string(&path)?)?
    } else {
        (
            json!({"type":"agent_run","title":"PM Agent execution record","language":"en","id":format!("RUN-{}",session.id),"stage":session.stage}),
            format!("# PM Agent execution record\n\n- Session: {}\n", session.id),
        )
    };
    meta["workflow_status"] = json!(session.status.run_workflow_status());
    body.push_str("\n\n");
    body.push_str(record);
    atomic_write(&path, note(meta, &body)?.as_bytes())
}

pub fn scope(call: &Call) -> String {
    let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
    if call.name == "pm" {
        format!("pm {}", args["command"].as_str().unwrap_or("operation"))
    } else {
        call.name.clone()
    }
}
pub fn reason(call: &Call) -> &'static str {
    if call.name.starts_with("mcp_") {
        return "This external MCP tool requires your permission to run.";
    }
    let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
    args["command"]
        .as_str()
        .and_then(pm_command::find)
        .and_then(|op| op.permission)
        .map_or("This tool requires your permission to run.", |permission| {
            permission.reason
        })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default = "version")]
    version: u32,
    #[serde(default)]
    tool_approvals: Vec<Grant>,
}
fn version() -> u32 {
    1
}

/// Resolves the user file lazily: ordinary local operations need no home directory.
#[derive(Default)]
pub struct GlobalApprovals {
    path: Option<PathBuf>,
    disabled: bool,
}
impl GlobalApprovals {
    pub fn at(path: PathBuf) -> Self {
        Self {
            path: Some(path),
            disabled: false,
        }
    }
    pub fn disabled() -> Self {
        Self {
            path: None,
            disabled: true,
        }
    }
    pub fn path(&self) -> Result<PathBuf> {
        let path = if let Some(path) = &self.path {
            path.clone()
        } else if let Some(path) = std::env::var_os("PM_AGENT_GLOBAL_CONFIG") {
            PathBuf::from(path)
        } else {
            let base = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
                })
                .context(
                    "Set PM_AGENT_GLOBAL_CONFIG to an absolute file path for global approvals",
                )?;
            base.join("pm-agent/config.toml")
        };
        ensure!(
            path.is_absolute(),
            "Global approval configuration must use an absolute path"
        );
        Ok(path)
    }
    pub fn allows(&self, grant: &Grant) -> Result<bool> {
        if self.disabled {
            return Ok(false);
        }
        Ok(Self::read(&self.path()?)?.tool_approvals.contains(grant))
    }
    pub fn allow(&self, grant: &Grant) -> Result<()> {
        ensure!(
            !self.disabled,
            "Global approvals are disabled for isolated evaluations"
        );
        grant.validate()?;
        let path = self.path()?;
        let parent = path
            .parent()
            .context("Global configuration needs a parent directory")?;
        fs::create_dir_all(parent)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("toml.lock"))?;
        let _lease = WriterLease::acquire(lock)
            .context("Global settings are being updated; retry the approval")?;
        let mut settings = Self::read(&path)?;
        if !settings.tool_approvals.contains(grant) {
            settings.tool_approvals.push(grant.clone());
        }
        settings.version = version();
        atomic_write(&path, toml::to_string_pretty(&settings)?.as_bytes())
            .with_context(|| format!("Cannot save global tool approval: {}", path.display()))
    }
    fn read(path: &Path) -> Result<Settings> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Settings {
                    version: version(),
                    tool_approvals: vec![],
                });
            }
            Err(e) => {
                return Err(e).with_context(|| {
                    format!("Cannot read global approval settings: {}", path.display())
                });
            }
        };
        ensure!(
            bytes.len() as u64 <= MAX_FILE,
            "Global approval configuration exceeds the text limit"
        );
        let text = std::str::from_utf8(&bytes).context("Global approval settings must be UTF-8")?;
        let settings: Settings = toml::from_str(text).map_err(|_| {
            anyhow::anyhow!(
                "Invalid global approval settings: {}; configuration contents are omitted",
                path.display()
            )
        })?;
        ensure!(
            settings.version == version(),
            "Unsupported global approval configuration version"
        );
        for grant in &settings.tool_approvals {
            grant.validate()?;
        }
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn released_pm_grants_survive_an_unrelated_command_and_expire_on_scope_change() {
        // Reconstruct the schema and hash that the released binary wrote to disk.
        let released_schema = json!({
            "type":"object",
            "properties":{
                "command":{"type":"string","enum":[
                    "validate","coverage","plan","status","delivery","questions","materials",
                    "inspect","impact","fingerprint","settings","ingest","repo-add","sync",
                    "evidence","prepare","baseline","okf-export","okf-check"
                ]},
                "args":{"type":"array","items":{"type":"string"}}
            },
            "required":["command","args"],"additionalProperties":false
        });
        let dir = tempfile::tempdir().unwrap();
        let global = GlobalApprovals::at(dir.path().join("config.toml"));
        let mut current = crate::tools::specs()
            .into_iter()
            .find(|s| s.name == "pm")
            .unwrap();
        let commands = current.parameters["properties"]["command"]["enum"]
            .as_array_mut()
            .unwrap();
        for existing in released_schema["properties"]["command"]["enum"]
            .as_array()
            .unwrap()
        {
            assert!(
                commands.contains(existing),
                "Missing released operation {existing}"
            );
        }
        commands.insert(0, json!("example-read-only"));
        for operation in ["ingest", "settings", "repo-add", "okf-export"] {
            let old = Grant {
                tool: "pm".into(),
                operation: operation.into(),
                binding_sha256: hash(
                    &serde_json::to_vec(&json!({
                        "version":1, "tool":"pm", "operation":operation, "schema":released_schema
                    }))
                    .unwrap(),
                ),
            };
            global.allow(&old).unwrap();
            let grant = Grant::pm(operation, &current).unwrap();
            assert_eq!(grant, old);
            assert!(global.allows(&grant).unwrap());
        }

        let revised = Grant::pm_revision("ingest", &current, 2).unwrap();
        assert!(!global.allows(&revised).unwrap());
        current.parameters["properties"]["args"]["maxItems"] = json!(1);
        assert!(
            !global
                .allows(&Grant::pm("ingest", &current).unwrap())
                .unwrap()
        );

        current.parameters["properties"]["command"]["enum"] = json!(["status"]);
        assert!(Grant::pm("ingest", &current).is_err());
        assert!(Grant::pm("status", &current).is_err());
    }

    #[test]
    fn global_grants_preserve_existing_permissions_and_reject_changed_bindings_or_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let file = GlobalApprovals::at(path.clone());
        let spec = crate::tools::specs()
            .into_iter()
            .find(|s| s.name == "pm")
            .unwrap();
        let first = Grant::pm("settings", &spec).unwrap();
        let second = Grant::pm("ingest", &spec).unwrap();
        assert!(!file.allows(&first).unwrap());
        file.allow(&first).unwrap();
        file.allow(&second).unwrap();
        file.allow(&first).unwrap();
        let fresh = GlobalApprovals::at(path.clone());
        assert!(fresh.allows(&first).unwrap());
        assert!(fresh.allows(&second).unwrap());
        assert_eq!(
            GlobalApprovals::read(&path).unwrap().tool_approvals.len(),
            2
        );
        let mut changed = first.clone();
        changed.binding_sha256 = "0".repeat(64);
        assert!(!fresh.allows(&changed).unwrap());
        fs::write(&path, "secret = 'SYNTHETIC_SECRET'\n").unwrap();
        let error = format!("{:#}", fresh.allow(&first).unwrap_err());
        assert!(error.contains("Invalid global approval settings"));
        assert!(!error.contains("SYNTHETIC_SECRET"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "secret = 'SYNTHETIC_SECRET'\n"
        );
        fs::remove_file(&path).unwrap();
        fresh.allow(&first).unwrap();
        assert!(fresh.allows(&first).unwrap());
    }
    #[test]
    fn global_grants_cannot_be_saved_while_another_writer_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let file = GlobalApprovals::at(path.clone());
        let spec = crate::tools::specs()
            .into_iter()
            .find(|s| s.name == "pm")
            .unwrap();
        let grant = Grant::pm("settings", &spec).unwrap();

        let lock = fs::File::create(path.with_extension("toml.lock")).unwrap();
        lock.try_lock().unwrap();
        assert_eq!(
            file.allow(&grant).unwrap_err().to_string(),
            "Global settings are being updated; retry the approval"
        );
        assert!(!path.exists());

        lock.unlock().unwrap();
        file.allow(&grant).unwrap();
        assert!(file.allows(&grant).unwrap());
    }
    #[test]
    fn mcp_grants_change_with_server_or_schema_and_cannot_be_wildcards() {
        let mut spec = ToolSpec {
            name: "mcp_docs_search".into(),
            description: "Synthetic".into(),
            parameters: json!({"type":"object"}),
        };
        let first = McpConfig::Http {
            url: "https://example.test/mcp".into(),
            bearer_token_env: None,
            allowed_tools: None,
        };
        let second = McpConfig::Http {
            url: "https://other.test/mcp".into(),
            bearer_token_env: None,
            allowed_tools: None,
        };
        let grant = Grant::mcp("mcp_docs_search", "docs", "search", &first, &spec).unwrap();
        assert_ne!(
            grant,
            Grant::mcp("mcp_docs_search", "docs", "search", &second, &spec).unwrap()
        );
        spec.parameters = json!({"type":"object","required":["query"]});
        assert_ne!(
            grant,
            Grant::mcp("mcp_docs_search", "docs", "search", &first, &spec).unwrap()
        );
        let mut wildcard = grant.clone();
        wildcard.tool = "mcp_*".into();
        assert!(wildcard.validate().is_err());
    }
}
