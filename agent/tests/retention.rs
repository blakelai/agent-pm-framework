//! Exercise operator retention through the same binary used with a working Vault.
use pm_agent::{
    backup,
    store::Store,
    workspace::{Workspace, hash, note},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const DB: &str = ".pm-agent/runtime.sqlite3";
fn put(root: &Path, path: &str, data: &[u8]) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for file in ["Project", "Settings"] {
        put(
            dir.path(),
            &format!("00_Governance/{file}.md"),
            note(
                json!({"type":"Reference","title":file}),
                "# Synthetic procurement pilot",
            )
            .unwrap()
            .as_bytes(),
        );
    }
    dir
}
fn cmd(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(root)
        .args(args)
        .output()
        .unwrap()
}
fn ok(root: &Path, args: &[&str]) -> Value {
    let out = cmd(root, args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn error(root: &Path, args: &[&str], needle: &str) {
    let out = cmd(root, args);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(needle), "{err}");
}
fn preview(root: &Path, p: &[&str]) -> Value {
    ok(root, &[&["retention", "preview"][..], p].concat())
}
fn apply(root: &Path, p: &[&str], review: &Value) -> Value {
    ok(
        root,
        &[
            &["retention", "apply"][..],
            p,
            &["--expect", review["review_sha256"].as_str().unwrap()],
        ]
        .concat(),
    )
}
fn session(id: &str) -> Value {
    json!({"id":id,"status":"completed","provider_fingerprint":"synthetic","history":[],"pending":[],
        "questions":[],"last_output":"review finished","stage":"review","error":null})
}
fn run(root: &Path, id: &str, state: &str, body: &str) -> String {
    let path = format!("90_Agent/Runs/RUN-{id}.md");
    let content=note(json!({"id":format!("RUN-{id}"),"type":"agent_run","title":"Pilot Run","workflow_status":state,"stage":"review","completed_at":"2020-10-01T12:00:00Z"}),body).unwrap();
    put(root, &path, content.as_bytes());
    path
}

#[test]
fn shared_run_index_retains_old_links_and_rechecks_expiry() {
    let dir = fixture();
    let root = dir.path();
    let store = Store::open(&root.join(DB)).unwrap();
    store.save("private-001", &session("private-001")).unwrap();
    drop(store);
    let original = run(
        root,
        "batch-001",
        "completed",
        "# Procurement\n\n## Conclusion\n\nThree orders passed the review.",
    );
    let raw = fs::read(root.join(&original)).unwrap();
    let pinned = run(root, "batch-002", "completed", "# Pinned");
    run(root, "batch-003", "prepared", "# Open");
    put(
        root,
        "00_Governance/Baselines/B1/manifest.json",
        br#"{"evidence":"90_Agent/Runs/run-%62atch-002.md"}"#,
    );
    let p = ["runs", "--older-than-days", "2", "--stage", "review"];
    let review = preview(root, &p);
    let selected = review["selected"].as_array().unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["sha256"], hash(&raw));
    assert_eq!(review["held"].as_array().unwrap().len(), 2);
    assert_eq!(review["target_blocked"], true);
    let cold = selected[0]["archive"].as_str().unwrap();
    apply(root, &p, &review);
    assert_eq!(apply(root, &p, &review)["status"], "already_applied");
    assert!(!root.join(&original).exists());
    assert!(root.join(&pinned).is_file());
    assert_eq!(fs::read(root.join(cold)).unwrap(), raw);
    let page = fs::read_to_string(root.join("90_Agent/Run-Indexes/Runs-2020-10-1.md")).unwrap();
    assert!(
        page.contains("Three orders passed")
            && page.contains(cold.strip_prefix("90_Agent/").unwrap())
    );
    assert!(page.contains("## review"));
    let search = ok(root, &["search", "batch-001", "--scope", "runs"]);
    let hits = search["documents"].as_array().unwrap();
    assert!(
        hits.iter()
            .any(|d| d["path"] == "90_Agent/Run-Indexes/Runs-2020-10-1.md")
    );
    let all_hits = ok(root, &["search", "batch-001", "--scope", "history"]);
    assert!(
        all_hits["documents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["path"] != cold)
    );
    let expire = ["run-archives", "--max-count", "0"];
    let old = preview(root, &expire);
    assert_eq!(old["selected"].as_array().unwrap().len(), 1);
    put(
        root,
        "Audit.canvas",
        serde_json::to_string(&json!({"file":cold}))
            .unwrap()
            .as_bytes(),
    );
    error(
        root,
        &[
            "retention",
            "apply",
            "run-archives",
            "--max-count",
            "0",
            "--expect",
            old["review_sha256"].as_str().unwrap(),
        ],
        "stale",
    );
    assert!(preview(root, &expire)["held_bytes"].as_u64().unwrap() > 0);
    let out = tempfile::tempdir().unwrap();
    let zip = out.path().join("project.zip");
    backup::create(&Workspace::open(root).unwrap(), &zip, false).unwrap();
    let restored = backup::restore(&zip, out.path(), false).unwrap().path;
    for path in [
        cold,
        &pinned,
        "90_Agent/Run-Indexes/Runs-2020-10-1.md",
        "00_Governance/Baselines/B1/manifest.json",
        "Audit.canvas",
    ] {
        assert_eq!(
            fs::read(restored.join(path)).unwrap(),
            fs::read(root.join(path)).unwrap()
        );
    }
    assert!(!restored.join(".pm-agent").exists());
    let archive = zip::ZipArchive::new(fs::File::open(&zip).unwrap()).unwrap();
    assert!(
        archive
            .file_names()
            .all(|p| !p.unwrap().starts_with("vault/.pm-agent/"))
    );
    ok(root, &["retention", "restore", "runs", "RUN-batch-001"]);
    assert_eq!(fs::read(root.join(&original)).unwrap(), raw);
    put(
        root,
        "Audit.canvas",
        br#"{"file":"90_Agent/Run-Indexes/Runs-2020-10-1.md"}"#,
    );
    assert!(preview(root, &expire)["target_blocked"].as_bool().unwrap());
    put(root, "Audit.canvas", b"{}");
    let current = preview(root, &expire);
    apply(root, &expire, &current);
    assert!(!root.join(cold).exists());
    assert!(!root.join("90_Agent/Run-Indexes/Runs-2020-10-1.md").exists());
    assert!(root.join(original).is_file());
}

#[test]
fn private_session_reclaims_disk_and_roundtrips_exact_state_through_optional_backup() {
    let dir = fixture();
    let root = dir.path();
    let store = Store::open(&root.join(DB)).unwrap();
    let mut s = session("pg-001");
    s["history"] = json!([{"role":"user","content":"private-procurement-spec".repeat(26000)}]);
    s["tool_approvals"] =
        json!([{"tool":"pm","operation":"ingest","binding_sha256":"b".repeat(64)}]);
    s["context_checkpoint"] = json!({"schema_version":1,"archived_items":1,"archived_sha256":"c".repeat(64),"updated_at":"2026-01-01","references":[],"excerpts":[]});
    s["future_field"] = json!(["exact unknown payload"]);
    store.save("pg-001", &s).unwrap();
    store
        .begin_call("pg-001", "call-2", "read_document", "{}")
        .unwrap();
    store
        .finish_call("pg-001", "call-2", "completed", "original result")
        .unwrap();
    store.begin_call("pg-001", "call-1", "pm", "{}").unwrap();
    store
        .finish_call("pg-001", "call-1", "reconciled", "operator observed")
        .unwrap();
    for (id, state) in [
        ("pg-002", "waiting_approval"),
        ("pg-003", "limit_reached"),
        ("pg-004", "completed"),
    ] {
        let mut held = session(id);
        held["status"] = json!(state);
        store.save(id, &held).unwrap();
    }
    store.begin_call("pg-004", "unknown", "pm", "{}").unwrap();
    drop(store);
    let original = Connection::open(root.join(DB))
        .unwrap()
        .query_row(
            "SELECT updated,payload FROM sessions WHERE id='pg-001'",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap();
    let p = ["sessions", "--max-bytes", "0"];
    let review = preview(root, &p);
    assert_eq!(review["held"].as_array().unwrap().len(), 3);
    assert_eq!(review["selected"].as_array().unwrap().len(), 1);
    assert!(!review.to_string().contains("private-procurement-spec"));
    let cold = review["selected"][0]["archive"].as_str().unwrap();
    let done = apply(root, &p, &review);
    let before = done["runtime_bytes_before"].as_u64().unwrap();
    let after = done["runtime_bytes_after"].as_u64().unwrap();
    assert!(before > after + 500_000);
    println!(
        "private retention: physical {before} -> {after}, selected {} logical bytes, held {} bytes",
        review["eligible_bytes_selected"], review["held_bytes"]
    );
    let audit = ok(root, &["retention", "inspect", "sessions", "pg-001"]);
    assert_eq!(audit["content"]["calls"][1]["status"], "reconciled");
    assert_eq!(audit["content"]["payload"], original.1);
    let w = Workspace::open(root).unwrap();
    let out = tempfile::tempdir().unwrap();
    let shared = out.path().join("shared.zip");
    backup::create(&w, &shared, false).unwrap();
    let public = backup::restore(&shared, out.path(), false).unwrap();
    assert!(!public.path.join(".pm-agent").exists());
    let full = out.path().join("full.zip");
    assert_eq!(
        backup::create(&w, &full, true).unwrap().format,
        "pm-vault-backup-v2"
    );
    assert!(
        !backup::restore(&full, out.path(), false)
            .unwrap()
            .path
            .join(".pm-agent")
            .exists()
    );
    let saved = backup::restore(&full, out.path(), true).unwrap();
    assert_eq!(
        fs::read(saved.path.join(cold)).unwrap(),
        fs::read(root.join(cold)).unwrap()
    );
    for _ in 0..2 {
        ok(&saved.path, &["retention", "restore", "sessions", "pg-001"]);
    }
    let conn = Connection::open(saved.path.join(DB)).unwrap();
    let restored = conn
        .query_row(
            "SELECT updated,payload FROM sessions WHERE id='pg-001'",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap();
    assert_eq!(original, restored);
    let saved_store = Store::open(&saved.path.join(DB)).unwrap();
    let calls = saved_store.calls("pg-001").unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].call_id, "call-2");
    assert_eq!(calls[1].result.as_deref(), Some("operator observed"));
    assert_eq!(saved_store.calls("pg-004").unwrap()[0].status, "started");
    saved_store.save("pg-001", &session("pg-001")).unwrap();
    drop(saved_store);
    error(
        &saved.path,
        &["retention", "restore", "sessions", "pg-001"],
        "Conflicting",
    );
    put(root, cold, b"corrupt");
    error(
        root,
        &["retention", "restore", "sessions", "pg-001"],
        "checksum",
    );
    assert!(backup::create(&w, &out.path().join("corrupt.zip"), true).is_err());
}

#[test]
fn completed_state_alone_does_not_clear_questions_goals_previews_or_audit_pins() {
    let dir = fixture();
    let root = dir.path();
    let store = Store::open(&root.join(DB)).unwrap();
    let grant = json!({"tool":"pm","operation":"ingest","binding_sha256":"d".repeat(64)});
    for (id, key, evidence) in [
        ("r-approval", "pending_approval", grant),
        (
            "r-preview",
            "draft_preview",
            json!({"id":"draft","path":"draft.md","text":"review","packet_sha256":"a","call_sha256":"b","baselines_sha256":"c"}),
        ),
        (
            "r-question",
            "questions",
            json!([{"path":"q.md","question":"Who signs?","resolved":false}]),
        ),
        (
            "r-goal",
            "goal",
            json!({"id":"g","criteria":{"objective":"review","drafts":[],"require_validation":false},"created_at":"2025-06-01","drafts":{}}),
        ),
        ("r-operator", "retention_hold", json!(true)),
        (
            "r-model",
            "request_ledger",
            json!({"prior_requests_unknown":false,"requests":[{"started_at":"2025-06-01","state":"started"}]}),
        ),
    ] {
        let mut s = session(id);
        s[key] = evidence;
        store.save(id, &s).unwrap();
    }
    for id in ["r-eligible", "r-manual"] {
        store.save(id, &session(id)).unwrap();
    }
    drop(store);
    let p = ["sessions", "--max-count", "0", "--hold", "r-manual"];
    let report = preview(root, &p);
    assert_eq!(report["held"].as_array().unwrap().len(), 7);
    assert_eq!(report["selected"][0]["id"], "r-eligible");
    apply(root, &p, &report);
    let e = ["session-archives", "--max-bytes", "0"];
    let expired = preview(root, &e);
    assert_eq!(expired["selected"].as_array().unwrap().len(), 1);
    let path = expired["selected"][0]["archive"].as_str().unwrap();
    put(root, "Open.canvas", br#"{"evidence":"r-eligible"}"#);
    error(
        root,
        &[
            "retention",
            "apply",
            "session-archives",
            "--max-bytes",
            "0",
            "--expect",
            expired["review_sha256"].as_str().unwrap(),
        ],
        "stale",
    );
    assert!(root.join(path).is_file());
    put(root, "Open.canvas", b"{}");
    apply(root, &e, &preview(root, &e));
    assert!(!root.join(path).exists());
    assert_eq!(
        Store::open(&root.join(DB))
            .unwrap()
            .sessions()
            .unwrap()
            .len(),
        7
    );
}

#[test]
fn monthly_navigation_is_paged_and_stage_count_keeps_newest_work() {
    let dir = fixture();
    let root = dir.path();
    for index in 0..103 {
        run(
            root,
            &format!("order-{index:03}"),
            "completed",
            "# Order received",
        );
    }
    let next = run(root, "next-month", "completed", "# Later review");
    let text = fs::read_to_string(root.join(&next))
        .unwrap()
        .replace("2020-10-01", "2020-11-01");
    put(root, &next, text.as_bytes());
    let other = run(root, "intake-only", "completed", "# Intake complete");
    let text = fs::read_to_string(root.join(&other))
        .unwrap()
        .replace(r#"stage: "review""#, r#"stage: "intake""#);
    put(root, &other, text.as_bytes());
    let p = ["runs", "--max-count", "1", "--stage", "review"];
    let initial = preview(root, &p);
    assert_eq!(initial["selected"].as_array().unwrap().len(), 103);
    apply(root, &p, &initial);
    assert!(root.join(next).is_file() && root.join(other).is_file());
    for (page, rows) in [(1, 100), (2, 3)] {
        let path = format!("90_Agent/Run-Indexes/Runs-2020-10-{page}.md");
        assert_eq!(
            fs::read_to_string(root.join(path))
                .unwrap()
                .lines()
                .filter(|l| l.starts_with("- [RUN-"))
                .count(),
            rows
        );
    }
    let after = preview(root, &p);
    assert_eq!(after["remaining_count"], 1);
    assert_eq!(after["selected"], json!([]));
}

#[test]
fn complete_archive_roundtrips_legacy_payload_and_more_calls_than_the_audit_limit() {
    let dir = fixture();
    let root = dir.path();
    let path = root.join(DB);
    let id = "legacy-large";
    let updated = "2020-03-04T05:06:07.123456+08:00";
    let raw = r#"{ "id":"legacy-large", "status":"completed", "history":[], "pending":[],
        "questions":[], "stage":"review", "last_output":"完了", "provider_fingerprint":"test",
        "unknown_extension": { "value": 1.00, "note": "保留原文" } }
"#;
    let store = Store::open(&path).unwrap();
    let mut db = Connection::open(&path).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute(
        "INSERT INTO sessions(id,updated,payload) VALUES (?1,?2,?3)",
        [id, updated, raw],
    )
    .unwrap();
    let mut expected = Vec::new();
    {
        let mut insert = tx
            .prepare(
                "INSERT INTO ledger(session,call_id,name,arguments,status,result)
            VALUES (?1,?2,'pm','{ }','completed','done')",
            )
            .unwrap();
        // IDs sort in reverse insertion order.
        for n in (1..=10_000).rev() {
            let call = format!("call-{n:05}");
            insert.execute([id, &call]).unwrap();
            expected.push(call);
        }
    }
    tx.commit().unwrap();
    assert_eq!(store.calls(id).unwrap().len(), 10_000);
    store.begin_call(id, "call-00000", "pm", "{}").unwrap();
    store
        .finish_call(id, "call-00000", "reconciled", "observed")
        .unwrap();
    expected.push("call-00000".into());
    assert!(
        store
            .calls(id)
            .unwrap_err()
            .to_string()
            .contains("no partial evidence")
    );
    drop(store);
    db.execute_batch("PRAGMA application_id=0; PRAGMA user_version=0")
        .unwrap();
    drop(db);

    let policy = ["sessions", "--max-count", "0"];
    let review = preview(root, &policy);
    assert_eq!(
        pm_agent::storage::inspect(&path).unwrap().state,
        pm_agent::storage::State::Legacy
    );
    apply(root, &policy, &review);
    let audit = ok(root, &["retention", "inspect", "sessions", id]);
    let export = &audit["content"];
    assert_eq!(export["payload"], raw);
    assert_eq!(export["updated"], updated);
    let calls = export["calls"].as_array().unwrap();
    assert_eq!(calls.len(), expected.len());
    for (row, call) in calls.iter().zip(&expected) {
        assert_eq!(row["call_id"].as_str(), Some(call.as_str()));
    }
    assert_eq!(calls.last().unwrap()["result"], "observed");

    ok(root, &["retention", "restore", "sessions", id]);
    let db = Connection::open(&path).unwrap();
    let restored = db
        .query_row(
            "SELECT updated,payload FROM sessions WHERE id=?1",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap();
    assert_eq!(restored, (updated.to_owned(), raw.to_owned()));
    let ordered = db
        .prepare("SELECT call_id FROM ledger WHERE session=?1 ORDER BY id")
        .unwrap()
        .query_map([id], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<String>>>()
        .unwrap();
    assert_eq!(ordered, expected);
    // Re-exporting restored rows reproduces the reviewed v1 archive, including every call field.
    assert_eq!(
        preview(root, &policy)["selected"][0]["sha256"],
        review["selected"][0]["sha256"]
    );
}

#[test]
fn orphan_ledger_pins_its_referenced_session_and_prevents_conflicting_restore() {
    let dir = fixture();
    let root = dir.path();
    let path = root.join(DB);
    let store = Store::open(&path).unwrap();
    store.save("archived", &session("archived")).unwrap();
    drop(store);
    let policy = ["sessions", "--max-count", "0"];
    apply(root, &policy, &preview(root, &policy));

    let store = Store::open(&path).unwrap();
    store.save("related", &session("related")).unwrap();
    store.begin_call("archived", "later", "pm", "{}").unwrap();
    store
        .finish_call("archived", "later", "completed", "參照 related")
        .unwrap();
    let review = preview(root, &policy);
    assert!(review["selected"].as_array().unwrap().is_empty());
    let held = review["held"].as_array().unwrap();
    assert!(
        held.iter()
            .any(|row| row["loc"]["id"] == "archived" && row["hold"] == "orphan ledger evidence")
    );
    assert!(held.iter().any(
        |row| row["loc"]["id"] == "related" && row["hold"] == "referenced by session archived"
    ));
    error(
        root,
        &["retention", "restore", "sessions", "archived"],
        "orphan tool calls",
    );
    assert_eq!(store.sessions().unwrap().len(), 1);
    assert_eq!(
        store.calls("archived").unwrap()[0].result.as_deref(),
        Some("參照 related")
    );
}
