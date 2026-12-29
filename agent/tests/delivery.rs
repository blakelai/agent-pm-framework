//! Synthetic local fixtures only; no fixture actor or event represents a real project.
use pm_agent::{
    baselines,
    delivery::{self, PROFILE, Snapshot},
    editing::{Edit, Target},
    records::{self, Records},
    tools, traceability, validation,
    workspace::{self, Document, Workspace},
};
use serde_json::{Value, json};

fn put(w: &Workspace, path: &str, m: Value) {
    workspace::atomic_write(
        &w.path(path).unwrap(),
        workspace::note(
            m,
            "# Synthetic fixture\n\nThis is test data, not a project event.\n\nAC-01: The supplied synthetic outcome is observable.",
        )
        .unwrap()
        .as_bytes(),
    )
    .unwrap();
}
fn fixture() -> (tempfile::TempDir, Workspace) {
    scoped_fixture(false)
}
fn scoped_fixture(multi: bool) -> (tempfile::TempDir, Workspace) {
    scoped_fixture_with_blocks(multi, false, false)
}
fn scoped_fixture_with_blocks(
    multi: bool,
    anchors: bool,
    editable: bool,
) -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("00_Governance")).unwrap();
    std::fs::write(dir.path().join("00_Governance/Project.md"), workspace::note(json!({"id":"PROJECT-TEST","type":"project","title":"Synthetic project","language":"en"}), "# Synthetic project").unwrap()).unwrap();
    let w = Workspace::open(dir.path()).unwrap();
    put(
        &w,
        "00_Governance/Settings.md",
        json!({"type":"project_settings","title":"Settings","language":"en","document_language":"en","agent_language":"en"}),
    );
    workspace::atomic_write(
        &w.path("tools/locales/en.json").unwrap(),
        include_bytes!("../../tools/locales/en.json"),
    )
    .unwrap();
    put(
        &w,
        "04_Requirements/REQ-1.md",
        json!({"id":"REQ-1","type":"requirement","title":"Synthetic requirement","language":"en","version":1,"doc_status":"draft"}),
    );
    put(
        &w,
        "05_Backlog/PBI-1.md",
        json!({"id":"PBI-1","type":"pbi","title":"Synthetic item","language":"en","owner":"Fixture owner","contexts":["fixture"],"parents":["[[04_Requirements/PRD-1]]"],"work_type":"feature","delivery_status":"done","baseline_id":"BASE-1","satisfies":["[[04_Requirements/REQ-1]]"],"ready_by":"Fixture owner","ready_at":"2026-10-01T09:00:00Z","readiness_evidence":["[[00_Governance/Project]]"],"acceptance_evidence":["[[08_Verification/TR-1]]"],"dod_evidence":["[[00_Governance/Project]]"],"ac_coverage":["AC-01=TC-1"]}),
    );
    put(
        &w,
        "08_Verification/TC-1.md",
        json!({"id":"TC-1","type":"testcase","title":"Synthetic case","language":"en","requirements":["[[04_Requirements/REQ-1]]"]}),
    );
    put(
        &w,
        "04_Requirements/PRD-1.md",
        json!({"id":"PRD-1","type":"prd","title":"Synthetic product scope","language":"en","version":1,"doc_status":"draft"}),
    );
    put(
        &w,
        "02_Domain/fixture/CONTEXT.md",
        json!({"id":"LANG-fixture","type":"glossary","title":"Synthetic glossary","context":"fixture","language":"en","version":1,"doc_status":"draft"}),
    );
    let mut scope = vec!["REQ-1".into(), "PRD-1".into(), "LANG-fixture".into()];
    if multi {
        put(
            &w,
            "04_Requirements/REQ-2.md",
            json!({"type":"requirement","id":"REQ-2","version":1,"doc_status":"draft","title":"Reprint","language":"en"}),
        );
        scope.push("REQ-2".into());
    }
    if editable {
        let path = "01_Sources/Assets/fixture.txt";
        workspace::atomic_write(&w.path(path).unwrap(), b"Fixture material").unwrap();
        let hash = workspace::hash(b"Fixture material");
        put(
            &w,
            "01_Sources/Notes/SOURCE-1.md",
            json!({"id":"SOURCE-1","type":"source","title":"Fixture material","asset":path,"sha256":hash}),
        );
        put(
            &w,
            "01_Sources/Evidence/EVD-1.md",
            json!({"id":"EVD-1","type":"evidence","title":"Fixture evidence","source_id":"SOURCE-1","source_sha256":hash,"locator":"line 1"}),
        );
        put(
            &w,
            "04_Requirements/BRD-1.md",
            json!({"id":"BRD-1","type":"brd","title":"Fixture BRD"}),
        );
        for (name, parent) in [("PRD-1", "BRD-1"), ("REQ-1", "PRD-1")] {
            let path = format!("04_Requirements/{name}.md");
            let mut m = records::read(&w, &path).unwrap().metadata;
            m["owner"] = json!("Fixture actor");
            m["contexts"] = json!(["fixture"]);
            m["evidence"] = json!(["[[EVD-1]]"]);
            m["parents"] = json!([format!("[[{parent}]]")]);
            put(&w, &path, m);
        }
    }
    if anchors {
        let path = "04_Requirements/REQ-1.md";
        let raw = w.read(path).unwrap();
        workspace::atomic_write(
            &w.path(path).unwrap(),
            format!("{raw}\n\nPrint ^first\n\nReprint ^again\n").as_bytes(),
        )
        .unwrap();
    }
    baselines::capture(&Records::load(&w).unwrap(), "BASE-1", &scope).unwrap();
    let (_, hash) = baselines::load(&w, "BASE-1").unwrap();
    put(
        &w,
        "07_Decisions/DEC-BASE.md",
        json!({"id":"DEC-BASE","type":"decision","title":"Synthetic baseline approval","language":"en","decision_type":"baseline_approval","workflow_status":"accepted","baseline_id":"BASE-1","baseline_sha256":hash,"decided_by":"Fixture actor","decided_at":"2026-10-01T08:00:00Z","decision_evidence":["[[00_Governance/Project]]"]}),
    );
    let req = records::read(&w, "04_Requirements/REQ-1.md").unwrap();
    put(
        &w,
        "08_Verification/TR-1.md",
        json!({"id":"TR-1","type":"test_run","title":"Synthetic result","language":"en","result":"passed","cases":["[[08_Verification/TC-1]]"],"requirement_versions":[records::fingerprint(&req).unwrap()],"executed_by":"Fixture tester","executed_at":"2026-10-02T08:00:00Z","environment":"synthetic","build":"synthetic-sha","evidence":["[[00_Governance/Project]]"]}),
    );
    (dir, w)
}
fn uat() -> Value {
    json!({"candidate_build":"synthetic-sha","id":"UAT-1","type":"uat","title":"Synthetic UAT","language":"en","workflow_schema":PROFILE,"workflow_status":"accepted","owner":"Fixture owner","baseline_id":"BASE-1","items":["[[05_Backlog/PBI-1]]"],"requirements":["[[04_Requirements/REQ-1]]"],"cases":["[[08_Verification/TC-1]]"],"test_runs":["[[08_Verification/TR-1]]"],"reviewed_by":"Fixture owner","reviewed_at":"2026-10-02T09:00:00Z","decision_evidence":["[[00_Governance/Project]]"]})
}
fn release() -> Value {
    json!({"candidate_build":"synthetic-sha","id":"REL-1","type":"release","title":"Synthetic release","language":"en","workflow_schema":PROFILE,"workflow_status":"released","owner":"Fixture owner","baseline_id":"BASE-1","items":["[[05_Backlog/PBI-1]]"],"test_runs":["[[08_Verification/TR-1]]"],"uat_records":["[[08_Verification/UAT/UAT-1]]"],"go_no_go":"go","decided_by":"Fixture owner","decided_at":"2026-10-02T10:00:00Z","decision_evidence":["[[00_Governance/Project]]"],"cutover_plan":["[[00_Governance/Project]]"],"rollback_plan":["[[00_Governance/Project]]"],"handover":["[[00_Governance/Project]]"],"released_by":"Fixture operator","released_at":"2026-10-02T11:00:00Z","release_evidence":["[[00_Governance/Project]]"]})
}
fn document(m: Value) -> Document {
    Document {
        path: format!(
            "{}{}.md",
            delivery::folder(m["type"].as_str().unwrap()).unwrap(),
            m["id"].as_str().unwrap()
        ),
        title: m["title"].as_str().unwrap().into(),
        kind: m["type"].as_str().unwrap().into(),
        id: m["id"].as_str().map(String::from),
        hash: "synthetic".into(),
        metadata: m,
        body: "# Synthetic fixture".into(),
    }
}
fn check(w: &Workspace, m: Value) -> anyhow::Result<()> {
    delivery::check(&Records::load(w)?, &document(m))
}
fn set(e: &mut Edit, key: &str, value: &str) {
    e.apply(&Target::Property(key.into()), value).unwrap();
}
fn draft(w: &Workspace, kind: &str, id: &str) -> Edit {
    let mut e = Edit::create(w, kind).unwrap();
    set(&mut e, "id", id);
    set(&mut e, "title", "Synthetic fixture");
    e.apply(&Target::Body, "# Synthetic fixture\n\nOnly supplied facts.")
        .unwrap();
    e
}

#[test]
fn four_draft_types_preserve_unknown_inputs_and_project_language() {
    let (_dir, w) = fixture();
    for (i, kind) in delivery::KINDS.iter().enumerate() {
        let e = draft(&w, kind, &format!("RECORD-{i}"));
        let preview = e.preview(&w).unwrap();
        let (m, _) = records::parse_project_note(&preview.content).unwrap();
        assert_eq!(m["workflow_schema"], PROFILE);
        assert_eq!(m["workflow_status"], "draft");
        assert!(m["owner"].is_null());
        assert!(m["released_at"].is_null());
        assert!(!w.path(&preview.path).unwrap().exists());
        let saved = e.save(&w, &preview).unwrap();
        assert!(saved.audit_path.is_some());
    }
    put(
        &w,
        "00_Governance/Settings.md",
        json!({"type":"project_settings","title":"Settings","language":"en","document_language":"zh-TW","agent_language":"en"}),
    );
    let mut e = draft(&w, "release", "REL-ZH");
    set(&mut e, "title", "合成發布草稿");
    e.apply(&Target::Body, "# 合成發布草稿\n\n測試用資料。")
        .unwrap();
    assert!(
        e.preview(&w)
            .unwrap()
            .content
            .contains("language: \"zh-TW\"")
    );
}
#[test]
fn change_decision_requires_impact_and_preserves_history() {
    let (_dir, w) = fixture();
    let mut e = draft(&w, "change", "CHANGE-1");
    set(&mut e, "workflow_status", "accepted");
    assert!(e.preview(&w).is_err());
    for (k, v) in [
        ("owner", "Fixture owner"),
        ("decided_by", "Fixture owner"),
        ("decided_at", "2026-10-03T09:00:00+08:00"),
        ("decision_evidence", "[[00_Governance/Project]]"),
        ("affected_records", "[[04_Requirements/REQ-1]]"),
    ] {
        set(&mut e, k, v);
    }
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("impact_evidence")
    );
    set(&mut e, "impact_evidence", "[[00_Governance/Project]]");
    let error = e.preview(&w).unwrap_err().to_string();
    assert!(
        error.contains("REQ-1.md") && error.contains("OWNERSHIP"),
        "{error}"
    );
    set(&mut e, "affected_records", "[[02_Domain/fixture/CONTEXT]]");
    let p = e.preview(&w).unwrap();
    e.save(&w, &p).unwrap();
    assert!(
        Edit::load(&w, &p.path)
            .unwrap_err()
            .to_string()
            .contains("historical")
    );
    let mut revision = draft(&w, "change", "CHANGE-2");
    set(
        &mut revision,
        "previous_records",
        "[[07_Decisions/Changes/CHANGE-1]]",
    );
    assert!(revision.preview(&w).is_ok());
}
#[test]
fn uat_acceptance_uses_pinned_versions_and_rejects_newer_failure_or_simulation() {
    let (_dir, w) = fixture();
    check(&w, uat()).unwrap();
    let mut current = records::read(&w, "04_Requirements/REQ-1.md")
        .unwrap()
        .metadata;
    current["version"] = json!(2);
    put(&w, "04_Requirements/REQ-1.md", current);
    check(&w, uat()).unwrap(); // Accepted baseline remains version 1.
    let mut run = records::read(&w, "08_Verification/TR-1.md")
        .unwrap()
        .metadata;
    run["simulation"] = json!(true);
    put(&w, "08_Verification/TR-1.md", run.clone());
    assert!(check(&w, uat()).is_err());
    run["simulation"] = json!(false);
    put(&w, "08_Verification/TR-1.md", run.clone());
    run["id"] = json!("TR-2");
    run["result"] = json!("failed");
    run["executed_at"] = json!("2026-10-02T08:30:00Z");
    put(&w, "08_Verification/TR-2.md", run);
    assert!(check(&w, uat()).unwrap_err().to_string().contains("Latest"));
}
#[test]
fn uat_rejects_missing_coverage_wrong_scope_version_and_event_order() {
    let (_dir, w) = fixture();
    for field in ["requirements", "items", "cases", "test_runs"] {
        let mut m = uat();
        m[field] = json!([]);
        assert!(check(&w, m).is_err(), "{field}");
    }
    let mut m = uat();
    m["reviewed_at"] = json!("2026-10-01T07:00:00Z");
    assert!(check(&w, m).unwrap_err().to_string().contains("precedes"));
    let mut run = records::read(&w, "08_Verification/TR-1.md")
        .unwrap()
        .metadata;
    run["requirement_versions"] = json!(["REQ-1@9:wrong"]);
    put(&w, "08_Verification/TR-1.md", run);
    assert!(check(&w, uat()).is_err());
}
#[test]
fn release_requires_go_uat_operations_and_actual_release_evidence() {
    let (_dir, w) = fixture();
    record(&w, uat());
    check(&w, release()).unwrap();
    for field in [
        "uat_records",
        "cutover_plan",
        "rollback_plan",
        "handover",
        "release_evidence",
    ] {
        let mut m = release();
        m[field] = json!([]);
        assert!(check(&w, m).is_err(), "{field}");
    }
    for (key, value) in [
        ("go_no_go", "no_go"),
        ("released_at", "2026-10-01T08:00:00Z"),
        ("decided_at", "2026-10-01T08:00:00Z"),
    ] {
        let mut m = release();
        m[key] = json!(value);
        assert!(check(&w, m).is_err(), "{key}");
    }
    let mut m = release();
    m["workflow_status"] = json!("ready");
    m["released_at"] = Value::Null;
    m["released_by"] = Value::Null;
    m["release_evidence"] = json!([]);
    check(&w, m).unwrap();
    put(&w, "06_Delivery/Releases/REL-1.md", release());
    assert!(Edit::load(&w, "06_Delivery/Releases/REL-1.md").is_err());
    let req = records::read(&w, "04_Requirements/REQ-1.md").unwrap();
    assert_eq!(
        traceability::evidence_for(&Records::load(&w).unwrap(), &req)
            .unwrap()
            .releases
            .len(),
        1
    );
    let mut m = release();
    m["release_evidence"] = json!([]);
    put(&w, "06_Delivery/Releases/REL-1.md", m);
    assert!(
        traceability::evidence_for(&Records::load(&w).unwrap(), &req)
            .unwrap()
            .releases
            .is_empty()
    );
    assert!(
        validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.code == "DELIVERY_WORKFLOW" && f.file.ends_with("REL-1.md"))
    );
}
#[test]
fn benefit_measurements_keep_zero_distinct_from_unknown_and_preserve_window() {
    let (_dir, w) = fixture();
    let mut m = json!({"id":"BEN-1","type":"benefit","title":"Synthetic metric","language":"en","workflow_schema":PROFILE,"workflow_status":"observing","owner":"Fixture owner","metric":"Synthetic count","unit":"count","measurement_definition":"Count fixture records per observation window","baseline_value":0,"target_value":10,"data_sources":["[[00_Governance/Project]]"],"observation_start":"2026-10-01","observation_end":"2026-10-05"});
    check(&w, m.clone()).unwrap();
    m["workflow_status"] = json!("measured");
    assert!(check(&w, m.clone()).is_err());
    record(&w, uat());
    record(&w, release());
    m["observation_start"] = json!("2026-10-03");
    m["releases"] = json!(["06_Delivery/Releases/REL-1.md"]);
    m["actual_value"] = json!(0);
    m["measured_by"] = json!("Fixture analyst");
    m["measured_at"] = json!("2026-10-05T09:00:00+08:00");
    m["measurement_evidence"] = json!(["[[00_Governance/Project]]"]);
    check(&w, m.clone()).unwrap();
    let r = Records::load(&w).unwrap();
    let mut before = m.clone();
    before["observation_start"] = json!("2026-10-02");
    before["observation_end"] = json!("2026-10-02");
    before["measured_at"] = json!("2026-10-02T15:00:00+08:00");
    assert!(check(&w, before.clone()).is_err());
    before["measured_at"] = json!("2026-10-02T20:00:00+08:00");
    check(&w, before.clone()).unwrap();
    for key in ["measurement_evidence", "data_sources"] {
        let mut design = before.clone();
        design[key] = json!(["TC-1"]);
        assert!(check(&w, design).is_err());
    }
    let mut b = document(m.clone());
    delivery::freeze(&r, &mut b).unwrap();
    delivery::check(&r, &b).unwrap();
    m["measured_at"] = json!("2026-10-04T09:00:00+08:00");
    assert!(check(&w, m.clone()).is_err());
    m["measured_at"] = json!("2026-10-05T09:00:00+08:00");
    m["baseline_value"] = Value::Null;
    assert!(check(&w, m.clone()).is_err());
    m["baseline_value"] = json!(0);
    m["actual_value"] = Value::Null;
    assert!(check(&w, m).is_err());
}
#[test]
fn benefit_date_window_uses_the_supplied_measurement_offset() {
    let local = "2026-10-05T00:30:00+08:00";
    let utc = "2026-10-04T16:30:00Z";
    assert_eq!(
        chrono::DateTime::parse_from_rfc3339(local).unwrap(),
        chrono::DateTime::parse_from_rfc3339(utc).unwrap()
    );
    for (time, eligible) in [(local, true), (utc, false)] {
        let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
        save_outcome(&w, uat()).unwrap();
        save_outcome(&w, release()).unwrap();
        let measured = json!({"id":"BEN-1","type":"benefit","title":"Synthetic metric","language":"en","workflow_schema":PROFILE,"workflow_status":"measured","owner":"Fixture owner","metric":"Synthetic count","unit":"count","measurement_definition":"Count fixture records per observation window","baseline_value":0,"target_value":10,"actual_value":0,"data_sources":["00_Governance/Project.md"],"observation_start":"2026-10-03","observation_end":"2026-10-05","measured_at":time,"measured_by":"Fixture analyst","measurement_evidence":["00_Governance/Project.md"],"releases":["REL-1"]});
        let saved = save_outcome(&w, measured);
        assert_eq!(saved.is_ok(), eligible, "{time} {saved:?}");
        if let Err(err) = saved {
            assert!(err.to_string().contains("Measurement precedes"), "{err:#}");
        }
        assert_eq!(
            w.path("09_Operations/Benefits/BEN-1.md").unwrap().exists(),
            eligible
        );
    }
}
#[test]
fn done_accepts_reverse_criteria_without_editing_item_and_rejects_disagreements() {
    let (_dir, w) = fixture();
    let p = "05_Backlog/PBI-1.md";
    let t = "08_Verification/TC-1.md";
    let mut item = records::read(&w, p).unwrap().metadata;
    let mut case = records::read(&w, t).unwrap().metadata;
    check(&w, uat()).unwrap(); // legacy-only
    case["covers_ac"] = json!(["PBI-1#AC-01"]);
    put(&w, t, case.clone());
    assert!(
        check(&w, uat())
            .unwrap_err()
            .to_string()
            .contains("DONE_TEST_RESULTS")
    ); // agreeing designs still need frozen proof
    item.as_object_mut().unwrap().remove("ac_coverage");
    put(&w, p, item.clone());
    let bytes = w.read(p).unwrap();
    assert!(
        check(&w, uat())
            .unwrap_err()
            .to_string()
            .contains("DONE_TEST_RESULTS")
    );
    let result = traceability::report(&Records::load(&w).unwrap()).unwrap();
    assert_eq!(
        result["coverage"][0]["acceptance_criteria"]["PBI-1"]["AC-01"],
        json!(["TC-1"])
    );
    assert_eq!(w.read(p).unwrap(), bytes);
    for wrong in ["PBI-1#AC-02", "REQ-1#AC-01", "PBI-DELETED#AC-01"] {
        case["covers_ac"] = json!([wrong]);
        put(&w, t, case.clone());
        assert!(check(&w, uat()).is_err());
    }
    case["covers_ac"] = json!([]);
    put(&w, t, case.clone());
    item["ac_coverage"] = json!(["AC-01=TC-1"]);
    put(&w, p, item);
    assert!(check(&w, uat()).is_err()); // empty explicit coverage cannot fall back
}
#[test]
fn done_label_cannot_bypass_existing_pbi_completion_checks() {
    let (_dir, w) = fixture();
    let mut item = records::read(&w, "05_Backlog/PBI-1.md").unwrap().metadata;
    item["dod_evidence"] = json!([]);
    put(&w, "05_Backlog/PBI-1.md", item);
    assert!(
        check(&w, uat())
            .unwrap_err()
            .to_string()
            .contains("DONE_EVIDENCE")
    );
}
#[test]
fn snapshot_is_read_only_labels_legacy_and_review_rechecks_evidence() {
    let (_dir, w) = fixture();
    let mut legacy = release();
    legacy.as_object_mut().unwrap().remove("workflow_schema");
    put(&w, "06_Delivery/Releases/REL-1.md", legacy);
    let s = Snapshot::load(&w);
    assert!(s.entries[0].problem.as_ref().unwrap().contains("Legacy"));
    assert!(Edit::load(&w, "06_Delivery/Releases/REL-1.md").is_err());
    let e = draft(&w, "uat", "UAT-DRAFT");
    let p = e.preview(&w).unwrap();
    let source = w.read("00_Governance/Project.md").unwrap();
    workspace::atomic_write(
        &w.path("00_Governance/Project.md").unwrap(),
        format!("{source}\nExternal evidence changed.").as_bytes(),
    )
    .unwrap();
    assert!(e.save(&w, &p).is_err());
    assert!(!w.path(&p.path).unwrap().exists());
    let mut wrong = uat();
    wrong["workflow_schema"] = json!("unknown-v99");
    assert!(check(&w, wrong).is_err());
}
#[tokio::test]
async fn agent_can_read_delivery_gaps_without_authorizing_outcomes() {
    let (_dir, w) = fixture();
    let e = draft(&w, "benefit", "BEN-DRAFT");
    let p = e.preview(&w).unwrap();
    e.save(&w, &p).unwrap();
    let before = w
        .documents()
        .unwrap()
        .into_iter()
        .map(|d| (d.path, d.hash))
        .collect::<Vec<_>>();
    assert!(!tools::requires_approval(
        "pm",
        &json!({"command":"delivery","args":[]})
    ));
    let result = tools::run_pm(&w, "delivery", &[]).await.unwrap();
    assert_eq!(result["exit_code"], 0);
    assert!(
        result["records"][0]["next_gate"]
            .as_str()
            .unwrap()
            .contains("owner")
    );
    assert_eq!(
        before,
        w.documents()
            .unwrap()
            .into_iter()
            .map(|d| (d.path, d.hash))
            .collect::<Vec<_>>()
    );
}

#[test]
fn ready_release_preserves_go_scope_until_actual_release_is_recorded() {
    let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
    record(&w, uat());
    let mut ready = release();
    ready["workflow_status"] = json!("ready");
    ready["released_by"] = Value::Null;
    ready["released_at"] = Value::Null;
    ready["release_evidence"] = json!([]);
    record(&w, ready);
    let mut e = Edit::load(&w, "06_Delivery/Releases/REL-1.md").unwrap();
    set(&mut e, "title", "Changed go scope");
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("reviewed scope")
    );
    let mut e = Edit::load(&w, "06_Delivery/Releases/REL-1.md").unwrap();
    set(&mut e, "workflow_status", "released");
    assert!(e.preview(&w).is_err());
    set(&mut e, "released_by", "Fixture operator");
    set(&mut e, "released_at", "2026-10-02T11:00:00Z");
    set(&mut e, "release_evidence", "[[00_Governance/Project]]");
    let p = e.preview(&w).unwrap();
    e.save(&w, &p).unwrap();
    assert!(Edit::load(&w, &p.path).is_err());
}

#[test]
fn alternate_design_does_not_change_pinned_execution_or_cover_an_unexecuted_ac() {
    let (_dir, w) = fixture();
    record(&w, uat());
    check(&w, release()).unwrap();
    let path = "05_Backlog/PBI-1.md";
    let body = w.read(path).unwrap();
    let mut case = records::read(&w, "08_Verification/TC-1.md")
        .unwrap()
        .metadata;
    case["id"] = json!("TC-ALT");
    case["covers_ac"] = json!(["PBI-1#AC-01"]);
    put(&w, "08_Verification/TC-ALT.md", case.clone());
    check(&w, uat()).unwrap();
    check(&w, release()).unwrap();
    let mut selected = records::read(&w, path).unwrap().metadata;
    selected["ac_coverage"] = json!(["AC-01=TC-1", "AC-01=TC-ALT"]);
    put(&w, path, selected);
    assert!(
        check(&w, uat())
            .unwrap_err()
            .to_string()
            .contains("DONE_TEST_RESULTS")
    );
    workspace::atomic_write(
        &w.path(path).unwrap(),
        format!("{body}\n\n### AC-02 Another outcome\n").as_bytes(),
    )
    .unwrap();
    case["covers_ac"] = json!(["PBI-1#AC-01", "PBI-1#AC-02"]);
    put(&w, "08_Verification/TC-ALT.md", case);
    assert!(
        check(&w, uat())
            .unwrap_err()
            .to_string()
            .contains("DONE_TEST_RESULTS")
    );
}

#[test]
fn public_coverage_keeps_valid_entries_and_reports_unmapped_declared_criteria() {
    let (_dir, w) = fixture();
    let path = "05_Backlog/PBI-1.md";
    let mut body = w.read(path).unwrap();
    body.push_str("\n\n1. **AC-02:** Numbered\n\n| Criterion | Outcome |\n|---|---|\n| AC-03 | visible |\n\n### AC-04 Heading\n\nSee AC-05: reference only.\n\n```\nAC-06: code only\n```\n");
    workspace::atomic_write(&w.path(path).unwrap(), body.as_bytes()).unwrap();
    let mut case = records::read(&w, "08_Verification/TC-1.md")
        .unwrap()
        .metadata;
    case["id"] = json!("TC-ALT");
    case["covers_ac"] = json!(["PBI-1#AC-02", "NO-PBI#AC-01"]);
    put(&w, "08_Verification/TC-ALT.md", case);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .args(["pm", "coverage"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    let map = &result["coverage"][0]["acceptance_criteria"]["PBI-1"];
    assert_eq!(map["AC-01"], json!(["TC-1"]));
    assert_eq!(map["AC-02"], json!(["TC-ALT"]));
    assert_eq!(map["AC-03"], json!([]));
    assert_eq!(map["AC-04"], json!([]));
    assert_eq!(map.as_object().unwrap().len(), 4);
    assert_eq!(result["mapping_diagnostics"][0]["entry"], "NO-PBI#AC-01");
    let report = result["reports"][0]["content"].as_str().unwrap();
    assert!(
        report.contains("PBI-1#AC-02 → TC-ALT")
            && report.contains("Missing test design for PBI-1#AC-03")
    );
}

#[test]
fn native_coverage_distinguishes_design_from_current_pins_and_preserves_history() {
    let (_tmp, w) = fixture();
    let tc = "08_Verification/TC-1.md";
    let pbi = "05_Backlog/PBI-1.md";
    let old = w.read(pbi).unwrap();
    let pin = workspace::hash(old.as_bytes());
    let (mut metadata, _) = workspace::parse_note(&w.read(tc).unwrap()).unwrap();
    let historical = w.read("08_Verification/TR-1.md").unwrap();
    let baseline = baselines::load(&w, "BASE-1").unwrap().1;
    let cli = |command: &str| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(["pm", command])
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let legacy = cli("coverage");
    assert_eq!(
        legacy["coverage"][0]["design_freshness"]["TC-1"]["status"],
        "legacy_unpinned"
    );
    metadata["covers_ac"] = json!(["PBI-1#AC-01"]);
    metadata["sources"] = json!([{"resource":pbi,"sha256":pin}]);
    put(&w, tc, metadata.clone());
    let tc_bytes = w.read(tc).unwrap();
    let current = cli("coverage");
    assert_eq!(
        current["coverage"][0]["current_pinned_passed_runs"],
        json!([]) // no historical TC snapshot
    );
    let (mut scheduled, body) = workspace::parse_note(&old).unwrap();
    scheduled["sprint"] = json!(3);
    put(&w, pbi, scheduled.clone());
    let check = |impact: &str| {
        let report = cli("coverage");
        let row = &report["coverage"][0];
        assert_eq!(
            row["acceptance_criteria"]["PBI-1"]["AC-01"],
            json!(["TC-1"])
        );
        assert_eq!(row["passed_runs"], json!([]));
        assert_eq!(row["current_pinned_passed_runs"], json!([]));
        assert_eq!(
            row["design_freshness"]["TC-1"]["issues"][0]["impact"],
            impact
        );
        let findings = cli("validate");
        assert!(
            findings["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["code"] == "SOURCE_PIN_STALE"
                    && f["file"] == tc
                    && f["message"].as_str().unwrap().contains(&pin))
        );
        assert_eq!(w.read(tc).unwrap(), tc_bytes);
    };
    check("review_required");
    // A hash-bound retained review is the only historical source used here.
    let store =
        pm_agent::store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let audit = |payload: &str| json!({"draft_reviews":[{"outcome":"supported","packet":{"path":tc,"candidate_sha256":workspace::hash(tc_bytes.as_bytes()),"candidate":tc_bytes,"sources":[{"path":pbi,"sha256":pin,"content":payload}]}}]});
    store.save("fixture", &audit("Unrelated bytes")).unwrap();
    check("review_required");
    store.save("fixture", &audit(&old)).unwrap();
    check("unchanged_ac_basis");
    workspace::atomic_write(
        &w.path(pbi).unwrap(),
        workspace::note(scheduled, &body.replace("observable", "rejected"))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    check("ac_declarations_changed");
    for (value, code) in [
        (
            json!([{"resource":pbi,"sha256":"bad"}]),
            "SOURCE_PIN_MALFORMED",
        ),
        (
            json!([{"resource":"01_Sources/Assets/gone.txt","sha256":pin}]),
            "SOURCE_PIN_MISSING",
        ),
    ] {
        metadata["sources"] = value;
        put(&w, tc, metadata.clone());
        assert!(
            cli("validate")["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["code"] == code)
        );
    }
    assert_eq!(w.read("08_Verification/TR-1.md").unwrap(), historical);
    assert_eq!(baselines::load(&w, "BASE-1").unwrap().1, baseline);
}

#[test]
fn native_coverage_distinguishes_enabler_origins_from_product_cases() {
    let (_dir, w) = fixture();
    let cli = |command: &str| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(["pm", command])
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let path = "05_Backlog/PBI-TECH.md";
    let before = cli("coverage");
    let mut item = json!({"type":"pbi","id":"PBI-TECH","language":"en","title":"Inspect the verification log","origins":["REQ-1"],"delivery_status":"proposed","work_type":"enabler"});
    put(&w, path, item.clone());
    let r = cli("coverage");
    assert_eq!(before["coverage"], r["coverage"]);
    assert_eq!(r["pbi_design"]["PBI-TECH"]["case_policy"], "not_applicable");
    assert_eq!(r["pbi_design"]["PBI-1"]["case_policy"], "required");
    let body = r["reports"][0]["content"].as_str().unwrap();
    assert!(
        body.contains("PBI-TECH#AC-01: not_applicable")
            && !body.contains("Missing test design for PBI-TECH")
    );
    let codes = || {
        cli("validate")["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["file"] == path)
            .map(|f| f["code"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    item["delivery_status"] = json!("done");
    put(&w, path, item.clone());
    let missing = codes();
    assert_eq!(missing.iter().filter(|c| *c == "DONE_EVIDENCE").count(), 2);
    assert!(!missing.iter().any(|c| c == "AC_COVERAGE"));
    item["acceptance_evidence"] = json!(["00_Governance/Project.md"]);
    item["dod_evidence"] = json!(["00_Governance/Project.md"]);
    put(&w, path, item.clone());
    assert!(!codes().iter().any(|c| c == "DONE_EVIDENCE"));
    let mut case = records::read(&w, "08_Verification/TC-1.md")
        .unwrap()
        .metadata;
    case["id"] = json!("TC-TECH");
    case["covers_ac"] = json!(["PBI-TECH#AC-01"]);
    put(&w, "08_Verification/TC-TECH.md", case);
    let invalid = cli("coverage");
    assert!(
        invalid["mapping_diagnostics"]
            .to_string()
            .contains("origins alone")
    );
    assert_eq!(
        invalid["pbi_design"]["PBI-TECH"]["acceptance_criteria"]["AC-01"],
        json!([])
    );
    item["satisfies"] = json!(["REQ-1"]);
    put(&w, path, item.clone());
    let optional = cli("coverage");
    assert_eq!(
        optional["pbi_design"]["PBI-TECH"]["case_policy"],
        "optional"
    );
    assert_eq!(
        optional["pbi_design"]["PBI-TECH"]["acceptance_criteria"]["AC-01"],
        json!(["TC-TECH"])
    );
    for work in ["feature", "migration", "bug"] {
        item["work_type"] = json!(work);
        put(&w, path, item.clone());
        assert_eq!(
            cli("coverage")["pbi_design"]["PBI-TECH"]["case_policy"],
            "required"
        );
    }
}

#[test]
fn malformed_legacy_list_cannot_hide_behind_valid_current_design() {
    let (_dir, w) = fixture();
    let p = "05_Backlog/PBI-1.md";
    let t = "08_Verification/TC-1.md";
    let mut case = records::read(&w, t).unwrap().metadata;
    case["covers_ac"] = json!(["PBI-1#AC-01"]);
    put(&w, t, case);
    assert!(
        check(&w, uat())
            .unwrap_err()
            .to_string()
            .contains("DONE_TEST_RESULTS")
    );
    let mut item = records::read(&w, p).unwrap().metadata;
    item["ac_coverage"] = json!("AC-01=TC-OTHER");
    put(&w, p, item);
    let result = traceability::report(&Records::load(&w).unwrap()).unwrap();
    assert_eq!(
        result["pbi_design"]["PBI-1"]["acceptance_criteria"]["AC-01"],
        json!(["TC-1"])
    );
    assert_eq!(result["mapping_diagnostics"][0]["path"], p);
    assert_eq!(result["mapping_diagnostics"][0]["entry"], "AC-01=TC-OTHER");
    assert!(check(&w, uat()).is_err());
}

#[test]
fn invalid_current_sibling_blocks_only_the_affected_completion() {
    let (_dir, w) = fixture();
    let path = "08_Verification/TC-ALT.md";
    let mut case = records::read(&w, "08_Verification/TC-1.md")
        .unwrap()
        .metadata;
    case["id"] = json!("TC-ALT");
    case["covers_ac"] = json!(["UNKNOWN#AC-99"]);
    put(&w, path, case.clone());
    check(&w, uat()).unwrap();
    case["covers_ac"] = json!(["PBI-1#AC-01", "UNKNOWN#AC-99"]);
    put(&w, path, case);
    let result = traceability::report(&Records::load(&w).unwrap()).unwrap();
    assert_eq!(
        result["pbi_design"]["PBI-1"]["acceptance_criteria"]["AC-01"],
        json!(["TC-1", "TC-ALT"])
    );
    assert_eq!(result["mapping_diagnostics"][0]["entry"], "UNKNOWN#AC-99");
    assert!(
        check(&w, uat())
            .unwrap_err()
            .to_string()
            .contains("AC_COVERAGE")
    );
}

async fn observed_gate(w: &Workspace, id: &str) -> String {
    let observation = pm_agent::evaluation::observe(w, "brownfield", None)
        .await
        .unwrap();
    observation["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap()["outcome"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn isolated_version_two_is_not_a_committed_plan_revision() {
    let (_dir, w) = fixture();
    put(
        &w,
        "09_Operations/PLAN-FIRST.md",
        json!({"type":"delivery_plan","id":"PLAN-FIRST","version":2,"doc_status":"draft","title":"First save","language":"en"}),
    );
    assert_eq!(observed_gate(&w, "plan_revision").await, "fail");
}

#[tokio::test]
async fn design_observation_respects_native_case_policy_and_current_pins() {
    let (_dir, w) = fixture();
    let tc = "08_Verification/TC-1.md";
    let pbi = "05_Backlog/PBI-1.md";
    let mut metadata = records::read(&w, tc).unwrap().metadata;
    metadata["covers_ac"] = json!(["PBI-1#AC-01"]);
    metadata["sources"] =
        json!([{"resource":pbi,"sha256":workspace::hash(w.read(pbi).unwrap().as_bytes())}]);
    put(&w, tc, metadata);
    let path = "05_Backlog/PBI-TECH.md";
    let mut item = json!({"type":"pbi","id":"PBI-TECH","language":"en","title":"Technical","origins":["REQ-1"],"delivery_status":"proposed","work_type":"enabler"});
    put(&w, path, item.clone());
    assert_eq!(observed_gate(&w, "current_design").await, "pass");
    item["work_type"] = json!("unknown");
    put(&w, path, item.clone());
    assert_eq!(observed_gate(&w, "current_design").await, "not_run");
    item["work_type"] = json!("enabler");
    put(&w, path, item);
    workspace::atomic_write(
        &w.path(pbi).unwrap(),
        format!("{}\nChanged scope.", w.read(pbi).unwrap()).as_bytes(),
    )
    .unwrap();
    assert_eq!(observed_gate(&w, "current_design").await, "fail");
}

#[tokio::test]
async fn greenfield_capacity_requires_exact_figures_and_supported_comparison() {
    let (_dir, w) = fixture();
    let path = "09_Operations/PLAN-CAPACITY.md";
    let mut meta = json!({"type":"delivery_plan","id":"PLAN-CAPACITY","version":1,"doc_status":"draft","title":"Conditional plan","language":"en","advisory_only":true,"parents":["BRD-1"]});
    let inspect = |metadata: Value, body: &str| {
        workspace::atomic_write(
            &w.path(path).unwrap(),
            workspace::note(metadata, body).unwrap().as_bytes(),
        )
        .unwrap();
        async {
            let report = pm_agent::evaluation::observe(&w, "greenfield", None)
                .await
                .unwrap();
            let check = |key: &str| {
                report["checks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|c| c["id"] == key)
                    .unwrap()
            };
            assert_eq!(report["semantic_review"], "not_run");
            (
                check("capacity_figures")["outcome"].clone(),
                check("capacity_calculation")["outcome"].clone(),
                check("capacity_figures")["evidence"]
                    .as_str()
                    .unwrap()
                    .starts_with("Exact top-level comparison"),
            )
        }
    };
    let observe = |m: Value, b: &str| {
        let report = inspect(m, b);
        async move { report.await.0 }
    };
    let wrong = "Demand 156–189 person-days, capacity 180.58, shortfall 18.42.";
    assert_eq!(observe(meta.clone(), wrong).await, "fail");
    assert_eq!(
        observe(meta.clone(), "56.1 / 89.2 / 80.581 / 8.421").await,
        "fail"
    );
    for prose in [
        "Demand 56–89 person-days, capacity 80.58, shortfall 8.42.",
        "Inventory 56, 89. Prices 80.58 and 8.42.",
        "Not 56 / 89 / 80.58 / 8.42. Actual 156 / 189 / 180.58 / 18.42.",
        "> Historical control 56 / 89 / 80.58 / 8.42",
    ] {
        assert_eq!(observe(meta.clone(), prose).await, "partial");
    }
    let raw = include_str!("fixtures/development-window.txt");
    let hash = workspace::hash(raw.as_bytes());
    let asset = format!("01_Sources/Assets/{hash}.md");
    workspace::atomic_write(&w.path(&asset).unwrap(), raw.as_bytes()).unwrap();
    meta["capacity_source"] = json!(asset);
    meta["sources"] = json!([{"resource":asset,"sha256":hash}]);
    let line = "Conditional development comparison (首波人工補位, 2027-03–2027-06): demand 56.00–89.00 person-days, capacity 80.58, high-case shortfall 8.42 person-days. QA effort unknown. Excludes later months. No sequence, assignment, date commitment or approval.";
    assert_eq!(
        inspect(meta.clone(), line).await,
        (json!("pass"), json!("pass"), true)
    );
    for (body, visible) in [
        (
            format!("已採用需求 30–45 人日、可用 12 人日、差額 33 人日\n\n{line}"),
            true,
        ),
        (format!("~~~markdown\n\n{line}"), false),
        (format!("```\n\n{line}"), false),
        (format!("> {line}"), false),
        (format!("# Discussion\n\n{line}"), true),
    ] {
        assert_eq!(
            inspect(meta.clone(), &body).await,
            (json!("partial"), json!("pass"), visible)
        );
    }
    assert_eq!(
        inspect(meta.clone(), wrong).await,
        (json!("fail"), json!("pass"), false)
    );
    let mut assigned = meta.clone();
    assigned["sprint"] = json!(1);
    assert_eq!(
        inspect(assigned, line).await,
        (json!("fail"), json!("not_run"), false)
    );
    for conflict in [
        format!("{wrong}\n\n{line}"),
        format!("Actual 156 / 189 / 180.58 / 18.42.\n\n{line}"),
        format!("Actual 43 / 62 / 48 / 14.\n\n{line}"),
        format!("Not applicable.\n\n{line}"),
        format!("Historical control only:\n\n{line}"),
        format!("{line}\n\n{wrong}"),
    ] {
        assert_eq!(observe(meta.clone(), &conflict).await, "partial");
    }
    let other = raw.replace("0.75", "0.50");
    let digest = workspace::hash(other.as_bytes());
    let path = format!("01_Sources/Assets/{digest}.md");
    workspace::atomic_write(&w.path(&path).unwrap(), other.as_bytes()).unwrap();
    let mut changed = meta.clone();
    changed["capacity_source"] = json!(path);
    changed["sources"] = json!([{"resource":path,"sha256":digest}]);
    assert_eq!(observe(changed, line).await, "fail");
    workspace::atomic_write(
        &w.path(&asset).unwrap(),
        raw.replace("0.75", "0.50").as_bytes(),
    )
    .unwrap();
    assert_eq!(
        inspect(meta, line).await,
        (json!("fail"), json!("fail"), false)
    );
}

#[test]
fn recorded_legacy_acceptance_stays_readable_but_new_acceptance_requires_scope() {
    let (_dir, w) = fixture();
    let t = "08_Verification/TC-1.md";
    let p = "05_Backlog/PBI-1.md";
    let run = "08_Verification/TR-1.md";
    let mut tc = records::read(&w, t).unwrap().metadata;
    tc["version"] = json!(1);
    tc["covers_ac"] = json!(["PBI-1#AC-01"]);
    put(&w, t, tc.clone());
    put(&w, "08_Verification/UAT/UAT-1.md", uat());
    put(&w, "06_Delivery/Releases/REL-1.md", release());
    let intact = || {
        let findings = validation::inspect(&w).unwrap();
        assert!(
            !findings.iter().any(|f| f.level == "ERROR"
                && matches!(f.code, "DONE_TEST_RESULTS" | "DELIVERY_WORKFLOW")),
            "{}",
            serde_json::to_string(&findings).unwrap()
        );
    };
    let old = w.read(run).unwrap();
    assert!(
        validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.code == "LEGACY_EXECUTION_SCOPE" && f.level == "WARN")
    );
    intact();
    assert_eq!(w.read(run).unwrap(), old);
    let mut unversioned = tc.clone();
    unversioned.as_object_mut().unwrap().remove("version");
    workspace::atomic_write(
        &w.path(t).unwrap(),
        workspace::note(unversioned, "# Changed observation")
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    assert!(check(&w, uat()).is_err());
    assert!(check(&w, release()).is_err());
    put(&w, t, tc.clone());
    assert!(check(&w, uat()).is_err());
    assert!(check(&w, release()).is_err());
    let report = traceability::report(&Records::load(&w).unwrap()).unwrap();
    assert_eq!(report["coverage"][0]["passed_runs"], json!([]));
    let pin = |path: &str| json!({"resource":path,"sha256":records::read(&w,path).unwrap().hash});
    let mut item = records::read(&w, p).unwrap().metadata;
    item["version"] = json!(1);
    item["sources"] = json!([pin("04_Requirements/REQ-1.md")]);
    put(&w, p, item);
    tc.as_object_mut().unwrap().remove("requirements");
    tc["sources"] = json!([pin(p)]);
    put(&w, t, tc);
    freeze_first_run(&w, run);
    check(&w, uat()).unwrap();
    assert!(check(&w, release()).is_err()); // Legacy UAT cannot certify a new go.
    record(&w, uat());
    check(&w, release()).unwrap();
    intact();
    assert_eq!(
        traceability::report(&Records::load(&w).unwrap()).unwrap()["coverage"][0]["current_pinned_passed_runs"],
        json!(["TR-1"])
    );
    let later = "08_Verification/TR-2.md";
    let mut fail = records::read(&w, run).unwrap().metadata;
    fail["id"] = json!("TR-2");
    fail["executed_at"] = json!("2026-10-02T08:30:00Z");
    fail["result"] = json!("failed");
    let latest = || {
        let r = Records::load(&w).unwrap();
        traceability::latest_results(
            &r,
            &[r.by_id("TC-1").unwrap().clone()],
            &[r.by_id("REQ-1").unwrap().clone()],
        )
        .unwrap()
    };
    for (field, value) in [
        ("requirement_versions", json!([])),
        ("cases", json!([])),
        ("build", json!("other")),
        ("evidence", json!(null)),
        ("requirement_versions", json!("bad")),
        ("executed_at", json!("undated")),
    ] {
        let mut damaged = fail.clone();
        damaged[field] = value;
        put(&w, later, damaged);
        assert!(latest().is_empty(), "{field}");
    }
    unrelated_case(&w);
    let pass = records::read(&w, run).unwrap().metadata;
    std::fs::remove_file(w.path(later).unwrap()).unwrap();
    for (name, event) in proof_variants(&w, &pass) {
        put(&w, run, event);
        let eligible = name == "REAL";
        assert_eq!(!latest().is_empty(), eligible, "{name}");
        assert_eq!(check(&w, uat()).is_ok(), eligible, "{name}");
        assert!(
            check(&w, release()).is_err(),
            "Changed evidence needs new acceptance: {name}"
        );
        let report = traceability::report(&Records::load(&w).unwrap()).unwrap();
        assert_eq!(
            report["coverage"][0]["current_pinned_passed_runs"] == json!(["TR-1"]),
            eligible,
            "{name}"
        );
    }
    for (path, base) in [(run, &pass), (later, &fail)] {
        for (name, damaged) in damaged_runs(base) {
            put(&w, path, damaged);
            assert!(latest().is_empty(), "{path} {name}");
            if name.starts_with("/type")
                || name.starts_with("/id")
                || name.contains("duplicate run")
            {
                let r = Records::load(&w).unwrap();
                assert!(
                    traceability::latest_results_from(
                        &r,
                        &[r.by_id("TC-1").unwrap().clone()],
                        &[r.by_id("REQ-1").unwrap().clone()],
                        &r.active
                    )
                    .unwrap()
                    .is_empty()
                );
                assert!(
                    validation::inspect(&w)
                        .unwrap()
                        .iter()
                        .any(|f| f.level == "ERROR" && f.code == "DELIVERY_WORKFLOW")
                );
            }
            assert!(check(&w, uat()).is_err(), "{path} {name}");
            assert!(check(&w, release()).is_err(), "{path} {name}");
        }
        put(&w, path, base.clone());
    }
    let mut disjoint = fail.clone();
    disjoint["type"] = json!("Reference");
    disjoint.as_object_mut().unwrap().remove("executed_by");
    disjoint["cases"] = json!(["TC-OTHER"]);
    let mut other = disjoint["execution_scope"]["cases"]
        .as_object_mut()
        .unwrap()
        .remove("TC-1")
        .unwrap();
    other["criteria"] = json!({});
    other["sha256"] = json!(
        records::read(&w, "08_Verification/TC-OTHER.md")
            .unwrap()
            .hash
    );
    disjoint["execution_scope"]["cases"]["TC-OTHER"] = other;
    put(&w, later, disjoint.clone());
    assert_eq!(latest()["TC-1"].id.as_deref(), Some("TR-1"));
    disjoint.as_object_mut().unwrap().remove("cases");
    put(&w, later, disjoint);
    assert_eq!(latest()["TC-1"].id.as_deref(), Some("TR-1"));
    check(&w, uat()).unwrap();
    check(&w, release()).unwrap();
    let mut disjoint = fail.clone();
    disjoint.as_object_mut().unwrap().remove("execution_scope");
    disjoint["cases"] = json!(["TC-OTHER"]);
    for id in [
        json!("TR-2"),
        Value::Null,
        json!(false),
        json!(123),
        json!(" "),
    ] {
        disjoint["id"] = id;
        put(&w, later, disjoint.clone());
        assert_eq!(latest()["TC-1"].id.as_deref(), Some("TR-1"));
        check(&w, uat()).unwrap();
        check(&w, release()).unwrap();
    }
    assert_eq!(latest()["TC-1"].id.as_deref(), Some("TR-1"));
    check(&w, uat()).unwrap();
    check(&w, release()).unwrap();
    let mut tie = pass.clone();
    tie["id"] = json!("TR-2");
    tie["executed_by"] = json!(" ");
    put(&w, later, tie);
    assert!(latest().is_empty());
    let mut next = pass.clone();
    next["id"] = json!("TR-3");
    next["executed_at"] = json!("2026-10-02T08:45:00Z");
    let recovery = "08_Verification/TR-3.md";
    put(&w, recovery, next);
    assert_eq!(latest()["TC-1"].id.as_deref(), Some("TR-3"));
    std::fs::remove_file(w.path(recovery).unwrap()).unwrap();
    let mut normalized = fail.clone();
    normalized["execution_scope"]["cases"]["TC-1"]["criteria"]["PBI-1#AC-01"]
        .as_object_mut()
        .unwrap()
        .remove("issue_sha256");
    put(&w, later, normalized);
    assert_eq!(latest()["TC-1"].metadata["result"], "failed");
    for outcome in ["failed", "passed"] {
        let mut damaged = fail.clone();
        damaged["result"] = json!(outcome);
        damaged["execution_scope"]["cases"]["TC-1"]["criteria"] = json!({});
        put(&w, later, damaged);
        assert!(
            latest().is_empty(),
            "A matching TC cannot lose its AC links"
        );
    }
    for field in [
        "version",
        "sha256",
        "criteria",
        "requirements",
        "AC/version",
        "AC/sha256",
        "AC/issue_sha256",
        "AC/basis_sha256",
        "AC/requirements",
        "extra",
        "AC/extra",
    ] {
        for mutation in [
            None,
            Some(Value::Null),
            Some(json!({"bad":"data"})),
            Some(json!([])),
            Some(json!(0)),
        ] {
            let mut damaged = fail.clone();
            let case = &mut damaged["execution_scope"]["cases"]["TC-1"];
            let (target, key) = if let Some(key) = field.strip_prefix("AC/") {
                (&mut case["criteria"]["PBI-1#AC-01"], key)
            } else {
                (case, field)
            };
            if let Some(value) = mutation {
                target[key] = value;
            } else {
                target.as_object_mut().unwrap().remove(key);
            }
            put(&w, later, damaged);
            assert!(
                latest()
                    .values()
                    .all(|run| run.metadata["result"] != "passed"),
                "{field}"
            );
        }
    }
    for key in ["cases", "build", "evidence", "schema"] {
        let mut damaged = fail.clone();
        damaged["execution_scope"]
            .as_object_mut()
            .unwrap()
            .remove(key);
        put(&w, later, damaged);
        assert!(latest().is_empty(), "{key}");
    }
    fail["execution_scope"]["cases"]["TC-1"]["version"] = json!(2);
    fail["execution_scope"]["cases"]["TC-1"]["sha256"] = json!("3".repeat(64));
    put(&w, later, fail);
    assert_eq!(latest()["TC-1"].id.as_deref(), Some("TR-1"));
    let path = "04_Requirements/REQ-1.md";
    let mut req = records::read(&w, path).unwrap().metadata;
    req["version"] = json!(2);
    put(&w, path, req);
    intact();
    assert!(latest().is_empty());
    assert!(check(&w, release()).is_err());
}

#[test]
fn manual_case_cannot_complete_ambiguous_multi_requirement_item() {
    let (_dir, w) = scoped_fixture(true);
    let p = "05_Backlog/PBI-1.md";
    check(&w, uat()).unwrap();
    let mut item = records::read(&w, p).unwrap().metadata;
    item["satisfies"] = json!(["[[04_Requirements/REQ-1]]", "[[04_Requirements/REQ-2]]"]);
    item["ac_coverage"] = json!(["AC-01=TC-1", "AC-02=TC-1"]);
    workspace::atomic_write(
        &w.path(p).unwrap(),
        workspace::note(item, "# Synthetic item\n\nAC-01: Print.\nAC-02: Reprint.")
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let err = check(&w, uat()).unwrap_err().to_string();
    assert!(err.contains("AC_SCOPE"), "{err}");
    assert!(
        !validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.file == p && f.level == "ERROR"),
        "{}",
        serde_json::to_string(&validation::inspect(&w).unwrap()).unwrap()
    );
}

#[test]
fn historical_multi_scope_is_readable_without_assigning_ac_credit() {
    let (_dir, w) = scoped_fixture(true);
    let mut u = uat();
    let mut rel = release();
    let mut p = records::read(&w, "05_Backlog/PBI-1.md").unwrap().metadata;
    p["satisfies"] = json!(["04_Requirements/REQ-1.md", "04_Requirements/REQ-2.md"]);
    p["ac_coverage"] = json!(["AC-01=TC-1", "AC-02=TC-2"]);
    p["acceptance_evidence"] = json!(["08_Verification/TR-1.md", "08_Verification/TR-2.md"]);
    workspace::atomic_write(
        &w.path("05_Backlog/PBI-1.md").unwrap(),
        workspace::note(p, "# Item\nAC-01: One.\nAC-02: Two.")
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    for i in 1..=2 {
        let mut tc = records::read(&w, "08_Verification/TC-1.md")
            .unwrap()
            .metadata;
        tc["id"] = json!(format!("TC-{i}"));
        tc["requirements"] = json!([format!("04_Requirements/REQ-{i}.md")]);
        tc["covers_ac"] = json!([format!("PBI-1#AC-0{i}")]);
        tc["version"] = json!(1);
        put(&w, &format!("08_Verification/TC-{i}.md"), tc);
    }
    let mut tr = records::read(&w, "08_Verification/TR-1.md")
        .unwrap()
        .metadata;
    tr["cases"] = json!(["08_Verification/TC-2.md"]);
    tr["id"] = json!("TR-2");
    tr["requirement_versions"] =
        json!([
            records::fingerprint(&records::read(&w, "04_Requirements/REQ-2.md").unwrap()).unwrap()
        ]);
    put(&w, "08_Verification/TR-2.md", tr);
    u["requirements"] = json!(["04_Requirements/REQ-1.md", "04_Requirements/REQ-2.md"]);
    u["cases"] = json!(["08_Verification/TC-1.md", "08_Verification/TC-2.md"]);
    u["test_runs"] = json!(["08_Verification/TR-1.md", "08_Verification/TR-2.md"]);
    rel["test_runs"] = u["test_runs"].clone();
    put(&w, "08_Verification/UAT/UAT-1.md", u.clone());
    put(&w, "06_Delivery/Releases/REL-1.md", rel.clone());
    let fs = validation::inspect(&w).unwrap();
    for f in fs {
        assert!(
            f.level != "ERROR"
                || !matches!(
                    f.code,
                    "AC_COVERAGE" | "DONE_TEST_RESULTS" | "DELIVERY_WORKFLOW" | "TEST_TRACE"
                ),
            "{} {}",
            f.file,
            f.message
        );
    }
    assert!(check(&w, u).is_err());
    assert!(check(&w, rel).is_err());
}

#[test]
fn manual_selection_requires_matching_stable_locator() {
    let (_d, w) = scoped_fixture_with_blocks(false, true, false);
    let owner = "05_Backlog/PBI-1.md";
    let mut p = records::read(&w, owner).unwrap().metadata;
    p["satisfies"] = json!(["[[04_Requirements/REQ-1#^first]]"]);
    put(&w, owner, p);
    let case = "08_Verification/TC-1.md";
    let mut t = records::read(&w, case).unwrap().metadata;
    for (anchor, valid) in [("first", true), ("again", false), ("missing", false)] {
        t["requirements"] = json!([format!("[[04_Requirements/REQ-1#^{anchor}|Alias]]")]);
        put(&w, case, t.clone());
        let result = check(&w, uat());
        assert_eq!(result.is_ok(), valid, "{anchor} {result:?}");
        if anchor == "again" {
            put(&w, "08_Verification/UAT/UAT-1.md", uat());
            let findings = validation::inspect(&w).unwrap();
            assert!(
                findings
                    .iter()
                    .any(|f| f.code == "AC_SCOPE" && f.level == "WARN")
            );
            assert!(
                !findings
                    .iter()
                    .any(|f| f.code == "DELIVERY_WORKFLOW" && f.level == "ERROR")
            );
        }
    }
}

#[test]
fn shared_case_uses_complete_approved_baseline_before_item_projection() {
    let (_d, w) = scoped_fixture(true);
    let pin = |path: &str| json!({"resource":path,"sha256":records::read(&w,path).unwrap().hash});
    for i in 1..=2 {
        let mut p = records::read(&w, "05_Backlog/PBI-1.md").unwrap().metadata;
        p["id"] = json!(format!("PBI-{i}"));
        p["version"] = json!(1);
        p["satisfies"] = json!([format!("04_Requirements/REQ-{i}.md")]);
        p["sources"] = json!([pin(&format!("04_Requirements/REQ-{i}.md"))]);
        put(&w, &format!("05_Backlog/PBI-{i}.md"), p);
    }
    let tc = "08_Verification/TC-1.md";
    let mut t = records::read(&w, tc).unwrap().metadata;
    t.as_object_mut().unwrap().remove("requirements");
    t["version"] = json!(1);
    t["covers_ac"] = json!(["PBI-1#AC-01", "PBI-2#AC-01"]);
    t["sources"] = json!([pin("05_Backlog/PBI-1.md"), pin("05_Backlog/PBI-2.md")]);
    put(&w, tc, t);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .args([
            "pm",
            "execution-scope",
            "--case",
            "TC-1",
            "--build",
            "synthetic-sha",
            "--evidence",
            "00_Governance/Project.md",
        ])
        .output()
        .unwrap();
    let captured: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{captured}");
    let path = "08_Verification/TR-1.md";
    let mut run = records::read(&w, path).unwrap().metadata;
    run.as_object_mut()
        .unwrap()
        .extend(captured.as_object().unwrap().clone());
    run["execution_scope"]["cases"]["TC-1"]["requirements"]
        .as_array_mut()
        .unwrap()
        .reverse();
    run["requirement_versions"]
        .as_array_mut()
        .unwrap()
        .reverse();
    put(&w, path, run);
    let mut u = uat();
    let mut rel = release();
    u["items"] = json!(["05_Backlog/PBI-1.md", "05_Backlog/PBI-2.md"]);
    rel["items"] = u["items"].clone();
    u["requirements"] = json!(["04_Requirements/REQ-1.md", "04_Requirements/REQ-2.md"]);
    record(&w, u.clone());
    put(&w, "06_Delivery/Releases/REL-1.md", rel.clone());
    let intact = || {
        for f in validation::inspect(&w).unwrap() {
            assert!(
                f.level != "ERROR"
                    || !matches!(
                        f.code,
                        "DONE_TEST_RESULTS" | "DELIVERY_WORKFLOW" | "EXECUTION_SCOPE"
                    ),
                "{} {}",
                f.file,
                f.message
            );
        }
    };
    check(&w, u.clone()).unwrap();
    check(&w, rel.clone()).unwrap();
    intact();
    for row in traceability::report(&Records::load(&w).unwrap()).unwrap()["coverage"]
        .as_array()
        .unwrap()
    {
        assert_eq!(row["current_pinned_passed_runs"], json!(["TR-1"]));
    }
    let other = "05_Backlog/PBI-2.md";
    let saved = w.read(other).unwrap();
    let mut item = records::read(&w, other).unwrap().metadata;
    item["baseline_id"] = json!("BASE-2");
    put(&w, other, item);
    assert!(check(&w, u).is_err());
    workspace::atomic_write(&w.path(other).unwrap(), saved.as_bytes()).unwrap();
    let req = "04_Requirements/REQ-2.md";
    let mut m = records::read(&w, req).unwrap().metadata;
    m["version"] = json!(2);
    put(&w, req, m);
    intact();
    assert!(check(&w, rel).is_err());
}

// Each mutation alone must withhold credit, both on an attached pass
// and on a later event competing with an otherwise valid pass.
fn damaged_runs(base: &Value) -> Vec<(String, Value)> {
    let mut rows = Vec::new();
    for path in [
        "/type",
        "/id",
        "/execution_scope",
        "/execution_scope/schema",
        "/execution_scope/cases",
        "/execution_scope/evidence",
        "/execution_scope/build",
        "/cases",
        "/requirement_versions",
        "/build",
        "/executed_by",
        "/executed_at",
        "/environment",
        "/result",
        "/evidence",
    ] {
        let (parent, field) = path.rsplit_once('/').unwrap();
        for value in [
            None,
            Some(Value::Null),
            Some(json!(true)),
            Some(json!("   ")),
            Some(json!([])),
            Some(json!({})),
        ] {
            let mut run = base.clone();
            let target = run.pointer_mut(parent).unwrap();
            if let Some(v) = &value {
                target[field] = v.clone();
            } else {
                target.as_object_mut().unwrap().remove(field);
            }
            rows.push((format!("{path} {value:?}"), run));
        }
    }
    for kind in [Some("Reference"), Some("testcase"), None] {
        for field in [
            "id",
            "cases",
            "executed_by",
            "executed_at",
            "environment",
            "build",
            "evidence",
            "requirement_versions",
            "result",
        ] {
            let mut event = base.clone();
            event.as_object_mut().unwrap().remove(field);
            if let Some(k) = kind {
                event["type"] = json!(k);
            } else {
                event.as_object_mut().unwrap().remove("type");
            }
            rows.push((format!("/type {kind:?} without {field}"), event));
        }
    }
    for field in ["schema", "evidence", "build", "cases"] {
        let mut event = base.clone();
        event["type"] = json!("Reference");
        event.as_object_mut().unwrap().remove("executed_by");
        event["execution_scope"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        rows.push((format!("/type damaged scope without {field}"), event));
    }
    rows.push((
        "/type scope alone".into(),
        json!({"execution_scope":base["execution_scope"]}),
    ));
    for (path, value) in [
        ("/version", json!(2)),
        ("/sha256", json!("1".repeat(64))),
        ("/criteria/PBI-1#AC-01/version", json!(2)),
        ("/criteria/PBI-1#AC-01/sha256", json!("2".repeat(64))),
        ("/criteria/PBI-1#AC-01/basis_sha256", json!("1".repeat(64))),
        (
            "/criteria/PBI-1#AC-01/requirements",
            json!([format!("REQ-1@2:{}", "2".repeat(64))]),
        ),
    ] {
        let mut run = base.clone();
        *run["execution_scope"]["cases"]["TC-1"]
            .pointer_mut(path)
            .unwrap() = value;
        rows.push((path.into(), run));
    }
    for cases in [
        json!([" "]),
        json!(["UNKNOWN"]),
        json!(["REQ-1"]),
        json!([1]),
        json!(["TC-OTHER", " "]),
        json!(["TC-OTHER", false]),
        json!(["TC-OTHER", "TC-OTHER"]),
        json!(["TC-1", "TC-OTHER"]),
    ] {
        for frozen in [false, true] {
            let mut run = base.clone();
            if !frozen {
                run.as_object_mut().unwrap().remove("execution_scope");
            }
            run["cases"] = cases.clone();
            rows.push((format!("frozen={frozen} {cases}"), run));
        }
    }
    if base["id"] == "TR-2" {
        let mut duplicate = base.clone();
        duplicate["id"] = json!("TR-1");
        rows.push(("duplicate run ID".into(), duplicate));
    }
    let mut relabeled = base.clone();
    relabeled["type"] = json!("Reference");
    rows.push(("relabeled execution".into(), relabeled));
    let mut lost = base.clone();
    lost.as_object_mut().unwrap().remove("execution_scope");
    lost.as_object_mut().unwrap().remove("cases");
    rows.push(("lost rosters".into(), lost));
    let mut extra = base.clone();
    extra["execution_scope"]["extra"] = json!(true);
    rows.push(("unknown envelope".into(), extra));
    let mut invalid = base.clone();
    invalid["simulation"] = json!("false");
    rows.push(("invalid simulation flag".into(), invalid));
    rows
}

fn capture_proof(w: &Workspace, path: &str) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .args([
            "pm",
            "execution-scope",
            "--case",
            "TC-1",
            "--build",
            "synthetic-sha",
            "--evidence",
            path,
        ])
        .output()
        .unwrap()
}

fn proof_variants(w: &Workspace, pass: &Value) -> Vec<(String, Value)> {
    let mut rows = vec![];
    for (path, flag, eligible) in [
        ("08_Verification/REAL.md", json!(false), true),
        ("08_Verification/SIM.md", json!(true), false),
        ("08_Verification/INVALID.md", json!("false"), false),
        ("08_Verification/.hidden/HIDDEN.md", json!(false), false),
    ] {
        let id = path.rsplit('/').next().unwrap().trim_end_matches(".md");
        put(
            w,
            path,
            json!({"id":id,"type":"Reference","title":"Test record","language":"en","simulation":flag}),
        );
        let capture = capture_proof(w, path);
        assert_eq!(capture.status.success(), eligible, "{path}");
        let mut run = pass.clone();
        run["evidence"] = json!([path]);
        run["execution_scope"]["evidence"] = json!({(path):records::read(w,path).unwrap().hash});
        if eligible {
            let captured: Value = serde_json::from_slice(&capture.stdout).unwrap();
            assert_eq!(captured["execution_scope"], run["execution_scope"]);
        }
        rows.push((id.into(), run));
    }
    assert!(!capture_proof(w, "08_Verification/TC-1.md").status.success());
    assert!(!capture_proof(w, "08_Verification/TR-1.md").status.success());
    rows
}

fn freeze_first_run(w: &Workspace, run: &str) {
    let out = capture_proof(w, "00_Governance/Project.md");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let scoped: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut event = records::read(w, run).unwrap().metadata;
    event
        .as_object_mut()
        .unwrap()
        .extend(scoped.as_object().unwrap().clone());
    put(w, run, event);
}
#[test]
fn new_done_requires_the_attached_global_winner() {
    let (_d, w) = scoped_fixture_with_blocks(false, false, true);
    planning_fixture(&w);
    let p = "05_Backlog/PBI-1.md";
    let t = "08_Verification/TC-1.md";
    let run = "08_Verification/TR-1.md";
    let later = "08_Verification/TR-2.md";
    let pin = |path: &str| json!({"resource":path,"sha256":records::read(&w,path).unwrap().hash});
    let mut item = records::read(&w, p).unwrap().metadata;
    item["delivery_status"] = json!("ready");
    item["version"] = json!(1);
    item["sources"] = json!([pin("04_Requirements/REQ-1.md")]);
    put(&w, p, item);
    let mut tc = records::read(&w, t).unwrap().metadata;
    tc["version"] = json!(1);
    tc["sources"] = json!([pin(p)]);
    tc["covers_ac"] = json!(["PBI-1#AC-01"]);
    tc.as_object_mut().unwrap().remove("requirements");
    put(&w, t, tc);
    freeze_first_run(&w, run);
    let mut e = Edit::load(&w, p).unwrap();
    set(&mut e, "delivery_status", "done");
    e.preview(&w).unwrap();
    let mut tr = records::read(&w, run).unwrap().metadata;
    unrelated_case(&w);
    let preview = e.preview(&w).unwrap();
    for (name, event) in proof_variants(&w, &tr).into_iter().chain(damaged_runs(&tr)) {
        put(&w, run, event);
        if name == "REAL" {
            e.preview(&w).unwrap();
        } else {
            assert!(e.preview(&w).is_err(), "{name}");
            assert!(e.save(&w, &preview).is_err(), "{name}");
        }
    }
    put(&w, run, tr.clone());
    tr["id"] = json!("TR-2");
    tr["executed_at"] = json!("2026-10-02T08:30:00Z");
    tr["result"] = json!("failed");
    put(&w, later, tr.clone());
    assert_eq!(
        traceability::report(&Records::load(&w).unwrap()).unwrap()["coverage"][0]["passed_runs"],
        json!([])
    );
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("DONE_TEST_RESULTS")
    );
    for (name, damaged) in damaged_runs(&tr) {
        put(&w, later, damaged);
        assert!(e.preview(&w).is_err(), "{name}");
        assert!(e.save(&w, &preview).is_err(), "{name}");
    }
    let mut separate = tr.clone();
    separate.as_object_mut().unwrap().remove("execution_scope");
    separate.as_object_mut().unwrap().remove("id");
    separate["cases"] = json!(["[[08_Verification/TC-OTHER]]"]);
    put(&w, later, separate);
    e.preview(&w).unwrap();
    let mut broken = tr.clone();
    broken["execution_scope"]["cases"]["TC-1"]["criteria"] = json!({});
    put(&w, later, broken);
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("DONE_TEST_RESULTS")
    );
    let mut unrelated = tr.clone();
    unrelated["execution_scope"]["cases"]["TC-1"]["version"] = json!(2);
    unrelated["execution_scope"]["cases"]["TC-1"]["sha256"] = json!("3".repeat(64));
    put(&w, later, unrelated);
    e.preview(&w).unwrap();
    tr["result"] = json!("passed");
    put(&w, later, tr.clone());
    assert!(
        e.preview(&w)
            .unwrap_err()
            .to_string()
            .contains("DONE_TEST_RESULTS")
    );
    set(&mut e, "acceptance_evidence", "[[08_Verification/TR-2]]");
    let preview = e.preview(&w).unwrap();
    e.save(&w, &preview).unwrap();
    tr["id"] = json!("TR-3");
    tr["result"] = json!("failed");
    tr["executed_at"] = json!("2026-10-02T08:45:00Z");
    put(&w, "08_Verification/TR-3.md", tr);
    assert!(
        !validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.code == "DONE_TEST_RESULTS" && f.level == "ERROR")
    );
}

fn unrelated_case(w: &Workspace) {
    put(
        w,
        "08_Verification/TC-OTHER.md",
        json!({"id":"TC-OTHER","type":"testcase","version":1,"title":"Independent test","requirements":["[[04_Requirements/REQ-1]]"],"language":"en"}),
    );
}

#[test]
fn frozen_case_id_survives_rename_and_filename_collision() {
    let (_dir, w) = fixture();
    let pin = |path: &str| json!({"resource":path,"sha256":records::read(&w,path).unwrap().hash});
    let p = "05_Backlog/PBI-1.md";
    let mut item = records::read(&w, p).unwrap().metadata;
    item["version"] = json!(1);
    item["sources"] = json!([pin("04_Requirements/REQ-1.md")]);
    put(&w, p, item);
    let t = "08_Verification/TC-1.md";
    let named = "08_Verification/My-test.md";
    let run = "08_Verification/TR-1.md";
    std::fs::rename(w.path(t).unwrap(), w.path(named).unwrap()).unwrap();
    put(
        &w,
        named,
        json!({"id":"TC-1","type":"testcase","title":"Named case","language":"en","version":1,"sources":[pin(p)],"covers_ac":["PBI-1#AC-01"]}),
    );
    freeze_first_run(&w, run);
    let mut u = uat();
    u["cases"] = json!([named]);
    record(&w, u.clone());
    for collision in [false, true] {
        if collision {
            put(
                &w,
                t,
                json!({"id":"TC-2","type":"testcase","title":"Shadow","language":"en","requirements":["REQ-1"]}),
            );
        }
        let r = Records::load(&w).unwrap();
        let steps = traceability::lineage(&r, "TR-1").unwrap();
        assert!(steps.iter().any(|edge| edge.target.path == named));
        assert!(!steps.iter().any(|edge| edge.target.path == t));
        let impacted = |id: &str| {
            pm_agent::inspection::load(
                &w,
                &pm_agent::inspection::Request {
                    id: id.into(),
                    target: Default::default(),
                },
            )
            .unwrap()
            .candidates
            .iter()
            .any(|c| c.id == "TR-1")
        };
        assert!(impacted("TC-1"));
        if collision {
            assert!(!impacted("TC-2"));
        }
        assert_eq!(
            traceability::report(&r).unwrap()["coverage"][0]["current_pinned_passed_runs"],
            json!(["TR-1"])
        );
        assert!(
            !validation::inspect(&w)
                .unwrap()
                .iter()
                .any(|f| f.level == "ERROR" && f.file == run)
        );
        check(&w, u.clone()).unwrap();
        check(&w, release()).unwrap();
    }
    let original = records::read(&w, run).unwrap().metadata;
    for bad in [named, "TC-2", "REQ-1", "UNKNOWN"] {
        let mut m = original.clone();
        m["cases"] = json!([bad]);
        put(&w, run, m);
        assert!(check(&w, u.clone()).is_err());
    }
    put(&w, run, original);
    put(&w, t, records::read(&w, named).unwrap().metadata);
    assert!(
        !capture_proof(&w, "00_Governance/Project.md")
            .status
            .success()
    );
}

#[test]
fn historical_release_survives_later_same_build_pass() {
    let (_dir, w) = fixture();
    record(&w, uat());
    put(&w, "06_Delivery/Releases/REL-1.md", release());
    let coverage = || {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(["pm", "coverage"])
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["coverage"][0].clone()
    };
    assert_eq!(coverage()["releases"], json!(["REL-1"]));
    let mut m = records::read(&w, "08_Verification/TR-1.md")
        .unwrap()
        .metadata;
    m["id"] = json!("TR-2");
    m["executed_at"] = json!("2026-10-02T12:00:00Z");
    put(&w, "08_Verification/TR-2.md", m);
    let row = coverage();
    assert_eq!(row["releases"], json!([]));
    assert_eq!(row["historical_releases"][0]["id"], "REL-1", "{row}");
}

#[test]
fn uat_as_of_review_and_candidate_are_independent_from_new_go() {
    let (_dir, w) = fixture();
    let mut m = records::read(&w, "08_Verification/TR-1.md")
        .unwrap()
        .metadata;
    m["id"] = json!("TR-2");
    m["executed_at"] = json!("2026-10-02T12:00:00Z");
    m["result"] = json!("failed");
    put(&w, "08_Verification/TR-2.md", m);
    let mut u = uat();
    u["candidate_build"] = json!("synthetic-sha");
    check(&w, u.clone()).unwrap();
    u["candidate_build"] = json!("other");
    assert!(check(&w, u).is_err());
}

#[test]
fn accepted_scope_and_actual_release_remain_frozen_after_remapping() {
    let (_dir, w) = scoped_fixture_with_blocks(true, false, true);
    for m in [uat(), release()] {
        let mut edit = draft(&w, m["type"].as_str().unwrap(), m["id"].as_str().unwrap());
        for (k, v) in m.as_object().unwrap() {
            if matches!(
                k.as_str(),
                "workflow_schema" | "type" | "title" | "id" | "language"
            ) {
                continue;
            }
            if v.is_number() {
                set(&mut edit, k, &v.to_string());
            } else {
                set(&mut edit, k, v.as_str().or_else(|| v[0].as_str()).unwrap());
            }
        }
        let p = edit.preview(&w).unwrap();
        edit.save(&w, &p).unwrap();
        let written = records::read(&w, &p.path).unwrap();
        assert_eq!(written.metadata["delivery_scope"]["schema"], 1);
    }
    let mut run = records::read(&w, "08_Verification/TR-1.md")
        .unwrap()
        .metadata;
    run["id"] = json!("TR-2");
    run["executed_at"] = json!("2026-10-02T12:00:00Z");
    run["result"] = json!("failed");
    put(&w, "08_Verification/TR-2.md", run);
    assert!(check(&w, release()).is_err());
    let snapshot = Snapshot::load(&w);
    assert_eq!(snapshot.entries.len(), 2);
    for e in snapshot.entries {
        assert_eq!(e.problem, None);
        assert!(
            e.next_gate.contains("Current evidence unavailable"),
            "{}",
            e.next_gate
        );
    }
    let path = "05_Backlog/PBI-1.md";
    let mut item = records::read(&w, path).unwrap().metadata;
    item["satisfies"] = json!(["04_Requirements/REQ-2.md"]);
    put(&w, path, item);
    let snap = Snapshot::load(&w);
    for e in snap.entries {
        assert_eq!(e.problem, None);
    }
    assert!(check(&w, release()).is_err());
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .args(["pm", "coverage"])
        .output()
        .unwrap();
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    let row = data["coverage"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["requirement"] == "REQ-1")
        .unwrap();
    assert_eq!(row["historical_releases"][0]["scope"], "recorded");
    assert_eq!(row["passed_runs"], json!([]));
    let path = "06_Delivery/Releases/REL-1.md";
    let mut rel = records::read(&w, path).unwrap().metadata;
    rel["released_by"] = json!("Changed");
    put(&w, path, rel);
    assert!(
        Snapshot::load(&w)
            .entries
            .iter()
            .any(|e| e.problem.is_some())
    );
}

fn record(w: &Workspace, m: Value) {
    let mut d = document(m);
    d.body="# Synthetic fixture\n\nThis is test data, not a project event.\n\nAC-01: The supplied synthetic outcome is observable.".into();
    delivery::freeze(&Records::load(w).unwrap(), &mut d).unwrap();
    put(w, &d.path, d.metadata);
}

#[test]
fn one_candidate_or_exact_component_manifest_must_cover_all_cases() {
    let (_dir, w) = fixture();
    let mut u = uat();
    let mut tc = records::read(&w, "08_Verification/TC-1.md")
        .unwrap()
        .metadata;
    tc["id"] = json!("TC-2");
    put(&w, "08_Verification/TC-2.md", tc);
    let mut p = records::read(&w, "05_Backlog/PBI-1.md").unwrap().metadata;
    p["ac_coverage"] = json!(["AC-01=TC-1", "AC-01=TC-2"]);
    p["acceptance_evidence"] = json!(["TR-1", "TR-2"]);
    put(&w, "05_Backlog/PBI-1.md", p);
    u["cases"] = json!(["TC-1", "TC-2"]);
    u["test_runs"] = json!(["TR-1", "TR-2"]);
    let mut run = records::read(&w, "08_Verification/TR-1.md")
        .unwrap()
        .metadata;
    let builds = |mut m: Value, x: &str, y: &str| {
        m["build"] = json!(x);
        put(&w, "08_Verification/TR-1.md", m.clone());
        m["id"] = json!("TR-2");
        m["cases"] = json!(["TC-2"]);
        m["build"] = json!(y);
        put(&w, "08_Verification/TR-2.md", m);
    };
    u["candidate_build"] = json!("Y");
    builds(run.clone(), "X", "Y");
    assert!(check(&w, u.clone()).is_err());
    builds(run.clone(), "Y", "Y");
    check(&w, u.clone()).unwrap();
    u["candidate_build"] = Value::Null;
    u["candidate_manifest"] = json!(["api@X", "web@Y"]);
    builds(run.clone(), "api@X", "web@Y");
    check(&w, u.clone()).unwrap();
    record(&w, u.clone());
    let mut rel = release();
    rel["candidate_build"] = Value::Null;
    rel["test_runs"] = u["test_runs"].clone();
    rel["candidate_manifest"] = u["candidate_manifest"].clone();
    check(&w, rel.clone()).unwrap();
    rel["candidate_manifest"] = json!(["api@Y", "web@Y"]);
    assert!(check(&w, rel).is_err());
    builds(run.take(), "api@X", "api@Y");
    u["candidate_manifest"] = json!(["api@X", "api@Y"]);
    assert!(check(&w, u).is_err());
}

#[test]
fn selected_case_must_implement_the_accepted_criterion() {
    let (_dir, w) = fixture();
    let mut t = records::read(&w, "08_Verification/TC-1.md")
        .unwrap()
        .metadata;
    t["id"] = json!("TC-ALT");
    put(&w, "08_Verification/TC-ALT.md", t);
    let mut r = records::read(&w, "08_Verification/TR-1.md")
        .unwrap()
        .metadata;
    r["id"] = json!("TR-ALT");
    r["cases"] = json!(["TC-ALT"]);
    put(&w, "08_Verification/TR-ALT.md", r);
    let mut u = uat();
    u["cases"] = json!(["TC-ALT"]);
    u["test_runs"] = json!(["TR-ALT"]);
    assert!(check(&w, u).is_err());
}

#[test]
fn unscoped_result_proof_cannot_change_after_review() {
    let (_dir, w) = fixture();
    let path = "08_Verification/TR-1.md";
    let proof = "07_Decisions/OBS-1.md";
    let mut m = records::read(&w, path).unwrap().metadata;
    let evidence = json!({"id":"OBS-1","type":"reference","title":"Executed log","language":"en"});
    put(&w, proof, evidence.clone());
    m["evidence"] = json!(["OBS-1"]);
    put(&w, path, m);
    check(&w, uat()).unwrap();
    record(&w, uat());
    check(&w, release()).unwrap();
    let mut changed = evidence;
    changed["title"] = json!("Different run");
    put(&w, proof, changed);
    assert!(check(&w, release()).is_err());
    assert!(
        Snapshot::load(&w)
            .entries
            .iter()
            .all(|e| e.problem.is_none())
    );
}

#[test]
fn scheduling_preserves_reviewed_scope_but_a_changed_acceptance_basis_does_not() {
    let (_dir, w) = fixture();
    record(&w, uat());
    let path = "05_Backlog/PBI-1.md";
    let mut item = records::read(&w, path).unwrap().metadata;
    let old = w.read("08_Verification/UAT/UAT-1.md").unwrap();
    item["sprint"] = json!(3);
    put(&w, path, item.clone());
    check(&w, release()).unwrap();
    let trace = traceability::trace(&Records::load(&w).unwrap(), "UAT-1").unwrap();
    assert_eq!(trace["status"], "structural_only", "{trace}");
    assert_eq!(old, w.read("08_Verification/UAT/UAT-1.md").unwrap());
    item["title"] = json!("Different acceptance target");
    put(&w, path, item);
    assert!(check(&w, release()).is_err());
}

#[test]
fn reviewed_completion_and_outcome_proofs_are_role_specific() {
    let (_dir, w) = fixture();
    let path = "05_Backlog/PBI-1.md";
    let proof = "07_Decisions/DOD.md";
    let mut p = records::read(&w, path).unwrap().metadata;
    let log = json!({"id":"DOD","type":"reference","title":"Completed checks","language":"en"});
    put(&w, proof, log.clone());
    p["dod_evidence"] = json!(["DOD"]);
    put(&w, path, p);
    let mut invalid = uat();
    invalid["decision_evidence"] = json!(["TC-1"]);
    assert!(check(&w, invalid).is_err());
    record(&w, uat());
    for field in ["release_evidence", "decision_evidence"] {
        let mut invalid = release();
        invalid[field] = json!(["TC-1"]);
        assert!(check(&w, invalid).is_err());
    }
    put(
        &w,
        "07_Decisions/OTHER.md",
        json!({"type":"reference","id":"OTHER","title":"Independent"}),
    );
    check(&w, release()).unwrap();
    for (field, value) in [
        ("title", json!("Replaced")),
        ("simulation", json!(true)),
        ("type", json!("testcase")),
    ] {
        let mut changed = log.clone();
        changed[field] = value;
        put(&w, proof, changed);
        assert!(check(&w, release()).is_err(), "{field}");
        assert!(
            Snapshot::load(&w)
                .entries
                .iter()
                .all(|e| e.problem.is_none())
        );
    }
    std::fs::remove_file(w.path(proof).unwrap()).unwrap();
    assert!(check(&w, release()).is_err());
}

#[test]
fn reviewed_identity_and_frozen_trace_agree() {
    let (_dir, w) = fixture();
    for build in ["unknown", "TBD", "N/A", "?", "web@unknown", "<build>"] {
        let mut u = uat();
        u["candidate_build"] = json!(build);
        let mut m = records::read(&w, "08_Verification/TR-1.md")
            .unwrap()
            .metadata;
        m["build"] = json!(build);
        put(&w, "08_Verification/TR-1.md", m);
        assert!(check(&w, u).is_err(), "{build}");
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args([
                "pm",
                "execution-scope",
                "--case",
                "TC-1",
                "--build",
                build,
                "--evidence",
                "00_Governance/Project.md",
            ])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{build}");
    }
    let (_dir, w) = fixture();
    let path = "08_Verification/TC-1.md";
    let mut case = records::read(&w, path).unwrap().metadata;
    case["version"] = json!(1);
    put(&w, path, case);
    freeze_first_run(&w, "08_Verification/TR-1.md");
    record(&w, uat());
    record(&w, release());
    let r = Records::load(&w).unwrap();
    for id in ["TR-1", "UAT-1", "REL-1"] {
        let t = traceability::trace(&r, id).unwrap();
        assert_eq!(t["status"], "structural_only", "{t}");
    }
    let hit = baselines::impact(&r, "TR-1").unwrap();
    assert!(
        hit["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("PBI-1")),
        "{hit}"
    );
}

fn save_outcome(w: &Workspace, m: Value) -> anyhow::Result<()> {
    let mut edit = draft(w, m["type"].as_str().unwrap(), m["id"].as_str().unwrap());
    for (k, v) in m.as_object().unwrap() {
        if !matches!(
            k.as_str(),
            "workflow_schema" | "type" | "title" | "id" | "language"
        ) {
            if v.is_number() {
                set(&mut edit, k, &v.to_string());
            } else {
                set(&mut edit, k, v.as_str().or_else(|| v[0].as_str()).unwrap());
            }
        }
    }
    let p = edit.preview(w)?;
    edit.save(w, &p)?;
    Ok(())
}

#[test]
fn candidate_ranking_requires_proven_artifact_separation() {
    for (build, result, damaged, eligible) in [
        ("Y", "passed", false, true),
        ("Y", "failed", false, true),
        ("synthetic-sha", "failed", false, false),
        ("synthetic-sha", "failed", true, false),
    ] {
        let (_d, w) = scoped_fixture_with_blocks(false, false, true);
        let tc = "08_Verification/TC-1.md";
        let mut t = records::read(&w, tc).unwrap().metadata;
        t["version"] = json!(1);
        put(&w, tc, t);
        freeze_first_run(&w, "08_Verification/TR-1.md");
        let mut second = records::read(&w, "08_Verification/TR-1.md")
            .unwrap()
            .metadata;
        second["id"] = json!("TR-2");
        second["executed_at"] = json!("2026-10-02T08:30:00Z");
        second["build"] = json!(if damaged { "Y" } else { build });
        second["execution_scope"]["build"] = json!(build);
        second["result"] = json!(result);
        put(&w, "08_Verification/TR-2.md", second);
        let saved = save_outcome(&w, uat());
        assert_eq!(
            saved.is_ok(),
            eligible,
            "{build} {result} {damaged} {saved:?}"
        );
        if eligible {
            save_outcome(&w, release()).unwrap();
        }
    }
}

#[test]
fn after_review_only_a_proven_other_candidate_is_disjoint() {
    for (frozen, outer, eligible) in [
        ("Y", "Y", true),
        ("synthetic-sha", "synthetic-sha", false),
        ("synthetic-sha", "Y", false),
    ] {
        let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
        let tc = "08_Verification/TC-1.md";
        let mut case = records::read(&w, tc).unwrap().metadata;
        case["version"] = json!(1);
        put(&w, tc, case);
        freeze_first_run(&w, "08_Verification/TR-1.md");
        save_outcome(&w, uat()).unwrap();
        let old = w.read("08_Verification/UAT/UAT-1.md").unwrap();
        let mut m = records::read(&w, "08_Verification/TR-1.md")
            .unwrap()
            .metadata;
        m["id"] = json!("TR-2");
        m["executed_at"] = json!("2026-10-02T09:30:00Z");
        m["result"] = json!("failed");
        m["build"] = json!(outer);
        m["execution_scope"]["build"] = json!(frozen);
        put(&w, "08_Verification/TR-2.md", m);
        let saved = save_outcome(&w, release());
        assert_eq!(saved.is_ok(), eligible, "{frozen} {outer} {saved:?}");
        assert_eq!(old, w.read("08_Verification/UAT/UAT-1.md").unwrap());
    }
}

fn planning_fixture(w: &Workspace) {
    for (name, body) in [
        (
            "Iterations",
            "| Sprint | Start | End | Goal |\n|---|---|---|---|\n| 1 | 2026-10-01 | 2026-10-12 | Test |",
        ),
        (
            "People",
            "| Person | Role | Sprint | Project | FTE | Workdays | Absence | Focus | Reserve |\n|---|---|---|---|---|---|---|---|---|\n| Fixture owner | Backend | 1 | PROJECT-TEST | 1 | 10 | 0 | 0.8 | 0.1 |",
        ),
    ] {
        workspace::atomic_write(
            &w.path(&format!("06_Delivery/{name}.md")).unwrap(),
            workspace::note(
                json!({"type":"Reference","title":name,"language":"en"}),
                body,
            )
            .unwrap()
            .as_bytes(),
        )
        .unwrap();
    }
    put(
        w,
        "06_Delivery/Planning.md",
        json!({"id":"PLAN-CONFIG","type":"planning_config","title":"Planning","language":"en","as_of":"2026-10-02"}),
    );
}
#[test]
fn upstream_revision_invalidates_ready_without_blocking_publication() {
    let (_d, w) = scoped_fixture_with_blocks(false, false, true);
    planning_fixture(&w);
    record(&w, uat());
    let mut rel = release();
    rel["workflow_status"] = json!("ready");
    for key in ["released_by", "released_at", "release_evidence"] {
        rel.as_object_mut().unwrap().remove(key);
    }
    record(&w, rel);
    let mut e = Edit::load(&w, "05_Backlog/PBI-1.md").unwrap();
    set(&mut e, "title", "Revised scope");
    let p = e.preview(&w).unwrap();
    e.save(&w, &p).unwrap();
    assert!(
        pm_agent::validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.code == "DELIVERY_REVIEW_REQUIRED")
    );
    assert!(check(&w, release()).is_err());
}

#[test]
fn authority_requires_exact_scope_time_and_frozen_observation() {
    for (stamp, affected, valid) in [
        ("2026-10-02T17:00:00+08:00", "PBI-1", true),
        ("2026-10-02T17:00:01+08:00", "PBI-1", false),
        ("2026-10-02T08:30:00Z", "PBI-1#^missing", false),
    ] {
        let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
        let obs = "07_Decisions/OBS.md";
        let proof = json!({"type":"reference","id":"OBS","title":"Go","language":"en"});
        put(&w, obs, proof.clone());
        put(
            &w,
            "07_Decisions/DEC-OK.md",
            json!({"id":"DEC-OK","type":"decision","title":"Scope","language":"en","workflow_status":"accepted","decided_by":"Operator","decided_at":stamp,"decision_evidence":["OBS"],"affected_records":[affected],"sources":[{"resource":obs,"sha256":records::read(&w,obs).unwrap().hash},{"resource":"05_Backlog/PBI-1.md","sha256":records::read(&w,"05_Backlog/PBI-1.md").unwrap().hash}]}),
        );
        let mut u = uat();
        u["decision_evidence"] = json!(["DEC-OK"]);
        let saved = save_outcome(&w, u);
        assert_eq!(saved.is_ok(), valid, "{stamp} {affected} {saved:?}");
        if valid {
            check(&w, release()).unwrap();
            let old = w.read("08_Verification/UAT/UAT-1.md").unwrap();
            workspace::atomic_write(
                &w.path(obs).unwrap(),
                workspace::note(proof, "# Withdrawn").unwrap().as_bytes(),
            )
            .unwrap();
            assert!(save_outcome(&w, release()).is_err());
            assert_eq!(old, w.read("08_Verification/UAT/UAT-1.md").unwrap());
            assert!(
                Snapshot::load(&w)
                    .entries
                    .iter()
                    .all(|e| e.problem.is_none())
            );
        }
    }
}
#[test]
fn typed_event_links_and_actual_execution_metadata() {
    for (field, link) in [
        ("decision_evidence", "00_Governance/Project.md#^none"),
        ("cases", "[[08_Verification/TC-1#^none|TC]]"),
    ] {
        let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
        let mut u = uat();
        u[field] = json!([link]);
        assert!(save_outcome(&w, u).is_err(), "{field}");
    }
    for (field, value) in [
        ("executed_by", "unknown"),
        ("environment", "TBD"),
        ("environment", "未知"),
    ] {
        let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
        let path = "08_Verification/TR-1.md";
        let mut m = records::read(&w, path).unwrap().metadata;
        m[field] = json!(value);
        put(&w, path, m);
        let r = Records::load(&w).unwrap();
        assert_eq!(
            traceability::trace(&r, "TR-1").unwrap()["status"],
            "review_required"
        );
        assert_eq!(
            traceability::report(&r).unwrap()["coverage"][0]["passed_runs"],
            json!([])
        );
        assert!(save_outcome(&w, uat()).is_err());
    }
}
#[test]
fn captured_execution_uses_normalized_scope_and_exact_observation_block() {
    let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
    let tc = "08_Verification/TC-1.md";
    let mut case = records::read(&w, tc).unwrap().metadata;
    let p = "05_Backlog/PBI-1.md";
    let pin = |path: &str| json!({"resource":path,"sha256":records::read(&w,path).unwrap().hash});
    let mut item = records::read(&w, p).unwrap().metadata;
    item["version"] = json!(1);
    item["sources"] = json!([pin("04_Requirements/REQ-1.md")]);
    put(&w, p, item);
    case["sources"] = json!([pin(p)]);
    case["covers_ac"] = json!(["PBI-1#AC-01"]);
    case.as_object_mut().unwrap().remove("requirements");
    case["version"] = json!(1);
    put(&w, tc, case);
    let proof = "07_Decisions/OBS.md";
    workspace::atomic_write(
        &w.path(proof).unwrap(),
        workspace::note(
            json!({"type":"reference","id":"OBS","title":"Observed","language":"en"}),
            "# Results\n\nOne ^first\n\nTwo ^second",
        )
        .unwrap()
        .as_bytes(),
    )
    .unwrap();
    assert!(
        !capture_proof(&w, "00_Governance/Project.md#^missing")
            .status
            .success()
    );
    let out = capture_proof(&w, "OBS#^first");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let scope: Value = serde_json::from_slice(&out.stdout).unwrap();
    let path = "08_Verification/TR-1.md";
    let mut run = records::read(&w, path).unwrap().metadata;
    run.as_object_mut()
        .unwrap()
        .extend(scope.as_object().unwrap().clone());
    run["execution_scope"]["cases"]["TC-1"]["criteria"]["PBI-1#AC-01"]
        .as_object_mut()
        .unwrap()
        .remove("issue_sha256");
    for (link, current) in [
        ("[[07_Decisions/OBS#^first|log]]", true),
        ("OBS#^second", false),
        ("OBS", false),
    ] {
        run["evidence"] = json!([link]);
        put(&w, path, run.clone());
        let r = Records::load(&w).unwrap();
        let trace = traceability::trace(&r, "TR-1").unwrap();
        assert_eq!(trace["status"] == "structural_only", current, "{trace}");
        assert_eq!(check(&w, uat()).is_ok(), current);
    }
    let before = w.read(proof).unwrap();
    for suffix in ["changed", "again"] {
        workspace::atomic_write(
            &w.path(proof).unwrap(),
            before.replace("^first", suffix).as_bytes(),
        )
        .unwrap();
        for link in [
            "OBS#^first",
            "07_Decisions/OBS.md#^first",
            "[[07_Decisions/OBS#^first|log]]",
        ] {
            run["evidence"] = json!([link]);
            put(&w, path, run.clone());
            let r = Records::load(&w).unwrap();
            let trace = traceability::trace(&r, "TR-1").unwrap();
            assert_eq!(trace["status"], "review_required");
            assert_eq!(trace["execution_scope"], run["execution_scope"]);
            assert!(
                trace["direct"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["locator"] == "^first" && row["pin"] == "stale")
            );
            assert!(
                !validation::inspect(&w)
                    .unwrap()
                    .iter()
                    .any(|f| f.file == path && f.code == "LINK")
            );
            assert!(check(&w, uat()).is_err());
        }
    }
    for value in [json!("bad"), json!(records::read(&w, proof).unwrap().hash)] {
        let mut invalid = run.clone();
        invalid["execution_scope"]["evidence"]["07_Decisions/OBS.md#^first"] = value;
        put(&w, path, invalid);
        assert!(traceability::trace(&Records::load(&w).unwrap(), "TR-1").is_err());
    }
}
#[test]
fn retired_delivery_locator_keeps_frozen_rows_and_other_edges() {
    for reference in [
        "PBI-1#^first",
        "[[05_Backlog/PBI-1#^first|scope]]",
        "[[PBI-1#^first]]",
    ] {
        for ready in [false, true] {
            let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
            planning_fixture(&w);
            let p = "05_Backlog/PBI-1.md";
            let raw = w.read(p).unwrap();
            workspace::atomic_write(
                &w.path(p).unwrap(),
                format!("{raw}\n\nScope ^first\n\nOther ^second\n").as_bytes(),
            )
            .unwrap();
            let mut u = uat();
            let mut rel = release();
            u["items"] = json!([reference]);
            rel["items"] = json!([reference]);
            if ready {
                rel["workflow_status"] = json!("ready");
                for k in ["released_at", "released_by", "release_evidence"] {
                    rel.as_object_mut().unwrap().remove(k);
                }
            }
            save_outcome(&w, u).unwrap();
            save_outcome(&w, rel).unwrap();
            let original = records::read(&w, p).unwrap();
            let prior = Records::load(&w).unwrap();
            for suffix in ["changed", "next", "third"] {
                let mut e = Edit::load(&w, p).unwrap();
                e.apply(&Target::Body, &original.body.replace("^first", suffix))
                    .unwrap();
                let preview = e.preview(&w).unwrap();
                e.save(&w, &preview).unwrap();
                let r = Records::load(&w).unwrap();
                for id in ["UAT-1", "REL-1"] {
                    let t = traceability::trace(&r, id).unwrap();
                    assert_eq!(t["status"], "review_required");
                    assert_eq!(
                        t["delivery_scope"],
                        prior.by_id(id).unwrap().metadata["delivery_scope"]
                    );
                    assert!(t["direct"].as_array().unwrap().len() > 1);
                    let row = &t["direct"][0];
                    assert_eq!(row["locator"], "^first");
                    assert_eq!(row["recorded"], original.hash);
                    assert!(
                        !validation::inspect(&w)
                            .unwrap()
                            .iter()
                            .any(|f| f.level == "ERROR" && f.file.contains(id))
                    );
                }
                if suffix == "third" && !ready && reference.starts_with("[[05") {
                    let cli = |args: &[&str]| -> Value {
                        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                            .arg("--vault")
                            .arg(_dir.path())
                            .arg("pm")
                            .args(args)
                            .output()
                            .unwrap();
                        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
                            panic!("{args:?}: {}", String::from_utf8_lossy(&out.stderr))
                        })
                    };
                    assert_eq!(cli(&["trace", "REL-1"])["status"], "review_required");
                    let impact = cli(&["impact", "PBI-1"]).to_string();
                    for id in ["REL-1", "UAT-1"] {
                        assert!(impact.contains(id));
                    }
                    assert!(
                        cli(&["validate"])["findings"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|f| f["code"] == "SOURCE_BLOCK_STALE")
                    );
                    assert!(cli(&["coverage"])["coverage"].is_array());
                }
                assert!(check(&w, release()).is_err());
            }
        }
    }
}

#[test]
fn operator_decision_rejects_duplicate_canonical_scopes_before_publication() {
    for state in ["draft", "accepted"] {
        for (scope, valid) in [
            ("REQ-1\n[[04_Requirements/REQ-1|same]]", false),
            ("REQ-1#^missing", false),
            ("DEC-A", false),
            ("REQ-1#^first\nREQ-1#^again", true),
        ] {
            let (_dir, w) = scoped_fixture_with_blocks(false, true, true);
            let mut e = draft(&w, "decision", "DEC-A");
            for (k, v) in [
                ("workflow_status", state),
                ("decided_by", "Operator"),
                ("decided_at", "2026-10-01T08:00:00Z"),
                ("decision_evidence", "00_Governance/Project.md"),
                ("affected_records", scope),
            ] {
                set(&mut e, k, v);
            }
            let result = e.preview(&w).and_then(|p| e.save(&w, &p));
            assert_eq!(result.is_ok(), valid, "{state} {scope} {:?}", result.err());
        }
    }
}

fn approve_scope(w: &Workspace, id: &str, scope: &str, proof: &str) -> anyhow::Result<String> {
    let mut e = draft(w, "decision", id);
    for (key, value) in [
        ("workflow_status", "accepted"),
        ("decided_by", "Operator"),
        ("decided_at", "2026-10-02T08:30:00Z"),
        ("decision_evidence", proof),
        ("affected_records", scope),
    ] {
        set(&mut e, key, value);
    }
    let preview = e.preview(w)?;
    Ok(e.save(w, &preview)?.path)
}

#[test]
fn accepted_decision_binds_each_target_and_observation_before_delivery() {
    for anchored in [false, true] {
        for evidence in ["OBS", "[[07_Decisions/OBS#^e|approval]]"] {
            let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
            let pbi = "05_Backlog/PBI-1.md";
            let obs = "07_Decisions/OBS.md";
            let initial = format!("{}\n\nPrint ^first\n", w.read(pbi).unwrap());
            workspace::atomic_write(&w.path(pbi).unwrap(), initial.as_bytes()).unwrap();
            let approved = workspace::note(
                json!({"id":"OBS","type":"reference","title":"Approval","language":"en"}),
                "# Approval\n\nApproved ^e",
            )
            .unwrap();
            workspace::atomic_write(&w.path(obs).unwrap(), approved.as_bytes()).unwrap();
            let scope = if anchored { "PBI-1#^first" } else { "PBI-1" };
            let path = approve_scope(&w, "DEC-GO", scope, evidence).unwrap();
            let saved = w.read(&path).unwrap();
            let mut u = uat();
            u["items"] = json!([scope]);
            u["decision_evidence"] = json!(["DEC-GO"]);
            let mut rel = release();
            rel["items"] = json!([scope]);
            // No single pin (or pending outcome) can substitute for the full decision.
            for missing in [pbi, obs, "pending"] {
                let mut partial = records::read(&w, &path).unwrap().metadata;
                if missing == "pending" {
                    partial["workflow_status"] = json!("draft");
                } else {
                    partial["sources"]
                        .as_array_mut()
                        .unwrap()
                        .retain(|row| row["resource"] != missing);
                }
                put(&w, &path, partial);
                assert!(save_outcome(&w, u.clone()).is_err());
                workspace::atomic_write(&w.path(&path).unwrap(), saved.as_bytes()).unwrap();
            }
            let mut legacy = records::read(&w, &path).unwrap().metadata;
            legacy.as_object_mut().unwrap().remove("sources");
            put(&w, &path, legacy);
            assert!(
                save_outcome(&w, u.clone()).is_err(),
                "unverified {scope} {evidence}"
            );
            assert_eq!(
                traceability::trace(&Records::load(&w).unwrap(), "DEC-GO").unwrap()["status"],
                "review_required"
            );
            workspace::atomic_write(&w.path(&path).unwrap(), saved.as_bytes()).unwrap();
            let pins = records::read(&w, &path).unwrap().metadata["sources"].clone();
            for target in [pbi, obs] {
                assert!(
                    pins.as_array()
                        .unwrap()
                        .iter()
                        .any(|p| p["resource"] == target
                            && p["sha256"] == workspace::hash(w.read(target).unwrap().as_bytes()))
                );
            }
            for (file, changed) in [
                (obs, approved.replace("Approved", "Approval rescinded")),
                (obs, approved.replace("^e", "^renamed")),
                (obs, approved.replacen("---", "---\nsimulation: true", 1)),
                (pbi, initial.replace("Print ^first", "Reprint ^first")),
            ] {
                let before = w.read(file).unwrap();
                workspace::atomic_write(&w.path(file).unwrap(), changed.as_bytes()).unwrap();
                assert!(
                    save_outcome(&w, u.clone()).is_err(),
                    "{scope} {evidence} {file}"
                );
                workspace::atomic_write(&w.path(file).unwrap(), before.as_bytes()).unwrap();
            }
            std::fs::remove_file(w.path(obs).unwrap()).unwrap();
            assert!(save_outcome(&w, u.clone()).is_err());
            workspace::atomic_write(&w.path(obs).unwrap(), approved.as_bytes()).unwrap();
            put(
                &w,
                "07_Decisions/OTHER.md",
                json!({"id":"OTHER","type":"reference","title":"Independent","language":"en"}),
            );
            save_outcome(&w, u).unwrap();
            let history = w.read("08_Verification/UAT/UAT-1.md").unwrap();
            workspace::atomic_write(
                &w.path(obs).unwrap(),
                approved.replace("Approved", "Withdrawn").as_bytes(),
            )
            .unwrap();
            assert!(save_outcome(&w, rel.clone()).is_err());
            assert_eq!(w.read("08_Verification/UAT/UAT-1.md").unwrap(), history);
            assert_eq!(w.read(&path).unwrap(), saved);
            workspace::atomic_write(&w.path(obs).unwrap(), approved.as_bytes()).unwrap();
            save_outcome(&w, rel).unwrap();
        }
    }
}

#[test]
fn direct_release_requires_current_decision_even_when_uat_is_independent() {
    let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
    save_outcome(&w, uat()).unwrap();
    let path = "07_Decisions/OBS.md";
    let meta = json!({"type":"reference","id":"OBS","title":"Approval","language":"en"});
    put(&w, path, meta.clone());
    let evidence = w.read(path).unwrap();
    approve_scope(&w, "DEC-GO", "PBI-1", "OBS").unwrap();
    let mut rel = release();
    rel["decision_evidence"] = json!(["DEC-GO"]);
    let changed = workspace::note(meta, "# Approval withdrawn").unwrap();
    workspace::atomic_write(&w.path(path).unwrap(), changed.as_bytes()).unwrap();
    assert!(save_outcome(&w, rel.clone()).is_err());
    workspace::atomic_write(&w.path(path).unwrap(), evidence.as_bytes()).unwrap();
    save_outcome(&w, rel).unwrap();
    let before = w.read("06_Delivery/Releases/REL-1.md").unwrap();
    workspace::atomic_write(&w.path(path).unwrap(), changed.as_bytes()).unwrap();
    assert_eq!(w.read("06_Delivery/Releases/REL-1.md").unwrap(), before);
    assert!(
        Snapshot::load(&w)
            .entries
            .iter()
            .all(|e| e.problem.is_none())
    );
}

#[test]
fn terminal_decision_survives_pending_and_fresh_draft_requests() {
    for status in ["accepted", "rejected", "rescinded"] {
        for target in ["PBI-1", "PBI-1#^first"] {
            let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
            let pbi = "05_Backlog/PBI-1.md";
            let text = format!("{}\nPrint ^first\n", w.read(pbi).unwrap());
            workspace::atomic_write(&w.path(pbi).unwrap(), text.as_bytes()).unwrap();
            let path = "07_Decisions/DEC-HISTORY.md";
            let original=workspace::note(json!({"id":"DEC-HISTORY","type":"decision","title":"Scope","language":"en","workflow_status":"draft","doc_status":"draft","affected_records":[target]}),"# Proposal").unwrap();
            let pins = [json!({"path":pbi,"sha256":workspace::hash(text.as_bytes())})];
            let first = w.save_draft(path, &original, None, &pins).unwrap();
            let pending = w
                .save_draft(
                    path,
                    &original.replace("Proposal", "Revised"),
                    Some(&first),
                    &pins,
                )
                .unwrap();
            let prepare = |sha: &str| {
                pm_agent::grounding::Packet::prepare(
                    &w,
                    &json!({"path":path,"content":original,"expected_hash":sha,"citations":pins}),
                )
            };
            let preview = prepare(&pending).unwrap();
            let mut edit = Edit::load(&w, path).unwrap();
            for (k, v) in [
                ("workflow_status", status),
                ("decided_by", "Operator"),
                ("decided_at", "2026-10-01T08:00:00Z"),
                ("decision_evidence", "00_Governance/Project.md"),
            ] {
                set(&mut edit, k, v);
            }
            edit.save(&w, &edit.preview(&w).unwrap()).unwrap();
            let recorded = w.read(path).unwrap();
            assert!(Edit::load(&w, path).is_err());
            for hash in [pending, workspace::hash(recorded.as_bytes())] {
                assert!(preview.ensure_current(&w, &json!({"path":path,"content":original,"expected_hash":hash,"citations":pins})).is_err());
                let prepared = prepare(&hash);
                let saved = w.save_draft(path, &original, Some(&hash), &pins);
                assert_eq!(w.read(path).unwrap(), recorded, "{status} {target}");
                assert!(prepared.is_err() && saved.is_err());
            }
        }
    }
}

#[test]
fn direct_uat_adoption_only_records_the_approved_draft() {
    for state in ["draft", "in_review", "blocked"] {
        direct_uat_transition(state);
    }
}
fn direct_uat_transition(state: &str) {
    for subject in ["UAT-1", "UAT-1#^first", "PBI-1"] {
        let (_dir, w) = scoped_fixture_with_blocks(false, false, true);
        let mut u = uat();
        u["workflow_status"] = json!(state);
        u.as_object_mut().unwrap().remove("decision_evidence");
        save_outcome(&w, u).unwrap();
        let path = "08_Verification/UAT/UAT-1.md";
        if subject.contains('#') {
            let mut edit = Edit::load(&w, path).unwrap();
            edit.apply(&Target::Body, "# UAT\n\nPrint ^first").unwrap();
            edit.save(&w, &edit.preview(&w).unwrap()).unwrap();
        }
        approve_scope(&w, "DEC-ONE", subject, "00_Governance/Project.md").unwrap();
        let accept = || {
            let mut e = Edit::load(&w, path).unwrap();
            set(&mut e, "workflow_status", "accepted");
            set(&mut e, "decision_evidence", "DEC-ONE");
            e
        };
        if subject.contains('#') {
            assert!(accept().preview(&w).is_err());
            continue;
        }
        if subject == "UAT-1" {
            let mut proposal = records::read(&w, path).unwrap();
            proposal.metadata["workflow_status"] = json!("accepted");
            proposal.metadata["decision_evidence"] = json!(["DEC-ONE"]);
            proposal.metadata["reviewed_by"] = json!("Another actor");
            assert!(delivery::freeze(&Records::load(&w).unwrap(), &mut proposal).is_err());
            let mut changed = accept();
            set(&mut changed, "reviewed_by", "Another actor");
            assert!(changed.preview(&w).is_err());
        }
        let approved = w.read(path).unwrap();
        if subject == "UAT-1" {
            let other = if state == "draft" {
                "in_review"
            } else {
                "draft"
            };
            workspace::atomic_write(
                &w.path(path).unwrap(),
                approved
                    .replace(
                        &format!("workflow_status: \"{state}\""),
                        &format!("workflow_status: \"{other}\""),
                    )
                    .as_bytes(),
            )
            .unwrap();
            assert!(accept().preview(&w).is_err());
            workspace::atomic_write(&w.path(path).unwrap(), approved.as_bytes()).unwrap();
        }
        let e = accept();
        let p = e.preview(&w).unwrap();
        if subject == "UAT-1" {
            workspace::atomic_write(
                &w.path(path).unwrap(),
                approved.replace("Only supplied", "Other").as_bytes(),
            )
            .unwrap();
            assert!(e.save(&w, &p).is_err());
            workspace::atomic_write(&w.path(path).unwrap(), approved.as_bytes()).unwrap();
        }
        e.save(&w, &p).unwrap();
        let r = Records::load(&w).unwrap();
        assert_eq!(
            traceability::trace(&r, "UAT-1").unwrap()["status"],
            "structural_only"
        );
        let receipt = &r.by_id("UAT-1").unwrap().metadata["delivery_scope"]["records"]["decision_evidence"]
            ["DEC-ONE"];
        if subject == "UAT-1" {
            assert_eq!(receipt["approved_uat_status"], state);
            let recorded = w.read(path).unwrap();
            let damaged = recorded.replace(
                &format!("\"approved_uat_status\":\"{state}\""),
                "\"approved_uat_status\":\"rejected\"",
            );
            assert_ne!(recorded, damaged);
            workspace::atomic_write(&w.path(path).unwrap(), damaged.as_bytes()).unwrap();
            assert!(save_outcome(&w, release()).is_err());
            workspace::atomic_write(&w.path(path).unwrap(), recorded.as_bytes()).unwrap();
        } else {
            assert!(receipt.get("approved_uat_status").is_none());
        }
        save_outcome(&w, release()).unwrap();
    }
}
