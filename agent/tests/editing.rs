use pm_agent::{
    baselines,
    editing::{Edit, Target},
    planning,
    records::{self, Records},
    schedule,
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
fn fixture() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("00_Governance")).unwrap();
    std::fs::write(dir.path().join("00_Governance/Project.md"),workspace::note(json!({"id":"PROJECT-TEST","type":"project","title":"Synthetic project","language":"en"}),"# Synthetic fixture").unwrap()).unwrap();
    let w = Workspace::open(dir.path()).unwrap();
    put(
        &w,
        "00_Governance/Settings.md",
        json!({"type":"project_settings","title":"Settings","document_language":"en","agent_language":"en","language":"en"}),
        "# Settings",
    );
    workspace::atomic_write(
        &w.path("tools/locales/en.json").unwrap(),
        include_bytes!("../../tools/locales/en.json"),
    )
    .unwrap();
    put(
        &w,
        "06_Delivery/Planning.md",
        json!({"id":"PLAN-CONFIG","type":"planning_config","title":"Planning","language":"en","as_of":"2026-11-02"}),
        "# Planning",
    );
    put(
        &w,
        "06_Delivery/Iterations.md",
        json!({"type":"Reference","title":"Iterations","language":"en"}),
        "# Iterations\n\n| Sprint | Start | End | Goal |\n|---|---|---|---|\n| 1 | 2026-11-02 | 2026-11-13 | Synthetic goal |\n\nKeep this paragraph.",
    );
    put(
        &w,
        "06_Delivery/People.md",
        json!({"type":"Reference","title":"People","language":"en"}),
        "# People\n\n| Person | Role | Sprint | Project | FTE | Workdays | Absence | Focus | Reserve |\n|---|---|---|---|---|---|---|---|---|\n| Fixture person | Backend | 1 | PROJECT-TEST | 1 | 10 | 0 | 0.8 | 0.1 |\n\nKeep this paragraph.",
    );
    put(
        &w,
        "02_Domain/test/CONTEXT.md",
        json!({"id":"LANG-test","type":"glossary","context":"test","title":"Test glossary","language":"en","version":1,"doc_status":"draft"}),
        "# Test glossary",
    );
    put(
        &w,
        "07_Decisions/QUESTION-1.md",
        json!({"id":"QUESTION-1","type":"question","title":"Synthetic question","language":"en","workflow_status":"open"}),
        "# Synthetic question",
    );
    put(
        &w,
        "05_Backlog/PBI-1.md",
        json!({"id":"PBI-1","type":"pbi","title":"Synthetic enabler","language":"en","owner":"Fixture person","contexts":["test"],"work_type":"enabler","delivery_status":"proposed","origins":["[[07_Decisions/QUESTION-1]]"],"sprint":null,"custom_annotation":"preserved"}),
        "# Synthetic enabler\n\n- AC-01: A measurable fixture outcome.\n\n| Role | O | M | P |\n|---|---|---|---|\n",
    );
    (dir, w)
}
fn set(e: &mut Edit, key: &str, value: &str) {
    e.apply(&Target::Property(key.into()), value).unwrap();
}
fn row(e: &mut Edit, table: usize, values: &[&str]) {
    e.apply(&Target::AddRow(table), "").unwrap();
    let r = e
        .entries()
        .iter()
        .filter_map(|e| {
            if let Target::Cell(t, r, _) = e.target {
                (t == table).then_some(r)
            } else {
                None
            }
        })
        .max()
        .unwrap();
    for (c, value) in values.iter().enumerate() {
        e.apply(&Target::Cell(table, r, c), value).unwrap();
    }
}
fn save(w: &Workspace, e: &Edit) {
    let preview = e.preview(w).unwrap();
    let saved = e.save(w, &preview).unwrap();
    assert!(saved.warning.is_none());
    assert!(
        w.read(saved.audit_path.as_deref().unwrap())
            .unwrap()
            .contains("Agent record language: en")
    );
}

#[test]
fn capacity_edits_preview_without_writing_and_preserve_prose() {
    let (_d, w) = fixture();
    let original = w.read("06_Delivery/People.md").unwrap();
    let mut e = Edit::load(&w, "06_Delivery/People.md").unwrap();
    e.apply(&Target::Cell(0, 0, 4), "0.5").unwrap();
    let preview = e.preview(&w).unwrap();
    assert_eq!(w.read("06_Delivery/People.md").unwrap(), original);
    assert!(preview.changes.iter().any(|s| s.contains("0.5")));
    assert!((planning::calculate(&w).unwrap().caps[0].capacity - 7.2).abs() < 1e-9);
    e.save(&w, &preview).unwrap();
    assert!((planning::calculate(&w).unwrap().caps[0].capacity - 3.6).abs() < 1e-9);
    assert!(
        w.read("06_Delivery/People.md")
            .unwrap()
            .contains("Keep this paragraph.")
    );
    let mut e = Edit::load(&w, "06_Delivery/People.md").unwrap();
    row(
        &mut e,
        0,
        &[
            "Fixture person",
            "QA",
            "1",
            "PROJECT-OTHER",
            "0.6",
            "10",
            "0",
            "0.8",
            "0.1",
        ],
    );
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("overallocated")
    );
    e.apply(&Target::Cell(0, 1, 4), "0.5").unwrap();
    e.apply(&Target::Cell(0, 1, 5), "").unwrap();
    assert!(e.preview(&w).is_err());
    e.apply(&Target::RemoveRow(0, 1), "").unwrap();
    e.apply(&Target::Cell(0, 0, 5), "99").unwrap();
    assert!(format!("{:#}", e.preview(&w).unwrap_err()).contains("calendar days"));
}

#[test]
fn iterations_and_forecast_date_are_checked_without_inventing_capacity() {
    let (_d, w) = fixture();
    let mut e = Edit::load(&w, "06_Delivery/Iterations.md").unwrap();
    row(&mut e, 0, &["2", "2026-11-12", "2026-11-20", ""]);
    assert!(e.preview(&w).unwrap_err().to_string().contains("overlap"));
    e.apply(&Target::Cell(0, 1, 1), "2026-11-16").unwrap();
    save(&w, &e);
    let mut e = Edit::load(&w, "06_Delivery/Iterations.md").unwrap();
    e.apply(&Target::Cell(0, 0, 2), "2026-11-06").unwrap();
    assert!(format!("{:#}", e.preview(&w).unwrap_err()).contains("calendar days"));
    let mut e = Edit::load(&w, "06_Delivery/Planning.md").unwrap();
    set(&mut e, "as_of", "2026-11-03");
    assert!(
        e.preview(&w)
            .unwrap()
            .planning_changes
            .iter()
            .any(|line| line.contains("Time basis changed: 2026-11-02 → 2026-11-03"))
    );
    assert!(
        e.apply(&Target::Property("as_of".into()), "2026-2-3")
            .is_err()
    );
    set(&mut e, "as_of", "");
    assert!(
        e.preview(&w)
            .unwrap()
            .warnings
            .iter()
            .any(|s| s.contains("Forecast unavailable"))
    );
    save(&w, &e);
    assert!(planning::calculate(&w).is_err());
    let mut e = Edit::load(&w, "06_Delivery/Iterations.md").unwrap();
    e.apply(&Target::RemoveRow(0, 0), "").unwrap();
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("missing Sprint 1")
    );
}

#[test]
fn pbi_status_and_remaining_estimates_use_actual_readiness_inputs() {
    let (_d, w) = fixture();
    let mut e = Edit::load(&w, "05_Backlog/PBI-1.md").unwrap();
    set(&mut e, "title", "Updated synthetic enabler");
    let preview = e.preview(&w).unwrap();
    assert!(preview.content.contains("sprint: null"));
    let mut cancelled = e.clone();
    set(&mut cancelled, "delivery_status", "cancelled");
    set(&mut cancelled, "sprint", "1");
    assert!(cancelled.preview(&w).is_ok());
    set(&mut e, "delivery_status", "ready");
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("READINESS_RECORD")
    );
    set(&mut e, "ready_by", "Synthetic team");
    set(&mut e, "ready_at", "2026-11-02");
    set(&mut e, "readiness_evidence", "[[00_Governance/Project]]");
    save(&w, &e);
    let mut e = Edit::load(&w, "05_Backlog/PBI-1.md").unwrap();
    set(&mut e, "sprint", "1");
    let mut retyped = e.clone();
    set(&mut retyped, "work_type", "bug");
    assert!(
        retyped
            .preview(&w)
            .unwrap_err()
            .to_string()
            .contains("Work type cannot change")
    );
    set(&mut e, "delivery_status", "in_progress");
    assert!(e.preview(&w).is_err());
    row(&mut e, 0, &["Backend", "1", "2", "3"]);
    assert!(e.preview(&w).unwrap_err().to_string().contains("remaining"));
    row(&mut e, 1, &["Backend", "1", "1", "2"]);
    save(&w, &e);
    assert!(
        w.read("05_Backlog/PBI-1.md")
            .unwrap()
            .contains("custom_annotation: \"preserved\"")
    );
    let forecast = planning::calculate(&w).unwrap();
    assert_eq!(forecast.items[0].original, Some(2.));
    assert!((forecast.items[0].remaining.unwrap() - 7. / 6.).abs() < 1e-9);
}

#[test]
fn feature_readiness_and_done_require_the_pinned_baseline_and_passing_run() {
    let (_d, w) = fixture();
    let asset = "01_Sources/Assets/fixture.txt";
    workspace::atomic_write(&w.path(asset).unwrap(), b"Rule").unwrap();
    put(
        &w,
        "01_Sources/Notes/SOURCE-1.md",
        json!({"id":"SOURCE-1","type":"source","title":"Fixture","asset":asset,"sha256":workspace::hash(b"Rule")}),
        "# Rule",
    );
    put(
        &w,
        "01_Sources/Evidence/EVD-1.md",
        json!({"id":"EVD-1","type":"evidence","title":"Fixture evidence","source_id":"SOURCE-1","source_sha256":workspace::hash(b"Rule"),"locator":"line 1"}),
        "# Evidence",
    );
    put(
        &w,
        "04_Requirements/BRD-1.md",
        json!({"id":"BRD-1","type":"brd","title":"Fixture BRD"}),
        "# BRD",
    );
    put(
        &w,
        "04_Requirements/PRD/PRD-1.md",
        json!({"id":"PRD-1","type":"prd","owner":"Fixture actor","contexts":["test"],"evidence":["[[EVD-1]]"],"parents":["[[BRD-1]]"],"title":"Synthetic PRD","language":"en","version":1,"doc_status":"draft"}),
        "# Synthetic PRD",
    );
    put(
        &w,
        "04_Requirements/REQ-1.md",
        json!({"id":"REQ-1","type":"requirement","owner":"Fixture actor","contexts":["test"],"evidence":["[[EVD-1]]"],"parents":["[[PRD-1]]"],"title":"Synthetic requirement","language":"en","version":1,"doc_status":"draft"}),
        "# Synthetic requirement",
    );
    put(
        &w,
        "08_Verification/Cases/TC-1.md",
        json!({"id":"TC-1","type":"testcase","title":"Synthetic case","language":"en","requirements":["[[04_Requirements/REQ-1]]"]}),
        "# Synthetic case",
    );
    let mut e = Edit::load(&w, "05_Backlog/PBI-1.md").unwrap();
    set(&mut e, "work_type", "feature");
    set(&mut e, "origins", "");
    set(&mut e, "parents", "[[04_Requirements/PRD/PRD-1]]");
    set(&mut e, "satisfies", "[[04_Requirements/REQ-1]]");
    put(
        &w,
        "04_Requirements/PRD/PRD-2.md",
        json!({"id":"PRD-2","type":"prd","title":"Other","version":1}),
        "# Other",
    );
    set(&mut e, "parents", "PRD-2");
    assert!(e.preview(&w).unwrap_err().to_string().contains("disagree"));
    set(&mut e, "parents", "");
    set(&mut e, "depends_on", "PBI-1");
    assert!(e.preview(&w).is_err());
    set(&mut e, "depends_on", "");
    e.preview(&w).unwrap();
    set(&mut e, "parents", "[[04_Requirements/PRD/PRD-1]]");
    set(&mut e, "delivery_status", "ready");
    set(&mut e, "ready_by", "Synthetic team");
    set(&mut e, "ready_at", "2026-11-02");
    set(&mut e, "readiness_evidence", "[[00_Governance/Project]]");
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("EXECUTION_BASELINE")
    );
    baselines::capture(
        &Records::load(&w).unwrap(),
        "BASE-TEST",
        &["PRD-1".into(), "REQ-1".into(), "LANG-test".into()],
    )
    .unwrap();
    let (_, sha) = baselines::load(&w, "BASE-TEST").unwrap();
    put(
        &w,
        "07_Decisions/DEC-BASE.md",
        json!({"id":"DEC-BASE","type":"decision","title":"Synthetic approval fixture","language":"en","decision_type":"baseline_approval","baseline_id":"BASE-TEST","baseline_sha256":sha,"workflow_status":"accepted","decided_by":"Synthetic fixture actor","decided_at":"2026-11-02T08:00:00Z","decision_evidence":["[[00_Governance/Project]]"]}),
        "# Synthetic approval fixture",
    );
    set(&mut e, "baseline_id", "BASE-TEST");
    save(&w, &e);
    let mut e = Edit::load(&w, "05_Backlog/PBI-1.md").unwrap();
    set(&mut e, "delivery_status", "done");
    assert!(e.preview(&w).is_err());
    let req = records::read(&w, "04_Requirements/REQ-1.md").unwrap();
    let mut run = json!({"id":"TR-1","type":"test_run","title":"Synthetic test run","language":"en","result":"passed","cases":["[[08_Verification/Cases/TC-1]]"],"requirement_versions":[records::fingerprint(&req).unwrap()],"executed_at":"2026-11-02T09:00:00Z","executed_by":"Synthetic test actor","environment":"fixture","build":"fixture-sha","evidence":["[[00_Governance/Project]]"],"simulation":true});
    put(
        &w,
        "08_Verification/TR-1.md",
        run.clone(),
        "# Synthetic test run",
    );
    set(&mut e, "acceptance_evidence", "[[08_Verification/TR-1]]");
    set(&mut e, "dod_evidence", "[[00_Governance/Project]]");
    set(&mut e, "ac_coverage", "AC-01=TC-1");
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("DONE_TEST_RESULTS")
    );
    run["simulation"] = json!(false);
    put(&w, "08_Verification/TR-1.md", run, "# Synthetic test run");
    let case = "08_Verification/Cases/TC-1.md";
    let original = w.read(case).unwrap();
    let run_path = "08_Verification/TR-1.md";
    let history = w.read(run_path).unwrap();
    let (mut meta, body) = workspace::parse_note(&original).unwrap();
    let pbi = "05_Backlog/PBI-1.md";
    meta["sources"] = json!([{"resource":pbi,"sha256":workspace::hash(b"other scope")}]);
    put(&w, case, meta, &body);
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("DONE_SOURCE_REVIEW")
    );
    assert_eq!(w.read(run_path).unwrap(), history);
    assert_eq!(baselines::load(&w, "BASE-TEST").unwrap().1, sha);
    workspace::atomic_write(&w.path(case).unwrap(), original.as_bytes()).unwrap();
    save(&w, &e);
}

#[test]
fn decision_and_risk_creation_preserve_language_and_require_outcome_evidence() {
    let (_d, w) = fixture();
    let mut decision = Edit::create(&w, "decision").unwrap();
    set(&mut decision, "id", "DEC-NEW-TEST");
    set(&mut decision, "title", "Synthetic decision");
    decision
        .apply(&Target::Body, "# Synthetic decision\n\nSupplied outcome.")
        .unwrap();
    set(&mut decision, "workflow_status", "accepted");
    assert!(decision.preview(&w).is_err());
    set(&mut decision, "decided_by", "Synthetic actor");
    set(&mut decision, "decided_at", "2026-11-02");
    set(
        &mut decision,
        "decision_evidence",
        "[[00_Governance/Project]]",
    );
    save(&w, &decision);
    assert!(Edit::load(&w, "07_Decisions/DEC-NEW-TEST.md").is_err());
    put(
        &w,
        "00_Governance/Settings.md",
        json!({"type":"project_settings","title":"Settings","document_language":"zh-TW","agent_language":"en","language":"en"}),
        "# Settings",
    );
    let mut risk = Edit::create(&w, "risk").unwrap();
    set(&mut risk, "id", "RISK-TEST");
    set(&mut risk, "title", "合成測試風險");
    risk.apply(
        &Target::Body,
        "# 合成測試風險\n\n測試資料，不代表實際事件。",
    )
    .unwrap();
    set(&mut risk, "workflow_status", "closed");
    assert!(risk.preview(&w).is_err());
    set(&mut risk, "evidence", "[[00_Governance/Project]]");
    save(&w, &risk);
    assert!(
        w.read("07_Decisions/RISK-TEST.md")
            .unwrap()
            .contains("language: \"zh-TW\"")
    );
    assert!(Edit::load(&w, "80_Templates/Risk.md").is_err());
}

#[test]
fn stale_document_or_evidence_changes_invalidate_review_and_cannot_overwrite() {
    let (_d, w) = fixture();
    let mut e = Edit::load(&w, "05_Backlog/PBI-1.md").unwrap();
    set(&mut e, "title", "Changed title");
    let reviewed = e.preview(&w).unwrap();
    let question = w.read("07_Decisions/QUESTION-1.md").unwrap();
    workspace::atomic_write(
        &w.path("07_Decisions/QUESTION-1.md").unwrap(),
        format!("{question}\nNew information.\n").as_bytes(),
    )
    .unwrap();
    assert!(e.save(&w, &reviewed).is_err());
    assert!(
        w.read("05_Backlog/PBI-1.md")
            .unwrap()
            .contains("Synthetic enabler")
    );
    let refreshed = e.preview(&w).unwrap();
    let original = w.read("05_Backlog/PBI-1.md").unwrap();
    workspace::atomic_write(
        &w.path("05_Backlog/PBI-1.md").unwrap(),
        format!("{original}\nExternal edit.\n").as_bytes(),
    )
    .unwrap();
    assert!(e.save(&w, &refreshed).is_err());
    assert!(
        w.read("05_Backlog/PBI-1.md")
            .unwrap()
            .contains("External edit.")
    );
    assert!(Edit::load(&w, "../outside.md").is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            w.path("05_Backlog/PBI-1.md").unwrap(),
            w.path("05_Backlog/LINK.md").unwrap(),
        )
        .unwrap();
        assert!(Edit::load(&w, "05_Backlog/LINK.md").is_err());
    }
}

#[test]
fn scheduling_reviews_capacity_and_deadline_changes_before_any_write() {
    let (_d, w) = fixture();
    let mut periods = Edit::load(&w, schedule::ITERATIONS).unwrap();
    row(
        &mut periods,
        0,
        &["2", "2026-11-16", "2026-11-27", "Synthetic next iteration"],
    );
    save(&w, &periods);
    let mut people = Edit::load(&w, schedule::PEOPLE).unwrap();
    row(
        &mut people,
        0,
        &[
            "Fixture person",
            "Backend",
            "2",
            "PROJECT-TEST",
            "0.1",
            "10",
            "0",
            "0.8",
            "0.1",
        ],
    );
    save(&w, &people);
    let mut pbi = Edit::load(&w, "05_Backlog/PBI-1.md").unwrap();
    row(&mut pbi, 0, &["Backend", "1", "2", "3"]);
    set(&mut pbi, "sprint", "1");
    set(&mut pbi, "due_date", "2026-11-13");
    save(&w, &pbi);
    let snapshot = schedule::Snapshot::load(&w);
    let doc = &snapshot.items[0];
    let original = w.read(&doc.path).unwrap();
    let proposal = schedule::propose(&w, &doc.path, &doc.hash, Some(2)).unwrap();
    let preview = proposal.preview(&w).unwrap();
    assert_eq!(w.read(&doc.path).unwrap(), original);
    assert!(!w.path("06_Delivery/Plan-Report.md").unwrap().exists());
    assert!(preview.planning_changes.iter().any(|s| s.contains(
        "capacity 0.72, demand 0.00, balance 0.72 → capacity 0.72, demand 2.00, balance -1.28"
    )));
    assert!(
        preview
            .planning_changes
            .iter()
            .any(|s| s.contains("Over capacity: Sprint 2 / Backend by 1.28"))
    );
    assert!(preview.warnings.iter().any(|s| s.contains("PBI-1")));
    let saved = proposal.save(&w, &preview).unwrap();
    assert!(
        w.read(saved.audit_path.as_deref().unwrap())
            .unwrap()
            .contains("Over capacity: Sprint 2")
    );
    let updated = schedule::Snapshot::load(&w);
    assert_eq!(updated.forecast.as_ref().unwrap().items[0].sprint, Some(2));
    assert!(
        updated
            .signals()
            .iter()
            .any(|s| s.contains("exceeds capacity"))
    );
    let doc = &updated.items[0];
    let unscheduled = schedule::propose(&w, &doc.path, &doc.hash, None).unwrap();
    let preview = unscheduled.preview(&w).unwrap();
    assert!(preview.content.contains("sprint: null"));
    assert!(preview.planning_changes.iter().any(|s| {
        s.contains("demand 2.00, balance -1.28 → capacity 0.72, demand 0.00, balance 0.72")
    }));
    assert_eq!(planning::calculate(&w).unwrap().items[0].sprint, Some(2));
}

#[test]
fn scheduling_rejects_stale_items_missing_estimates_and_unrecorded_targets() {
    let (_d, w) = fixture();
    let snapshot = schedule::Snapshot::load(&w);
    let d = &snapshot.items[0];
    assert!(schedule::propose(&w, &d.path, &d.hash, Some(99)).is_err());
    let proposal = schedule::propose(&w, &d.path, &d.hash, Some(1)).unwrap();
    assert!(proposal.preview(&w).is_err());
    assert!(w.read(&d.path).unwrap().contains("sprint: null"));
    let text = w.read(&d.path).unwrap();
    workspace::atomic_write(
        &w.path(&d.path).unwrap(),
        format!("{text}\nExternal change.").as_bytes(),
    )
    .unwrap();
    assert!(
        schedule::propose(&w, &d.path, &d.hash, Some(1))
            .unwrap_err()
            .to_string()
            .contains("changed since")
    );
    let mut closed = Edit::load(&w, &d.path).unwrap();
    set(&mut closed, "delivery_status", "cancelled");
    save(&w, &closed);
    let snapshot = schedule::Snapshot::load(&w);
    let d = &snapshot.items[0];
    assert!(
        schedule::propose(&w, &d.path, &d.hash, None)
            .unwrap_err()
            .to_string()
            .contains("historical")
    );
}

#[test]
fn planning_snapshot_preserves_unknowns_and_never_reads_a_historical_report_as_current() {
    let (_d, w) = fixture();
    put(
        &w,
        "80_Templates/PBI.md",
        json!({"type":"pbi","title":"Template","language":"en"}),
        "# Template",
    );
    let before = w
        .documents()
        .unwrap()
        .into_iter()
        .map(|d| (d.path, d.hash))
        .collect::<Vec<_>>();
    let snapshot = schedule::Snapshot::load(&w);
    assert_eq!(snapshot.items.len(), 1);
    assert_eq!(snapshot.forecast.as_ref().unwrap().items[0].remaining, None);
    assert!(
        snapshot
            .signals()
            .iter()
            .any(|s| s.contains("effort unavailable"))
    );
    assert_eq!(
        before,
        w.documents()
            .unwrap()
            .into_iter()
            .map(|d| (d.path, d.hash))
            .collect::<Vec<_>>()
    );
    let mut config = Edit::load(&w, schedule::PLANNING).unwrap();
    set(&mut config, "as_of", "");
    save(&w, &config);
    put(
        &w,
        "06_Delivery/Plan-Report.md",
        json!({"type":"report","title":"Old synthetic forecast","language":"en"}),
        "# Old synthetic forecast\n\nCapacity: 999.",
    );
    let snapshot = schedule::Snapshot::load(&w);
    assert!(snapshot.forecast.is_none());
    assert_eq!(snapshot.people.len(), 1);
    assert_eq!(snapshot.periods.len(), 1);
    assert_eq!(snapshot.items.len(), 1);
    assert!(snapshot.problems.iter().any(|s| s.contains("as_of")));
    assert!(!snapshot.signals().iter().any(|s| s.contains("999")));
}

#[test]
fn schedule_preview_exposes_dependency_checks_and_rechecks_changed_capacity() {
    let (_d, w) = fixture();
    let original = w.read("05_Backlog/PBI-1.md").unwrap();
    let (mut meta, body) = records::parse_project_note(&original).unwrap();
    meta["id"] = json!("PBI-2");
    put(&w, "05_Backlog/PBI-2.md", meta, &body);
    let mut e = Edit::load(&w, "05_Backlog/PBI-1.md").unwrap();
    set(&mut e, "depends_on", "[[05_Backlog/PBI-2]]");
    row(&mut e, 0, &["Backend", "1", "1", "1"]);
    save(&w, &e);
    let snapshot = schedule::Snapshot::load(&w);
    let d = snapshot
        .items
        .iter()
        .find(|d| d.id.as_deref() == Some("PBI-1"))
        .unwrap();
    let proposal = schedule::propose(&w, &d.path, &d.hash, Some(1)).unwrap();
    let preview = proposal.preview(&w).unwrap();
    assert!(preview.warnings.iter().any(|s| s.contains("PBI-2")));
    let mut allocation = Edit::load(&w, schedule::PEOPLE).unwrap();
    allocation.apply(&Target::Cell(0, 0, 4), "0.5").unwrap();
    save(&w, &allocation);
    assert!(proposal.save(&w, &preview).is_err());
    assert!(w.read(&d.path).unwrap().contains("sprint: null"));
}

#[test]
fn editor_scopes_existing_errors_and_rechecks_dependencies_before_save() {
    let (_dir, w) = fixture();
    let broken = "07_Decisions/Broken.md";
    let copy = "07_Decisions/Other.md";
    for path in [broken, copy] {
        put(
            &w,
            path,
            json!({"id":"COLLISION","type":"decision","title":"Old decision","workflow_status":"draft"}),
            "# Old\n[[Missing]]",
        );
    }
    let mut edit = Edit::create(&w, "risk").unwrap();
    set(&mut edit, "id", "RISK-LOCAL");
    set(&mut edit, "title", "Local risk");
    edit.apply(&Target::Body, "# Local risk\nA location. ^here")
        .unwrap();
    let path = edit.preview(&w).unwrap().path;
    save(&w, &edit);
    let mut edit = Edit::load(&w, &path).unwrap();
    edit.apply(&Target::Body, "# Revised\nA location. ^here")
        .unwrap();
    save(&w, &edit);
    let full = pm_agent::validation::inspect(&w).unwrap();
    assert!(
        full.iter()
            .any(|f| f.code == "DUPLICATE_ID" && f.message == "COLLISION")
    );
    assert!(full.iter().any(|f| f.code == "LINK" && f.file == broken));
    let saved = w.read(&path).unwrap();
    let mut edit = Edit::load(&w, &path).unwrap();
    for body in ["# Broken\n[[Absent]]", "# Related\n[[Broken]]"] {
        edit.apply(&Target::Body, body).unwrap();
        assert!(edit.preview(&w).is_err());
        assert_eq!(w.read(&path).unwrap(), saved);
    }
    put(
        &w,
        "07_Decisions/Reader.md",
        json!({"id":"READER","type":"reference","title":"Reader"}),
        "# Reader\n[[RISK-LOCAL#^here]]",
    );
    edit.apply(&Target::Body, "# Removes the cited block")
        .unwrap();
    let error = edit.preview(&w).unwrap_err().to_string();
    assert!(
        error.contains("Reader.md") && error.contains("LINK"),
        "{error}"
    );
    assert_eq!(w.read(&path).unwrap(), saved);
}

#[test]
fn a_new_filename_cannot_make_an_existing_reference_ambiguous() {
    let (_dir, w) = fixture();
    let mut edit = Edit::create(&w, "risk").unwrap();
    set(&mut edit, "id", "RISK-NEW");
    set(&mut edit, "title", "New risk");
    edit.apply(&Target::Body, "# New risk").unwrap();
    let reviewed = edit.preview(&w).unwrap();
    put(
        &w,
        "02_Domain/RISK-NEW.md",
        json!({"id":"DOMAIN-OTHER","type":"reference","title":"Other"}),
        "# Existing note with a different ID",
    );
    put(
        &w,
        "07_Decisions/Reader.md",
        json!({"id":"READER","type":"reference","title":"Reader"}),
        "# Reader\n[[RISK-NEW]]",
    );
    let error = edit.save(&w, &reviewed).err().unwrap().to_string();
    assert!(
        error.contains("Reader.md") && error.contains("ambiguous link"),
        "{error}"
    );
    assert!(!w.path(&reviewed.path).unwrap().exists());
    assert!(!w.path("90_Agent/Runs").unwrap().exists());
}

#[test]
fn deleted_reference_and_invalid_settings_reject_reviewed_create() {
    let (_dir, w) = fixture();
    let cited = "07_Decisions/Cited.md";
    let create_source = || {
        put(
            &w,
            cited,
            json!({"id":"CITED","type":"reference","title":"Cited"}),
            "# Source",
        )
    };
    create_source();
    let mut edit = Edit::create(&w, "risk").unwrap();
    set(&mut edit, "id", "RISK-CITED");
    set(&mut edit, "title", "Cited risk");
    edit.apply(&Target::Body, "# Risk\n[Cited](./Cited.md)")
        .unwrap();
    let preview = edit.preview(&w).unwrap();
    std::fs::remove_file(w.path(cited).unwrap()).unwrap();
    let err = edit.save(&w, &preview).err().unwrap().to_string();
    assert!(err.contains("LINK") && err.contains("Cited"), "{err}");
    assert!(!w.path(&preview.path).unwrap().exists());

    create_source();
    let preview = edit.preview(&w).unwrap();
    put(
        &w,
        "00_Governance/Settings.md",
        json!({"type":"settings","title":"Settings","document_language":"en","agent_language":"invalid"}),
        "# Settings",
    );
    assert!(edit.save(&w, &preview).is_err());
    assert!(!w.path(&preview.path).unwrap().exists());
}

#[test]
fn local_properties_failure_blocks_references_but_not_independent_writes() {
    let (_dir, w) = fixture();
    let bad = "07_Decisions/Existing-note.md";
    workspace::atomic_write(
        &w.path(bad).unwrap(),
        b"---\nid: OTHER\ntype: decision\ntitle: Other\ncustom:\n  nested: true\n---\n# Other",
    )
    .unwrap();
    let mut edit = Edit::create(&w, "risk").unwrap();
    set(&mut edit, "id", "RISK-LOCAL");
    set(&mut edit, "title", "Local");
    edit.apply(&Target::Body, "# Independent").unwrap();
    save(&w, &edit);
    assert!(
        pm_agent::validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.file == bad && f.code == "PROPERTIES")
    );
    let mut edit = Edit::load(&w, "07_Decisions/RISK-LOCAL.md").unwrap();
    edit.apply(&Target::Body, "# Related\n[[Existing-note]]")
        .unwrap();
    assert!(edit.preview(&w).is_err());
    put(
        &w,
        "02_Domain/Existing-note.md",
        json!({"id":"OTHER-GOOD","type":"reference","title":"Good"}),
        "# Other",
    );
    assert!(
        edit.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("ambiguous link")
    );
    let mut collision = Edit::create(&w, "risk").unwrap();
    set(&mut collision, "id", "OTHER");
    set(&mut collision, "title", "Collision");
    collision.apply(&Target::Body, "# Collision").unwrap();
    let err = collision.preview(&w).unwrap_err().to_string();
    assert!(err.contains("Duplicate document ID"), "{err}");
    put(
        &w,
        "07_Decisions/Collision.md",
        json!({"id":"OTHER","type":"reference","title":"Collision"}),
        "# Collision",
    );
    assert!(
        pm_agent::validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.code == "DUPLICATE_ID" && f.message == "OTHER")
    );
    workspace::atomic_write(&w.path(bad).unwrap(), b"---\nid: [\n---\n# Opaque").unwrap();
    assert!(edit.preview(&w).is_err());
}

#[test]
fn focused_editor_can_save_unassigned_proposal_but_cannot_mark_it_ready() {
    let (_dir, w) = fixture();
    let path = "05_Backlog/PBI-1.md";
    let mut e = Edit::load(&w, path).unwrap();
    set(&mut e, "owner", "");
    assert!(e.preview(&w).unwrap_err().to_string().contains("OWNERSHIP"));
    let (mut settings, body) =
        workspace::parse_note(&w.read("00_Governance/Settings.md").unwrap()).unwrap();
    settings["clarification_mode"] = json!("delivery-focused");
    put(&w, "00_Governance/Settings.md", settings, &body);
    let preview = e.preview(&w).unwrap();
    assert!(
        preview
            .warnings
            .iter()
            .any(|w| w.contains("DRAFT_OWNER_UNKNOWN"))
    );
    e.save(&w, &preview).unwrap();
    let before = w.read(path).unwrap();
    let mut e = Edit::load(&w, path).unwrap();
    set(&mut e, "delivery_status", "ready");
    assert!(e.preview(&w).unwrap_err().to_string().contains("OWNERSHIP"));
    assert_eq!(w.read(path).unwrap(), before);
}

#[test]
fn assignment_checks_the_candidate_owner_and_prerequisites_on_every_path() {
    let (_dir, w) = fixture();
    let path = "05_Backlog/PBI-1.md";
    let source = "07_Decisions/QUESTION-1.md";
    let citations =
        [json!({"path":source,"sha256":workspace::hash(w.read(source).unwrap().as_bytes())})];
    let (mut meta, body) = workspace::parse_note(&w.read(path).unwrap()).unwrap();
    meta["doc_status"] = json!("draft");
    let body = format!("{}\n| Backend | 1 | 2 | 3 |", body.trim_end());
    for (owner, dependencies, reason) in [
        (json!(null), json!([]), "OWNERSHIP"),
        (
            json!("Fixture person"),
            json!(["PBI-MISSING"]),
            "dependency",
        ),
        (json!("Fixture person"), json!(["PBI-1"]), "Cyclic"),
    ] {
        meta["owner"] = owner;
        meta["depends_on"] = dependencies;
        put(&w, path, meta.clone(), &body);
        let before = w.read(path).unwrap();
        let pin = workspace::hash(before.as_bytes());
        let err = schedule::propose(&w, path, &pin, Some(1)).unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
        let mut edit = Edit::load(&w, path).unwrap();
        set(&mut edit, "sprint", "1");
        assert!(edit.preview(&w).is_err());
        let mut candidate = meta.clone();
        candidate["sprint"] = json!(1);
        let draft = workspace::note(candidate, &body).unwrap();
        let err = w
            .save_draft(path, &draft, Some(&pin), &citations)
            .unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
        assert_eq!(w.read(path).unwrap(), before);
    }
    // The candidate can correct the dependency before assignment.
    let pin = workspace::hash(w.read(path).unwrap().as_bytes());
    meta["depends_on"] = json!([]);
    meta["sprint"] = json!(1);
    let draft = workspace::note(meta.clone(), &body).unwrap();
    let err = w
        .save_draft(path, &draft, Some(&pin), &citations)
        .unwrap_err();
    assert!(err.to_string().contains("confirmed Chat preview"), "{err}");
    assert_eq!(workspace::hash(w.read(path).unwrap().as_bytes()), pin);
    // Correcting the dependency authorizes no Sprint change. Save the
    // correction first, then apply the independent scheduling preview.
    meta["sprint"] = Value::Null;
    let corrected = workspace::note(meta, &body).unwrap();
    let saved = w
        .save_draft(path, &corrected, Some(&pin), &citations)
        .unwrap();
    let proposal = schedule::propose(&w, path, &saved, Some(1)).unwrap();
    let preview = proposal.preview(&w).unwrap();
    assert_eq!(planning::calculate(&w).unwrap().items[0].sprint, None);
    proposal.save(&w, &preview).unwrap();
    assert_eq!(planning::calculate(&w).unwrap().items[0].sprint, Some(1));
}

#[test]
fn unchanged_display_does_not_authorize_save_after_planning_input_drift() {
    let (_dir, w) = fixture();
    let path = "06_Delivery/People.md";
    let original = w.read(path).unwrap();
    let mut edit = Edit::load(&w, path).unwrap();
    edit.apply(&Target::Cell(0, 0, 4), "0.5").unwrap();
    let reviewed = edit.preview(&w).unwrap();
    let locale = "tools/locales/en.json";
    workspace::atomic_write(
        &w.path(locale).unwrap(),
        format!(
            "{}\n",
            std::fs::read_to_string(w.path(locale).unwrap()).unwrap()
        )
        .as_bytes(),
    )
    .unwrap();
    let current = edit.preview(&w).unwrap();
    assert_eq!(reviewed.planning_changes, current.planning_changes);
    assert!(edit.save(&w, &reviewed).is_err());
    assert_eq!(w.read(path).unwrap(), original);
    assert_ne!(
        current.fingerprint().unwrap(),
        reviewed.fingerprint().unwrap()
    );
    let saved = edit.save(&w, &current).unwrap();
    assert!(saved.audit_path.is_some());
    assert!(edit.save(&w, &current).is_err());
    assert_eq!(
        std::fs::read_dir(w.path("90_Agent/Runs").unwrap())
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn interrupted_application_blocks_planning_preview_and_save() {
    let (_dir, w) = fixture();
    let mut edit = Edit::load(&w, schedule::PEOPLE).unwrap();
    edit.apply(&Target::Cell(0, 0, 4), "0.5").unwrap();
    let preview = edit.preview(&w).unwrap();
    workspace::atomic_write(
        &w.path(".pm-agent/planning-scenario-apply.json").unwrap(),
        b"{}",
    )
    .unwrap();
    assert!(format!("{:#}", edit.preview(&w).unwrap_err()).contains("scenario recover"));
    assert!(edit.save(&w, &preview).is_err());
    assert!(planning::calculate(&w).is_err());
}

#[test]
fn unconfigured_periods_allow_pbi_edits_but_recheck_missing_planning_note() {
    let (_dir, w) = fixture();
    let path = "05_Backlog/PBI-1.md";
    let mut edit = Edit::load(&w, path).unwrap();
    set(&mut edit, "title", "Changed during setup");
    let config = w.read(schedule::PLANNING).unwrap();
    std::fs::remove_file(w.path(schedule::PLANNING).unwrap()).unwrap();
    // Configured periods still require a readable Planning note.
    assert!(format!("{:#}", edit.preview(&w).unwrap_err()).contains("Planning.md"));
    for note in [schedule::PEOPLE, schedule::ITERATIONS] {
        let empty = w
            .read(note)
            .unwrap()
            .lines()
            .filter(|line| !line.contains("Fixture person") && !line.contains("Synthetic goal"))
            .collect::<Vec<_>>()
            .join("\n");
        workspace::atomic_write(&w.path(note).unwrap(), empty.as_bytes()).unwrap();
    }
    let reviewed = edit.preview(&w).unwrap();
    let blocked = planning::run(&w, &[]).unwrap();
    assert_eq!(blocked["successful"], false);
    assert_eq!(blocked["reports"], json!([]));
    assert!(
        planning::calculate(&w)
            .unwrap_err()
            .to_string()
            .contains("add periods")
    );
    assert!(
        reviewed
            .warnings
            .iter()
            .any(|s| s.contains("Forecast unavailable") && s.contains("add periods"))
    );
    workspace::atomic_write(&w.path(schedule::PLANNING).unwrap(), config.as_bytes()).unwrap();
    let present = edit.preview(&w).unwrap();
    assert_eq!(present.warnings, reviewed.warnings);
    assert_ne!(
        present.fingerprint().unwrap(),
        reviewed.fingerprint().unwrap()
    );
    assert!(edit.save(&w, &reviewed).is_err());
    std::fs::remove_file(w.path(schedule::PLANNING).unwrap()).unwrap();
    assert!(edit.save(&w, &present).is_err());
    let fresh = edit.preview(&w).unwrap();
    edit.save(&w, &fresh).unwrap();
    assert!(w.read(path).unwrap().contains("Changed during setup"));
}
