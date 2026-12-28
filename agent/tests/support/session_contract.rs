//! Synthetic persisted input shared by the CLI, TUI and runtime compatibility tests.
use super::{
    config::{Config, Protocol, ProviderConfig},
    runtime::{Session, Status},
    store::Store,
    workspace::{Workspace, parse_note},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

pub fn fixture() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for entry in walkdir::WalkDir::new(root).into_iter().filter_entry(|e| {
        e.depth() == 0
            || !matches!(
                e.file_name().to_str().unwrap_or(""),
                ".git" | "agent" | "target" | ".pm-agent" | "__pycache__" | ".venv"
            )
    }) {
        let e = entry.unwrap();
        let rel = e.path().strip_prefix(root).unwrap();
        let dest = dir.path().join(rel);
        if e.file_type().is_dir() {
            std::fs::create_dir_all(dest).unwrap();
        } else if e.file_type().is_file() {
            std::fs::copy(e.path(), dest).unwrap();
        }
    }
    let workspace = Workspace::open(dir.path()).unwrap();
    (dir, workspace)
}

// Seed raw JSON rather than serializing a current Session. Older payloads omit
// the language, usage ledger, draft preview and other later optional fields.
pub fn seed_interrupted(store: &Store, fingerprint: &str) -> Session {
    let args = r#"{"command":"settings","args":["--document-language","zh-TW"]}"#;
    let payload = json!({
        "id":"legacy-interrupted", "stage":"workflow", "status":"running",
        "provider_fingerprint": fingerprint,
        "history":[{"role":"assistant","content":"","tool_calls":[{
            "id":"interrupted","type":"function","function":{"name":"pm","arguments":args}
        }]}],
        "pending":[{"id":"interrupted","name":"pm","arguments":args}],
        "questions":[], "last_output":"", "error":null
    });
    store.save("legacy-interrupted", &payload).unwrap();
    store
        .begin_call("legacy-interrupted", "interrupted", "pm", args)
        .unwrap();
    let saved: Session = store.load("legacy-interrupted").unwrap();
    assert_eq!(saved.status, Status::Running);
    assert!(saved.response_language.is_none() && saved.request_ledger.is_none());
    saved
}

pub fn seed_interrupted_with_queued_validation(store: &Store, fingerprint: &str) -> Session {
    let mut saved = seed_interrupted(store, fingerprint);
    let args = r#"{"command":"validate","args":[]}"#;
    saved.history[0]["tool_calls"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"queued-validation","type":"function","function":{"name":"pm","arguments":args}}));
    saved.pending.push(
        serde_json::from_value(json!({"id":"queued-validation","name":"pm","arguments":args}))
            .unwrap(),
    );
    saved.status = Status::NeedsReconciliation;
    store.save(&saved.id, &saved).unwrap();
    saved
}

pub fn assert_awaiting_reconciliation(w: &Workspace, store: &Store) {
    let saved: Session = store.load("legacy-interrupted").unwrap();
    assert_eq!(saved.status, Status::NeedsReconciliation);
    assert_eq!(saved.pending.len(), 1);
    assert_eq!(saved.pending[0].id, "interrupted");
    let calls = store.calls(&saved.id).unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].call_id, saved.pending[0].id);
    assert_eq!(calls[0].arguments, saved.pending[0].arguments);
    assert_eq!(calls[0].status, "started");
    assert!(calls[0].result.is_none());
    let raw: Value = store.load(&saved.id).unwrap();
    assert_eq!(raw["status"], "needs_reconciliation");
    let (frontmatter, _) = parse_note(&w.read(&saved.run_path()).unwrap()).unwrap();
    assert_eq!(frontmatter["workflow_status"], "needsreconciliation");
}

pub fn config(url: String, protocol: Protocol) -> Config {
    Config {
        provider: "fixture".into(),
        response_language: None,
        max_steps: 12,
        session_limits: Default::default(),
        mcp: BTreeMap::new(),
        providers: BTreeMap::from([(
            "fixture".into(),
            ProviderConfig {
                protocol,
                base_url: url,
                model: "fixture-model".into(),
                reasoning_effort: None,
                api_key_env: None,
                tools: true,
                request_usage: true,
                strict_grounding_review: true,
                require_review_tool: true,
                timeout_seconds: 5,
            },
        )]),
    }
}

pub async fn import_docx(w: &Workspace, evd: &str) -> (String, String, String) {
    use super::{tools, workspace::hash};
    use std::io::Write;
    let input = "01_Sources/Assets/input.docx";
    let mut zip = zip::ZipWriter::new(std::fs::File::create(w.path(input).unwrap()).unwrap());
    zip.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(b"<root><t>Keep the booking number.</t></root>")
        .unwrap();
    zip.finish().unwrap();
    let raw = std::fs::read(w.path(input).unwrap()).unwrap();
    let sha = hash(&raw);
    let id = format!("SRC-{}", &sha[..16]);
    let asset = format!("01_Sources/Assets/{sha}.docx");
    let extraction = format!("01_Sources/Extracted/{id}.md");
    let ingest = tools::run_pm(w, "ingest", &[input.into()]).await.unwrap();
    assert_eq!(ingest["successful"], true, "{ingest}");
    let args = [
        "--id",
        evd,
        "--source",
        &id,
        "--claim",
        "Keep the booking number.",
        "--locator",
        "document-body",
    ]
    .map(String::from);
    let created = tools::run_pm(w, "evidence", &args).await.unwrap();
    assert_eq!(created["successful"], true, "{created}");
    (asset, sha, extraction)
}
