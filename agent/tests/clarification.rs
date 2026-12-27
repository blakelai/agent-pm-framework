//! Synthetic fixtures only; no inferred business answers or events.
use pm_agent::{
    baselines, clarification as c,
    records::{self, Records},
    tools,
    workspace::{self, Workspace},
};
use serde_json::{Value, json};
fn put(w: &Workspace, path: &str, meta: Value, body: &str) {
    workspace::atomic_write(
        &w.path(path).unwrap(),
        workspace::note(meta, body).unwrap().as_bytes(),
    )
    .unwrap();
}
fn doc(w: &Workspace, id: &str, body: &str) -> String {
    let path = format!("04_Requirements/{id}.md");
    put(
        w,
        &path,
        json!({"type":"requirement","id":id,"title":id,"language":"en","doc_status":"draft","version":1}),
        body,
    );
    path
}
fn fixture() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    workspace::atomic_write(
        &dir.path().join("00_Governance/Project.md"),
        workspace::note(
            json!({"type":"project","id":"PROJECT-TEST","title":"Synthetic","language":"en"}),
            "# Synthetic",
        )
        .unwrap()
        .as_bytes(),
    )
    .unwrap();
    let w = Workspace::open(dir.path()).unwrap();
    put(
        &w,
        "00_Governance/Settings.md",
        json!({"type":"project_settings","title":"Settings","language":"en","document_language":"en","agent_language":"en"}),
        "# Settings",
    );
    doc(&w, "REQ-ROOT", "# Missing rule");
    doc(&w, "REQ-CHILD", "# Dependent\n[[REQ-ROOT]]");
    doc(&w, "REQ-LEAF", "# Downstream\n[[REQ-CHILD]]");
    doc(&w, "REQ-FREE", "# Independent supplied text");
    (dir, w)
}
fn ask(w: &Workspace, args: Value) -> String {
    let path = "07_Decisions/QUESTION-TEST.md";
    let mut args = args;
    args["question"] = json!("What is the rule?");
    let meta = c::ask_metadata(w, &args, "QUESTION-TEST", "session-test").unwrap();
    put(w, path, meta, "# Missing rule\n\nSupply the source.");
    path.into()
}
fn scoped(w: &Workspace) -> String {
    ask(
        w,
        json!({"blocking_scope":"records","affected_ids":["REQ-ROOT"]}),
    )
}

#[test]
fn sessions_delete_cli_requires_current_review_and_withdraws_owned_questions() {
    use pm_agent::{runtime::Session, store::Store};
    use std::process::Command;

    let (_dir, w) = fixture();
    let path = scoped(&w);
    let db = w.path(".pm-agent/runtime.sqlite3").unwrap();
    let store = Store::open(&db).unwrap();
    for id in ["session-test", "other-session"] {
        store
            .save(
                id,
                &json!({
                    "id":id, "stage":"workflow", "status":"ready",
                    "provider_fingerprint":"fixture", "history":[], "pending":[],
                    "questions":[], "last_output":"", "error":null
                }),
            )
            .unwrap();
    }
    store
        .begin_call("session-test", "call", "pm", "{}")
        .unwrap();
    store
        .finish_call("session-test", "call", "completed", "{}")
        .unwrap();
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("sessions")
            .args(args)
            .output()
            .unwrap()
    };
    let listing = cli(&[]);
    assert!(listing.status.success());
    assert!(String::from_utf8_lossy(&listing.stdout).contains("session-test\t"));
    let review = || {
        let output = cli(&["delete", "session-test"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains(&path));
        text.lines()
            .find_map(|line| line.strip_prefix("Confirm deletion with --expect "))
            .unwrap()
            .to_owned()
    };
    let stale = review();
    assert_eq!(review(), stale);
    let original = w.read(&path).unwrap();
    workspace::atomic_write(
        &w.path(&path).unwrap(),
        format!("{original}\nEdited question.\n").as_bytes(),
    )
    .unwrap();
    let rejected = cli(&["delete", "session-test", "--expect", &stale]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("review changed"));
    assert!(store.load::<Session>("session-test").is_ok());
    assert_eq!(store.calls("session-test").unwrap().len(), 1);
    assert_eq!(
        records::read(&w, &path).unwrap().metadata["workflow_status"],
        "open"
    );

    let deleted = cli(&["delete", "session-test", "--expect", &review()]);
    assert!(
        deleted.status.success(),
        "{}",
        String::from_utf8_lossy(&deleted.stderr)
    );
    assert!(store.load::<Session>("session-test").is_err());
    assert!(store.calls("session-test").unwrap().is_empty());
    assert!(store.load::<Session>("other-session").is_ok());
    let withdrawn = records::read(&w, &path).unwrap();
    assert_eq!(withdrawn.metadata["workflow_status"], "withdrawn");
    assert_eq!(
        withdrawn.metadata["withdrawal_reason"],
        "session_deletion_requested"
    );
}

fn draft(id: &str, body: &str) -> String {
    workspace::note(json!({"type":"requirement","id":id,"title":"Synthetic","language":"en","doc_status":"draft","version":1}),body).unwrap()
}

#[test]
fn force_withdraw_cli_releases_only_the_reviewed_question_and_allows_the_draft() {
    use std::process::Command;

    let (_dir, w) = fixture();
    let path = scoped(&w);
    let broken = records::read(&w, &path).unwrap();
    let mut meta = broken.metadata;
    meta["workflow_status"] = json!("resolved");
    meta["affected_ids"] = json!(["REQ-NOT-FOUND"]);
    meta["answer_path"] = json!("01_Sources/Assets/USER-EXISTING.md");
    put(&w, &path, meta, &broken.body);
    workspace::atomic_write(
        &w.path("01_Sources/Assets/USER-EXISTING.md").unwrap(),
        b"Captured response",
    )
    .unwrap();
    let other_path = "07_Decisions/OTHER.md";
    put(
        &w,
        other_path,
        c::ask_metadata(
            &w,
            &json!({"question":"Remaining gap","blocking_scope":"records","affected_ids":["REQ-FREE"]}),
            "QUESTION-OTHER",
            "other-session",
        )
        .unwrap(),
        "# Another question",
    );
    let other = w.read(other_path).unwrap();
    let target = "04_Requirements/REQ-NEW.md";
    let proposed = draft("REQ-NEW", "# Locally verified draft");
    let evidence = citations(&w, "04_Requirements/REQ-ROOT.md");
    let error = w
        .save_draft(target, &proposed, None, &evidence)
        .unwrap_err();
    assert!(format!("{error:#}").contains(&path));

    let cli = |path: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(["questions", "force-withdraw", path])
            .args(args)
            .output()
            .unwrap()
    };
    let preview = || {
        let result = cli(&path, &[]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let mut values = serde_json::Deserializer::from_slice(&result.stdout).into_iter::<Value>();
        values.next().unwrap().unwrap()
    };
    let stale = preview();
    let backup = stale["backup_path"].as_str().unwrap();
    assert!(!w.path(backup).unwrap().exists());
    let edited = format!(
        "{}\nAn external edit after review.\n",
        w.read(&path).unwrap()
    );
    workspace::atomic_write(&w.path(&path).unwrap(), edited.as_bytes()).unwrap();
    let rejected = cli(
        &path,
        &["--expect", stale["review_sha256"].as_str().unwrap()],
    );
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("review changed"));
    assert_eq!(w.read(&path).unwrap(), edited);
    assert!(!w.path(backup).unwrap().exists());
    assert!(!cli("04_Requirements/REQ-ROOT.md", &[]).status.success());

    let review = preview();
    let applied = cli(
        &path,
        &["--expect", review["review_sha256"].as_str().unwrap()],
    );
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert_eq!(
        w.read(review["backup_path"].as_str().unwrap()).unwrap(),
        edited
    );
    let reopened = Workspace::open(&w.root).unwrap();
    let (catalog, _) = pm_agent::retrieval::refresh(&reopened, true).unwrap();
    assert_eq!(
        catalog
            .iter()
            .filter(|d| d.id.as_deref() == Some("QUESTION-TEST"))
            .count(),
        1
    );
    let validate = || {
        let result = Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&reopened.root)
            .args(["pm", "validate"])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1)); // unrelated incomplete fixture requirements
        reopened.read("90_Agent/Reports/Quality-Report.md").unwrap()
    };
    assert!(!validate().contains("DUPLICATE_ID"));
    let duplicate = "07_Decisions/active-copy.md";
    workspace::atomic_write(
        &reopened.path(duplicate).unwrap(),
        reopened.read(&path).unwrap().as_bytes(),
    )
    .unwrap();
    assert!(validate().contains("DUPLICATE_ID"));
    std::fs::remove_file(reopened.path(duplicate).unwrap()).unwrap();
    assert_eq!(
        reopened
            .read(review["backup_path"].as_str().unwrap())
            .unwrap(),
        edited
    );
    let question = records::read(&w, &path).unwrap();
    assert_eq!(question.id.as_deref(), Some("QUESTION-TEST"));
    assert_eq!(question.metadata["workflow_status"], "withdrawn");
    assert_eq!(
        question.metadata["withdrawal_reason"],
        "operator_forced_withdrawal"
    );
    assert_eq!(question.metadata["session_id"], "session-test");
    assert_eq!(
        w.read("01_Sources/Assets/USER-EXISTING.md").unwrap(),
        "Captured response"
    );
    assert_eq!(w.read(other_path).unwrap(), other);
    assert!(c::has_open(&w).unwrap());
    assert_eq!(
        c::blockers(&w, "04_Requirements/REQ-FREE.md", None, &[]).unwrap()[0].path,
        other_path
    );
    w.save_draft(target, &proposed, None, &evidence).unwrap();
}

#[test]
fn force_withdraw_recovers_identifiable_malformed_questions_with_duplicate_ids() {
    use pm_agent::{clarification::force_withdrawal::Review, workspace::WorkspaceLock};

    let (_dir, w) = fixture();
    let path = "07_Decisions/Q-BROKEN.md";
    let original = "---\r\ntype: question\r\nid: REQ-ROOT\r\nworkflow_status: open\r\naffected_ids: [\r\n---\r\n\r\n# Broken question\r\n";
    workspace::atomic_write(&w.path(path).unwrap(), original.as_bytes()).unwrap();
    assert!(c::has_open(&w).is_err());
    let lock = WorkspaceLock::acquire(&w).unwrap();
    let review = Review::open(&w, path).unwrap();
    assert!(review.repair_frontmatter);
    assert!(review.replacement_id.is_some());
    review.apply(&w, &lock).unwrap();
    assert_eq!(w.read(&review.backup_path).unwrap(), original);
    assert_eq!(records::read(&w, path).unwrap().id, review.replacement_id);
    assert!(!c::has_open(&w).unwrap());
    assert!(Review::open(&w, &review.backup_path).is_err());
    assert!(Review::open(&w, path).is_err());

    let ambiguous = "---\ntype: question\n\"type\": requirement\ninvalid: [\n---\n\n# Unknown\n";
    workspace::atomic_write(&w.path(path).unwrap(), ambiguous.as_bytes()).unwrap();
    assert!(Review::open(&w, path).is_err());
    assert_eq!(w.read(path).unwrap(), ambiguous);
}
fn citations(w: &Workspace, path: &str) -> Vec<Value> {
    vec![json!({"path":path,"sha256":workspace::hash(w.read(path).unwrap().as_bytes())})]
}
#[test]
fn scoped_drafts_follow_transitive_dependencies_and_cannot_remove_links_or_rename_ids() {
    let (_dir, w) = fixture();
    scoped(&w);
    for id in ["REQ-ROOT", "REQ-CHILD", "REQ-LEAF"] {
        let path = format!("04_Requirements/{id}.md");
        let old = w.read(&path).unwrap();
        assert!(
            w.save_draft(
                &path,
                &draft(id, "# Link removed"),
                Some(&workspace::hash(old.as_bytes())),
                &citations(&w, "04_Requirements/REQ-FREE.md")
            )
            .is_err()
        );
    }
    for (parent, blocked) in [
        ("REQ-ROOT", true),
        ("NOT-YET-SAVED", true),
        ("REQ-FREE", false),
    ] {
        let candidate = workspace::note(json!({"id":"REQ-NEW","type":"requirement","title":"Child","doc_status":"draft","parents":[parent]}), "# Child").unwrap();
        let blockers = c::blockers(&w, "04_Requirements/New.md", Some(&candidate), &[]).unwrap();
        assert_eq!(!blockers.is_empty(), blocked, "parent: {parent}");
    }
    let renamed = draft("REQ-ROOT", "# Renamed file");
    assert!(
        !c::blockers(&w, "04_Requirements/New.md", Some(&renamed), &[])
            .unwrap()
            .is_empty()
    );
    let new = draft("REQ-NEW", "# New dependency\n[[REQ-LEAF]]");
    assert!(
        !c::blockers(&w, "04_Requirements/New.md", Some(&new), &[])
            .unwrap()
            .is_empty()
    );
    assert!(
        !c::blockers(
            &w,
            "04_Requirements/New.md",
            Some(&draft("REQ-NEW", "# Draft")),
            &citations(&w, "04_Requirements/REQ-ROOT.md")
        )
        .unwrap()
        .is_empty()
    );
    w.save_draft(
        "04_Requirements/REQ-NEW.md",
        &draft("REQ-NEW", "# Supported independent text"),
        None,
        &citations(&w, "04_Requirements/REQ-FREE.md"),
    )
    .unwrap();
    assert!(c::has_open(&w).unwrap());
}
#[test]
fn project_default_invalid_contracts_and_unknown_relationships_fail_closed() {
    let (_dir, w) = fixture();
    let q = ask(&w, json!({}));
    assert_eq!(
        c::blockers(&w, "04_Requirements/New.md", None, &[])
            .unwrap()
            .len(),
        1
    );
    let mut d = records::read(&w, &q).unwrap();
    d.metadata["blocking_scope"] = json!("records");
    put(&w, &q, d.metadata.clone(), &d.body);
    assert!(
        c::blockers(&w, "04_Requirements/New.md", None, &[]).unwrap()[0]
            .reason
            .contains("contract unavailable")
    );
    d.metadata["affected_ids"] = json!(["REQ-ROOT"]);
    put(&w, &q, d.metadata, &d.body);
    let unknown = draft("REQ-NEW", "# Missing dependency\n[[UNKNOWN]]");
    assert!(
        c::blockers(&w, "04_Requirements/New.md", Some(&unknown), &[]).unwrap()[0]
            .reason
            .contains("independence")
    );
    std::fs::remove_file(w.path("04_Requirements/REQ-ROOT.md").unwrap()).unwrap();
    assert!(
        c::blockers(&w, "04_Requirements/New.md", None, &[]).unwrap()[0]
            .reason
            .contains("Missing scoped record")
    );
    let mut d = records::read(&w, &q).unwrap();
    d.metadata.as_object_mut().unwrap().remove("id");
    put(&w, &q, d.metadata, &d.body);
    assert!(c::blockers(&w, "04_Requirements/New.md", None, &[]).is_err());
    assert!(c::Snapshot::load(&w).problem.is_some());
}
#[test]
fn path_scopes_validate_managed_paths_and_block_planned_documents() {
    let (_dir, w) = fixture();
    let r = Records::load(&w).unwrap();
    for path in [
        "../outside.md",
        "04_Requirements/../outside.md",
        "00_Governance/Baselines/X.md",
        "01_Sources/Assets/X.md",
        "README.md",
    ] {
        assert!(c::scope(&r,&json!({"clarification_schema":c::PROFILE,"blocking_scope":"records","affected_ids":[],"affected_paths":[path]})).is_err(),"{path}");
    }
    ask(
        &w,
        json!({"blocking_scope":"records","affected_paths":["04_Requirements/Planned.md"]}),
    );
    assert_eq!(
        c::blockers(&w, "04_Requirements/Planned.md", None, &[])
            .unwrap()
            .len(),
        1
    );
    assert!(
        c::blockers(&w, "04_Requirements/Elsewhere.md", None, &[])
            .unwrap()
            .is_empty()
    );
}
#[test]
fn actual_response_receipt_is_not_resolution_and_changed_question_or_source_revokes_it() {
    let (_dir, w) = fixture();
    let path = scoped(&w);
    assert!(c::resolve(&w, &path, "session-test", "Supposed answer").is_err());
    let source = "01_Sources/Assets/USER-test.txt";
    workspace::atomic_write(&w.path(source).unwrap(), b"Actual synthetic response").unwrap();
    assert!(c::record_answer(&w, &path, "different-session", source).is_err());
    c::record_answer(&w, &path, "session-test", source).unwrap();
    assert!(c::has_open(&w).unwrap());
    c::resolve(
        &w,
        &path,
        "session-test",
        "The supplied response addresses this synthetic gap.",
    )
    .unwrap();
    assert!(!c::has_open(&w).unwrap());
    let d = records::read(&w, &path).unwrap();
    assert_eq!(c::answer(&w, &d).unwrap(), "Actual synthetic response");
    let mut meta = d.metadata;
    meta["affected_ids"] = json!(["REQ-FREE"]);
    put(&w, &path, meta, &d.body);
    assert!(
        !c::blockers(&w, "04_Requirements/New.md", None, &[])
            .unwrap()
            .is_empty()
    );
    let mut d = records::read(&w, &path).unwrap();
    d.metadata["workflow_status"] = json!("open");
    put(&w, &path, d.metadata, &d.body);
    c::record_answer(&w, &path, "session-test", source).unwrap();
    workspace::atomic_write(&w.path(source).unwrap(), b"Changed response").unwrap();
    assert!(c::resolve(&w, &path, "session-test", "Cannot use the modified asset").is_err());
    assert!(c::Snapshot::load(&w).entries[0].problem.is_some());
}
#[test]
fn generic_draft_writes_cannot_create_or_replace_questions() {
    let (_dir, w) = fixture();
    let path = scoped(&w);
    let d = records::read(&w, &path).unwrap();
    let mut meta = d.metadata;
    meta["doc_status"] = json!("draft");
    put(&w, &path, meta, &d.body);
    let text = w.read(&path).unwrap();
    let err = w
        .save_draft(
            &path,
            &draft("QUESTION-TEST", "# Changed type"),
            Some(&workspace::hash(text.as_bytes())),
            &citations(&w, "04_Requirements/REQ-FREE.md"),
        )
        .unwrap_err();
    assert!(err.to_string().contains("Question scope"));
    let mut meta = records::read(&w, &path).unwrap().metadata;
    meta["id"] = json!("QUESTION-OTHER");
    assert!(
        w.save_draft(
            "07_Decisions/Other.md",
            &workspace::note(meta, "# Hidden question").unwrap(),
            None,
            &citations(&w, "04_Requirements/REQ-FREE.md")
        )
        .is_err()
    );
}
#[tokio::test]
async fn questions_report_is_read_only_and_baselines_respect_scopes() {
    let (_dir, w) = fixture();
    let q = scoped(&w);
    let before = w.read(&q).unwrap();
    let report = tools::run_pm(&w, "questions", &[]).await.unwrap();
    assert_eq!(report["successful"], true);
    assert_eq!(report["entries"][0]["blocked"].as_array().unwrap().len(), 3);
    assert_eq!(w.read(&q).unwrap(), before);
    assert!(!w.root.join("90_Agent/Runs").exists());
    let records = Records::load(&w).unwrap();
    assert!(baselines::capture(&records, "BASE-BLOCKED", &["REQ-LEAF".into()]).is_err());
    assert!(!w.root.join("00_Governance/Baselines/BASE-BLOCKED").exists());
    baselines::capture(&records, "BASE-FREE", &["REQ-FREE".into()]).unwrap();
}
#[test]
fn citation_edges_contexts_and_legacy_records_have_explicit_behavior() {
    let (_dir, w) = fixture();
    put(
        &w,
        "04_Requirements/REQ-CITED.md",
        json!({"id":"REQ-CITED","type":"requirement","evidence_paths":["04_Requirements/REQ-ROOT.md"]}),
        "# Citations",
    );
    scoped(&w);
    assert_eq!(
        c::blockers(&w, "04_Requirements/REQ-CITED.md", None, &[])
            .unwrap()
            .len(),
        1
    );
    put(
        &w,
        "07_Decisions/QUESTION-TEST.md",
        json!({"id":"QUESTION-TEST","type":"question","workflow_status":"open"}),
        "# Legacy",
    );
    assert!(
        c::blockers(&w, "04_Requirements/New.md", None, &[])
            .unwrap()
            .is_empty()
    );
    assert!(c::Snapshot::load(&w).entries[0].legacy);
    put(
        &w,
        "02_Domain/demo/CONTEXT.md",
        json!({"id":"LANG-demo","type":"glossary","context":"demo"}),
        "# Context",
    );
    put(
        &w,
        "04_Requirements/REQ-CONTEXT.md",
        json!({"id":"REQ-CONTEXT","type":"requirement","contexts":["demo"]}),
        "# Meaning",
    );
    ask(
        &w,
        json!({"blocking_scope":"records","affected_ids":["LANG-demo"]}),
    );
    assert_eq!(
        c::blockers(&w, "04_Requirements/REQ-CONTEXT.md", None, &[])
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn draft_create_and_update_with_unrelated_invalid_live_records() {
    let (_dir, w) = fixture();
    let source = "04_Requirements/REQ-FREE.md";
    let evidence = citations(&w, source);
    for path in ["07_Decisions/A.md", "07_Decisions/B.md"] {
        put(
            &w,
            path,
            json!({"id":"DUP","type":"reference","title":"Legacy"}),
            "# Legacy\n[[Missing]]",
        );
    }
    let path = "04_Requirements/REQ-WRITE.md";
    let receipt = w
        .save_draft(path, &draft("REQ-WRITE", "# First"), None, &evidence)
        .unwrap();
    let saved = w
        .save_draft(
            path,
            &draft("REQ-WRITE", "# Second"),
            Some(&receipt),
            &evidence,
        )
        .unwrap();
    for (id, body) in [
        ("REQ-WRITE", "# Broken\n[[Missing]]"),
        ("REQ-WRITE", "# Broken\n[Missing](Missing.md)"),
        ("DUP", "# Changed identity"),
    ] {
        assert!(
            w.save_draft(path, &draft(id, body), Some(&saved), &evidence)
                .is_err()
        );
        assert_eq!(workspace::hash(w.read(path).unwrap().as_bytes()), saved);
    }
    let collision = "04_Requirements/New.md";
    assert!(
        w.save_draft(collision, &draft("DUP", "# New"), None, &evidence)
            .is_err()
    );
    assert!(!w.path(collision).unwrap().exists());
}

#[test]
fn resolved_scope_checks_its_own_identity_and_answer_with_unrelated_collisions() {
    let (_dir, w) = fixture();
    let q = scoped(&w);
    let source = "01_Sources/Assets/USER-actual.txt";
    workspace::atomic_write(&w.path(source).unwrap(), b"Actual fixture answer").unwrap();
    c::record_answer(&w, &q, "session-test", source).unwrap();
    c::resolve(
        &w,
        &q,
        "session-test",
        "Supplied answer establishes the rule.",
    )
    .unwrap();
    for path in ["07_Decisions/A.md", "07_Decisions/B.md"] {
        put(
            &w,
            path,
            json!({"id":"DUP","type":"reference","title":"Ancillary"}),
            "# Ancillary",
        );
    }
    let dest = "04_Requirements/NEW.md";
    let evidence = citations(&w, "04_Requirements/REQ-FREE.md");
    w.save_draft(dest, &draft("NEW", "# Independent"), None, &evidence)
        .unwrap();
    assert!(
        pm_agent::validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.code == "DUPLICATE_ID")
    );
    let duplicate_root = "07_Decisions/DuplicateRoot.md";
    put(
        &w,
        duplicate_root,
        json!({"id":"REQ-ROOT","type":"reference","title":"Ambiguous target"}),
        "# Duplicate",
    );
    assert!(!c::blockers(&w, dest, None, &[]).unwrap().is_empty());
    std::fs::remove_file(w.path(duplicate_root).unwrap()).unwrap();
    workspace::atomic_write(&w.path(source).unwrap(), b"Changed").unwrap();
    assert!(!c::blockers(&w, dest, None, &[]).unwrap().is_empty());
}

#[test]
fn invalid_record_shape_remains_visible_to_draft_scope() {
    let (_dir, w) = fixture();
    let source = "04_Requirements/REQ-FREE.md";
    let evidence = citations(&w, source);
    let bad = "07_Decisions/Bad.md";
    put(
        &w,
        bad,
        json!({"id":7,"type":"decision","title":"Bad"}),
        "# Old",
    );
    let path = "04_Requirements/NEW.md";
    let h = w
        .save_draft(path, &draft("NEW", "# Independent"), None, &evidence)
        .unwrap();
    assert!(
        pm_agent::validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.file == bad && f.code == "PROPERTY_TYPE")
    );
    assert!(
        w.save_draft(path, &draft("NEW", "# Cites [[Bad]]"), Some(&h), &evidence)
            .is_err()
    );
    put(
        &w,
        bad,
        json!({"id":7,"type":"decision","title":"Bad"}),
        "# Cites [[NEW]]",
    );
    assert!(
        w.save_draft(path, &draft("NEW", "# Revised"), Some(&h), &evidence)
            .is_err()
    );
    assert_eq!(workspace::hash(w.read(path).unwrap().as_bytes()), h);
}

#[test]
fn open_scope_with_unrelated_invalid_and_duplicate_records() {
    let (_dir, w) = fixture();
    scoped(&w);
    let bad = "07_Decisions/Unrelated.md";
    workspace::atomic_write(&w.path(bad).unwrap(),b"---\nid: ANCILLARY\ntype: decision\ntitle: Old\nextra:\n  nested: true\n---\n# No dependencies").unwrap();
    for path in ["07_Decisions/Alpha.md", "07_Decisions/Beta.md"] {
        put(
            &w,
            path,
            json!({"id":"COLLISION","type":"reference","title":"Old"}),
            "# Independent",
        );
    }
    // Unresolved edges on an unrelated consumer are not evidence about this candidate.
    put(
        &w,
        "07_Decisions/Bad-context.md",
        json!({"id":"BAD-CONTEXT","type":"reference","title":"Old","contexts":42}),
        "# Historical note",
    );
    let path = "04_Requirements/SMALL.md";
    let evidence = citations(&w, "04_Requirements/REQ-FREE.md");
    let saved = w
        .save_draft(path, &draft("SMALL", "# Small classroom"), None, &evidence)
        .unwrap();
    let full = pm_agent::validation::inspect(&w).unwrap();
    assert!(full.iter().any(|f| f.file == bad && f.code == "PROPERTIES"));
    assert!(
        full.iter()
            .any(|f| f.code == "DUPLICATE_ID" && f.message == "COLLISION")
    );
    for body in [
        "# Depends on [[REQ-ROOT|large]]",
        "# Uses [[Alpha]]",
        "# Uses [[Unrelated]]",
        "# Uses [[Bad-context]]",
    ] {
        assert!(
            w.save_draft(path, &draft("SMALL", body), Some(&saved), &evidence)
                .is_err()
        );
        assert_eq!(workspace::hash(w.read(path).unwrap().as_bytes()), saved);
    }
    let alternate_path = citations(&w, "04_Requirements//REQ-ROOT.md");
    assert!(
        w.save_draft(
            path,
            &draft("SMALL", "# Revised"),
            Some(&saved),
            &alternate_path
        )
        .is_err()
    );
    assert_eq!(workspace::hash(w.read(path).unwrap().as_bytes()), saved);
    // A clean intermediate can still depend on an ambiguous record.
    let middle = doc(&w, "MIDDLE", "# Depends on [[Alpha|alias]]");
    assert!(
        w.save_draft(
            path,
            &draft("SMALL", "# Via [[MIDDLE]]"),
            Some(&saved),
            &evidence
        )
        .is_err()
    );
    assert_eq!(workspace::hash(w.read(path).unwrap().as_bytes()), saved);
    std::fs::remove_file(w.path(&middle).unwrap()).unwrap();
    let old = doc(&w, "OLD", "# Prior dependency [[REQ-ROOT|large]]");
    let bytes = w.read(&old).unwrap();
    assert!(
        w.save_draft(
            &old,
            &draft("OLD", "# Removed link"),
            Some(&workspace::hash(bytes.as_bytes())),
            &evidence
        )
        .is_err()
    );
    assert_eq!(w.read(&old).unwrap(), bytes);
    let invalid = w.read(bad).unwrap() + "\n[[REQ-ROOT|large]]";
    workspace::atomic_write(&w.path(bad).unwrap(), invalid.as_bytes()).unwrap();
    assert!(
        w.save_draft(path, &draft("SMALL", "# Revised"), Some(&saved), &evidence)
            .is_err()
    );
    assert_eq!(workspace::hash(w.read(path).unwrap().as_bytes()), saved);
}

#[test]
fn open_management_context_survives_mode_switch_without_blocking_independent_work() {
    let (_dir, w) = fixture();
    let path = ask(
        &w,
        json!({"decision_impact":"incidental_management","blocking_scope":"project"}),
    );
    let original = w.read(&path).unwrap();
    let target = "04_Requirements/REQ-FREE.md";
    assert_eq!(c::blockers(&w, target, None, &[]).unwrap().len(), 1);
    let settings = "00_Governance/Settings.md";
    let old = w.read(settings).unwrap();
    let (mut meta, body) = workspace::parse_note(&old).unwrap();
    meta["clarification_mode"] = json!("delivery-focused");
    put(&w, settings, meta, &body);
    let reopened = Workspace::open(&w.root).unwrap();
    assert!(
        c::blockers(&reopened, target, None, &[])
            .unwrap()
            .is_empty()
    );
    assert_eq!(w.read(&path).unwrap(), original);
    workspace::atomic_write(&w.path(settings).unwrap(), old.as_bytes()).unwrap();
    assert_eq!(c::blockers(&w, target, None, &[]).unwrap().len(), 1);
}

#[test]
fn decision_context_requires_an_exact_editable_managed_identity() {
    let (_dir, w) = fixture();
    for (path, kind, id) in [
        ("04_Requirements/Behavior.md", "prd", "PRD-ONE"),
        ("04_Requirements/Rule.md", "requirement", "REQ-ONE"),
        ("05_Backlog/Work.md", "pbi", "PBI-ONE"),
        ("08_Verification/Cases/Case.md", "testcase", "TC-ONE"),
        ("09_Operations/Estimate.md", "delivery_plan", "PLAN-ONE"),
    ] {
        let meta = json!({"type":kind,"id":id,"version":4,"doc_status":"draft","title":"Print receipts","language":"en"});
        let capture = || {
            c::ask_metadata(
                &w,
                &json!({"question":"Which receipts?","blocking_scope":"records","affected_ids":[id],"draft_context":[path]}),
                "QUESTION-TEST",
                "test",
            )
        };
        put(&w, path, meta.clone(), "# Print");
        let anchor = capture().unwrap()["draft_context"][path].clone();
        assert_eq!(
            anchor,
            json!({"kind":kind,"id":id,"version":4,"sha256":workspace::hash(w.read(path).unwrap().as_bytes())})
        );
        for (key, value) in [
            ("version", json!(0)),
            ("baseline_id", json!("BASE-1")),
            ("doc_status", json!("approved")),
            ("workflow_status", json!("approved")),
            ("delivery_status", json!("done")),
        ] {
            let mut invalid = meta.clone();
            invalid[key] = value;
            put(&w, path, invalid, "# Protected");
            assert!(capture().is_err(), "{kind} {key}");
        }
    }
}
