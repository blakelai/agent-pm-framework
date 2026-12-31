//! Disposable synthetic records; no test actor or approval is a project event.
use pm_agent::{
    baselines,
    inspection::{self, Request, Target},
    records::{self, Records},
    sources, tools,
    workspace::{self, Workspace},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn put(w: &Workspace, path: &str, meta: Value, body: &str) {
    workspace::atomic_write(
        &w.path(path).unwrap(),
        workspace::note(meta, body).unwrap().as_bytes(),
    )
    .unwrap();
}
fn confirmed_inputs(w: &Workspace, scope: &str, proof: &str) -> Value {
    Value::Array([scope,proof].into_iter().map(|path|json!({"resource":path,"sha256":workspace::hash(w.read(path).unwrap().as_bytes())})).collect())
}
fn fixture() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    workspace::atomic_write(
        &dir.path().join("00_Governance/Project.md"),
        workspace::note(
            json!({"type":"project","id":"PROJECT-TEST","title":"Synthetic","language":"en"}),
            "# Fixture",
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
    workspace::atomic_write(
        &w.path("tools/locales/en.json").unwrap(),
        include_bytes!("../../tools/locales/en.json"),
    )
    .unwrap();
    put(
        &w,
        "04_Requirements/REQ-1.md",
        json!({"type":"requirement","id":"REQ-1","title":"Synthetic","language":"en","version":1,"doc_status":"draft"}),
        "# Old requirement\n\nOriginal text.",
    );
    (dir, w)
}
fn inspect(w: &Workspace, id: &str, target: Target) -> inspection::Snapshot {
    inspection::load(
        w,
        &Request {
            id: id.into(),
            target,
        },
    )
    .unwrap()
}
fn tree(w: &Workspace) -> BTreeMap<String, String> {
    walkdir::WalkDir::new(&w.root)
        .into_iter()
        .map(Result::unwrap)
        .filter(|e| e.file_type().is_file())
        .map(|e| {
            (
                e.path()
                    .strip_prefix(&w.root)
                    .unwrap()
                    .to_string_lossy()
                    .into(),
                workspace::hash(&std::fs::read(e.path()).unwrap()),
            )
        })
        .collect()
}
#[test]
fn candidates_explain_cycles_contexts_and_source_provenance_without_writes() {
    let (_dir, w) = fixture();
    for (path, meta, body) in [
        (
            "03_Systems/Repositories/REPO-test.md",
            json!({"id":"REPO-test","type":"repository","repo_id":"test"}),
            "# Synthetic repo",
        ),
        (
            "01_Sources/Evidence/EVD-1.md",
            json!({"id":"EVD-1","type":"evidence","repo_id":"test"}),
            "# Synthetic evidence\n[[REQ-1]]",
        ),
        (
            "02_Domain/test/CONTEXT.md",
            json!({"id":"LANG-test","type":"glossary","context":"test"}),
            "# Fixture context",
        ),
        (
            "05_Backlog/PBI-1.md",
            json!({"id":"PBI-1","type":"pbi","contexts":["test"]}),
            "[[04_Requirements/REQ-1#anchor|Alias]] [[Missing]]",
        ),
        (
            "08_Verification/TC-1.md",
            json!({"id":"TC-1","type":"testcase"}),
            "[[PBI-1]]",
        ),
        (
            "01_Sources/Notes/SOURCE-1.md",
            json!({"id":"SOURCE-1","type":"source"}),
            "# Fixture material",
        ),
        (
            "01_Sources/Evidence/EVD-M.md",
            json!({"id":"EVD-M","type":"evidence","source_id":"SOURCE-1"}),
            "# Material claim",
        ),
    ] {
        put(&w, path, meta, body);
    }
    let req = records::read(&w, "04_Requirements/REQ-1.md").unwrap();
    put(
        &w,
        &req.path,
        req.metadata,
        "# Synthetic\n[[EVD-1]] [[TC-1]]",
    );
    let before = tree(&w);
    let s = inspect(&w, "REPO-test", Target::Impact);
    let tc = s.candidates.iter().find(|c| c.id == "TC-1").unwrap();
    assert_eq!(
        tc.chain.iter().map(|e| e.to.as_str()).collect::<Vec<_>>(),
        ["EVD-1", "REQ-1", "PBI-1", "TC-1"]
    );
    assert_eq!(tc.chain[0].basis, "evidence repo_id");
    assert!(!s.candidates.iter().any(|c| c.id == "REPO-test"));
    assert!(s.unresolved.iter().any(|s| s.contains("Missing")));
    let s = inspect(&w, "LANG-test", Target::Impact);
    assert_eq!(
        s.candidates.iter().find(|c| c.id == "PBI-1").unwrap().chain[0].basis,
        "contexts: test"
    );
    assert_eq!(
        inspect(&w, "SOURCE-1", Target::Impact).candidates[0].id,
        "EVD-M"
    );
    assert_eq!(tree(&w), before);
}
#[test]
fn ambiguous_contexts_are_unknown_instead_of_selecting_a_definition() {
    let (_dir, w) = fixture();
    for id in ["LANG-A", "LANG-B"] {
        put(
            &w,
            &format!("02_Domain/{id}.md"),
            json!({"id":id,"type":"glossary","context":"duplicate"}),
            "# Synthetic context",
        );
    }
    put(
        &w,
        "05_Backlog/PBI-1.md",
        json!({"id":"PBI-1","type":"pbi","contexts":["duplicate"]}),
        "# Synthetic item",
    );
    let s = inspect(&w, "LANG-A", Target::Impact);
    assert!(s.candidates.is_empty());
    assert!(s.unresolved[0].contains("2 definitions"));
}
#[test]
fn baseline_diff_preserves_bytes_and_distinguishes_approval_and_rescission() {
    let (_dir, w) = fixture();
    baselines::capture(&Records::load(&w).unwrap(), "BASE-1", &["REQ-1".into()]).unwrap();
    let pinned =
        std::fs::read(w.root.join("00_Governance/Baselines/BASE-1/files/REQ-1.md")).unwrap();
    let d = records::read(&w, "04_Requirements/REQ-1.md").unwrap();
    put(
        &w,
        &d.path,
        d.metadata,
        "# New requirement\n\nUpdated 中文.",
    );
    let before = tree(&w);
    let c = inspect(&w, "REQ-1", Target::Baseline("BASE-1".into()))
        .comparison
        .unwrap();
    assert!(c.status.starts_with("changed"));
    assert_eq!(c.basis["approval_verified"], false);
    let diff = c.diff.unwrap();
    assert!(
        diff.lines
            .iter()
            .any(|l| l.kind == '+' && l.text.contains("中文"))
    );
    assert!(
        diff.lines
            .iter()
            .any(|l| l.kind == '-' && l.text.contains("Original"))
    );
    assert_eq!(tree(&w), before);
    let (_, sha) = baselines::load(&w, "BASE-1").unwrap();
    let mut approval = json!({"id":"DEC-1","type":"decision","decision_type":"baseline_approval","baseline_id":"BASE-1","baseline_sha256":sha,"workflow_status":"accepted","decided_by":"Synthetic actor","decided_at":"2026-10-01","decision_evidence":["[[00_Governance/Project]]"]});
    put(
        &w,
        "07_Decisions/DEC-1.md",
        approval.clone(),
        "# Synthetic approval fixture",
    );
    assert_eq!(
        inspect(&w, "REQ-1", Target::Baseline("BASE-1".into()))
            .comparison
            .unwrap()
            .basis["approval_verified"],
        true
    );
    approval["workflow_status"] = json!("rescinded");
    put(
        &w,
        "07_Decisions/DEC-1.md",
        approval,
        "# Synthetic rescission fixture",
    );
    let c = inspect(&w, "REQ-1", Target::Baseline("BASE-1".into()))
        .comparison
        .unwrap();
    assert_eq!(c.basis["approval_verified"], false);
    assert!(
        c.basis["approval_note"]
            .as_str()
            .unwrap()
            .contains("rescinded")
    );
    assert_eq!(
        std::fs::read(w.root.join("00_Governance/Baselines/BASE-1/files/REQ-1.md")).unwrap(),
        pinned
    );
    assert!(
        inspect(&w, "PROJECT-TEST", Target::Baseline("BASE-1".into()))
            .comparison_error
            .unwrap()
            .contains("not in")
    );
    std::fs::write(
        w.root.join("00_Governance/Baselines/BASE-1/files/REQ-1.md"),
        "tampered",
    )
    .unwrap();
    assert!(
        inspect(&w, "REQ-1", Target::Baseline("BASE-1".into()))
            .comparison
            .is_none()
    );
}
fn repo_fixture(w: &Workspace) {
    for (path, text) in [
        ("src/main.rs", "fn old() {}\n"),
        ("openwiki/overview.md", "# Old documented behavior\n"),
    ] {
        workspace::atomic_write(
            &w.path(&format!("01_Sources/Assets/repository/{path}"))
                .unwrap(),
            text.as_bytes(),
        )
        .unwrap();
    }
    sources::add_repo(
        w,
        "test",
        "01_Sources/Assets/repository",
        "openwiki",
        &["src".into()],
    )
    .unwrap();
    sources::sync(&Records::load(w).unwrap(), "test").unwrap();
    for (id, path) in [
        ("EVD-CODE", "src/main.rs"),
        ("EVD-WIKI", "openwiki/overview.md"),
    ] {
        sources::evidence(
            &Records::load(w).unwrap(),
            sources::Evidence {
                id,
                claim: "Synthetic recorded statement",
                source: None,
                locator: None,
                repo: Some("test"),
                path: Some(path),
                start: Some(1),
                end: Some(1),
            },
        )
        .unwrap();
    }
}
#[test]
fn source_diff_uses_registered_snapshots_and_never_reads_live_repository() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (_dir, w) = fixture();
    repo_fixture(&w);
    assert_eq!(
        inspect(&w, "EVD-CODE", Target::Source)
            .comparison
            .unwrap()
            .status,
        "unchanged"
    );
    std::fs::write(
        w.root.join("01_Sources/Assets/repository/src/main.rs"),
        "fn updated() {}\n",
    )
    .unwrap();
    std::fs::write(
        w.root
            .join("01_Sources/Assets/repository/openwiki/overview.md"),
        "# New documented behavior\n",
    )
    .unwrap();
    assert_eq!(
        inspect(&w, "EVD-CODE", Target::Source)
            .comparison
            .unwrap()
            .status,
        "unchanged"
    );
    sources::sync(&Records::load(&w).unwrap(), "test").unwrap();
    // Removing the live repository proves inspection uses only captured files.
    std::fs::remove_dir_all(w.root.join("01_Sources/Assets/repository")).unwrap();
    let before = tree(&w);
    for (id, kind) in [
        ("EVD-CODE", "observed_implementation"),
        ("EVD-WIKI", "documented_behavior"),
    ] {
        let records = Records::load(&w).unwrap();
        let edges = pm_agent::traceability::lineage(&records, id).unwrap();
        assert!(matches!(
            edges[0].pin,
            pm_agent::traceability::Pin::Stale(_)
        ));
        let c = inspect(&w, id, Target::Source).comparison.unwrap();
        assert!(c.status.starts_with("changed"));
        assert_eq!(c.basis["assertion_type"], kind);
        assert_ne!(c.basis["old_snapshot"], c.basis["new_snapshot"]);
        assert_ne!(
            c.diff.as_ref().unwrap().old_sha256,
            c.diff.as_ref().unwrap().new_sha256
        );
    }
    assert_eq!(tree(&w), before);
}
#[test]
fn missing_snapshot_files_are_not_misreported_as_deleted_and_tampering_fails() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (_dir, w) = fixture();
    repo_fixture(&w);
    std::fs::remove_file(w.root.join("01_Sources/Assets/repository/src/main.rs")).unwrap();
    sources::sync(&Records::load(&w).unwrap(), "test").unwrap();
    let c = inspect(&w, "EVD-CODE", Target::Source).comparison.unwrap();
    assert!(c.status.starts_with("not_captured"));
    assert!(c.diff.is_none());
    let e = records::read(&w, "01_Sources/Evidence/EVD-CODE.md").unwrap();
    let snapshot = e.metadata["snapshot_id"].as_str().unwrap();
    let pinned = w
        .root
        .join(format!("03_Systems/Snapshots/{snapshot}/files/src/main.rs"));
    std::fs::write(&pinned, "corrupted").unwrap();
    assert!(
        inspect(&w, "EVD-CODE", Target::Source)
            .comparison_error
            .unwrap()
            .contains("hash mismatch")
    );
    assert!(
        inspect(&w, "REQ-1", Target::Source)
            .comparison_error
            .unwrap()
            .contains("evidence")
    );
}
#[test]
fn diffs_reconstruct_both_inputs_and_bound_expensive_cases() {
    let mut texts = vec![String::new()];
    for first in ["a\n", "b\n", "中文\r\n", "x\t\u{1b}\n"] {
        for second in ["", "a", "b\n", "中文\r\n"] {
            texts.push(format!("{first}{second}"));
        }
    }
    for a in &texts {
        for b in &texts {
            let d = inspection::diff(a, b).unwrap();
            for (excluded, final_newline, expected) in
                [('+', d.old_final_newline, a), ('-', d.new_final_newline, b)]
            {
                let selected = d
                    .lines
                    .iter()
                    .filter(|l| l.kind != excluded)
                    .collect::<Vec<_>>();
                let mut restored = String::new();
                for (i, l) in selected.iter().enumerate() {
                    assert_eq!(if excluded == '+' { l.old } else { l.new }, Some(i + 1));
                    restored.push_str(&l.text);
                    if i + 1 < selected.len() || final_newline {
                        restored.push('\n');
                    }
                }
                assert_eq!(&restored, expected);
            }
        }
    }
    let a = "old\n".repeat(1100);
    let b = "new\n".repeat(1100);
    let d = inspection::diff(&a, &b).unwrap();
    assert!(d.algorithm.contains("coarse"));
    assert_eq!(d.lines.len(), 2200);
    assert!(inspection::diff(&"x\n".repeat(20_001), "").is_err());
}
#[tokio::test]
async fn agent_tool_and_cli_report_explicit_comparison_failures() {
    let (_dir, w) = fixture();
    let before = tree(&w);
    let args = json!({"command":"inspect","args":["REQ-1"]});
    assert!(!tools::requires_approval("pm", &args));
    let result = tools::execute(&w, "pm", &args).await.unwrap();
    assert_eq!(result["successful"], true);
    assert_eq!(result["id"], "REQ-1");
    let result = tools::run_pm(
        &w,
        "inspect",
        &["REQ-1".into(), "--baseline".into(), "MISSING".into()],
    )
    .await
    .unwrap();
    assert_eq!(result["successful"], false);
    assert!(
        result["stderr"]
            .as_str()
            .unwrap()
            .contains("Comparison unavailable")
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .args([
            "--vault",
            w.root.to_str().unwrap(),
            "pm",
            "inspect",
            "REQ-1",
        ])
        .env("PATH", "")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut after = tree(&w);
    assert_eq!(
        after.remove(".pm-agent/workspace.lock"),
        Some(workspace::hash(b""))
    );
    assert_eq!(after, before);
}

#[test]
fn semantic_lineage_keeps_navigation_and_context_reads_out_of_scope() {
    use pm_agent::traceability::{Pin, Relation, lineage};
    let (_dir, w) = fixture();
    put(
        &w,
        "05_Backlog/PBI-A.md",
        json!({"id":"PBI-A","type":"pbi","satisfies":["REQ-1"]}),
        "AC-01: Print.\n[[TC-A]]",
    );
    let item = records::read(&w, "05_Backlog/PBI-A.md").unwrap();
    put(
        &w,
        "08_Verification/TC-A.md",
        json!({"id":"TC-A","type":"testcase","requirements":["REQ-1"],"covers_ac":["PBI-A#AC-01"],"sources":[{"resource":item.path,"sha256":item.hash},{"resource":"00_Governance/Project.md","sha256":"0".repeat(64)}]}),
        "[[Project]]",
    );
    let before = tree(&w);
    let mut r = Records::load(&w).unwrap();
    let edges = lineage(&r, "TC-A").unwrap();
    assert_eq!(edges.len(), 3);
    assert!(edges.iter().any(|e| e.relation == Relation::CoversAc
        && e.locator == Some("AC-01")
        && e.pin == Pin::Current));
    assert!(
        edges
            .iter()
            .any(|e| e.derived && e.relation == Relation::Satisfies && e.pin == Pin::Absent)
    );
    assert!(
        inspect(&w, "PROJECT-TEST", Target::Impact)
            .candidates
            .iter()
            .any(|c| c.id == "TC-A")
    );
    let pbi = r.active.iter_mut().find(|d| d.kind == "pbi").unwrap();
    pbi.hash = "1".repeat(64);
    assert!(
        lineage(&r, "TC-A")
            .unwrap()
            .iter()
            .any(|e| matches!(e.pin, Pin::Stale(_)))
    );
    assert_eq!(tree(&w), before);
}

#[test]
fn lineage_rejects_wrong_scope_ambiguous_identity_and_cycles() {
    use pm_agent::traceability::lineage;
    let (_dir, w) = fixture();
    put(
        &w,
        "05_Backlog/PBI-A.md",
        json!({"id":"PBI-A","type":"pbi","satisfies":["REQ-1"]}),
        "AC-01: Print.",
    );
    put(
        &w,
        "05_Backlog/PBI-B.md",
        json!({"id":"PBI-B","type":"pbi","depends_on":["PBI-A"]}),
        "AC-01: Other.",
    );
    put(
        &w,
        "08_Verification/TC-A.md",
        json!({"id":"TC-A","type":"testcase","requirements":["REQ-1"],"covers_ac":["PBI-A#AC-01"]}),
        "",
    );
    let mut r = Records::load(&w).unwrap();
    let idx = r
        .active
        .iter()
        .position(|d| d.id.as_deref() == Some("PBI-A"))
        .unwrap();
    for (field, reference) in [
        ("depends_on", "PBI-A"),
        ("depends_on", "PBI-B"),
        ("satisfies", "PBI-B"),
        ("satisfies", "missing"),
        ("satisfies", "[[REQ-1#^missing|alias]]"),
    ] {
        let original = r.active[idx].metadata.clone();
        r.active[idx].metadata[field] = json!([reference]);
        let error = lineage(&r, "PBI-A").unwrap_err();
        if field == "satisfies" {
            let link = error
                .downcast_ref::<pm_agent::traceability::LinkError>()
                .unwrap();
            assert_eq!(link.reference, reference);
            assert_eq!(link.expected, ["requirement"]);
        }
        r.active[idx].metadata = original;
    }
    r.active[idx].body = "AC-02: Only.".into();
    assert!(lineage(&r, "TC-A").is_err());
    r.active[idx].body = "AC-01: First.\nAC-01: Second.".into();
    assert!(lineage(&r, "TC-A").is_err());
    let mut duplicate = r.by_id("REQ-1").unwrap().clone();
    duplicate.path = "04_Requirements/other.md".into();
    r.active.push(duplicate);
    assert!(lineage(&r, "PBI-A").is_err());
}

#[test]
fn lineage_reads_captured_v022_provenance_without_granting_review() {
    use pm_agent::traceability::{Pin, Relation, lineage};
    let (_dir, w) = fixture();
    let data: Value =
        serde_json::from_str(include_str!("fixtures/source-journal-022.json")).unwrap();
    for (path, text) in data["files"].as_object().unwrap() {
        workspace::atomic_write(&w.path(path).unwrap(), text.as_str().unwrap().as_bytes()).unwrap();
    }
    let before = tree(&w);
    let r = Records::load(&w).unwrap();
    let edges = lineage(&r, "TC-CURRENT").unwrap();
    let source = edges
        .iter()
        .find(|s| s.relation == Relation::Source)
        .unwrap();
    assert_eq!(source.locator, Some("line 1"));
    assert_eq!(source.target.id.as_deref(), Some("SRC-REG"));
    assert_eq!(source.pin, Pin::Current);
    assert_eq!(source.claim_verified, Some(false));
    assert!(source.derived);
    assert_eq!(
        edges
            .iter()
            .filter(|s| s.relation == Relation::CoversAc)
            .count(),
        2
    );
    assert_eq!(tree(&w), before);
}

#[test]
fn run_lineage_stops_at_case_and_compares_only_recorded_requirement_tokens() {
    use pm_agent::traceability::{Pin, Relation, lineage};
    let (_dir, w) = fixture();
    let req = records::read(&w, "04_Requirements/REQ-1.md").unwrap();
    let token = records::fingerprint(&req).unwrap();
    put(
        &w,
        "08_Verification/TC-A.md",
        json!({"id":"TC-A","type":"testcase","requirements":["MISSING"]}),
        "Revised design",
    );
    put(
        &w,
        "08_Verification/RUN-A.md",
        json!({"id":"RUN-A","type":"test_run","cases":["TC-A"],"requirement_versions":[token]}),
        "",
    );
    let mut r = Records::load(&w).unwrap();
    let edges = lineage(&r, "RUN-A").unwrap();
    assert_eq!(edges.len(), 2);
    assert!(
        edges
            .iter()
            .any(|s| s.relation == Relation::RequirementVersion && s.pin == Pin::Current)
    );
    let req = r
        .active
        .iter_mut()
        .find(|d| d.kind == "requirement")
        .unwrap();
    req.body.push_str("changed");
    assert!(
        lineage(&r, "RUN-A")
            .unwrap()
            .iter()
            .any(|s| s.pin == Pin::Stale(&token))
    );
    let req = r
        .active
        .iter_mut()
        .find(|d| d.kind == "requirement")
        .unwrap();
    req.body.truncate(req.body.len() - 7);
    req.metadata["version"] = json!(2);
    assert!(
        lineage(&r, "RUN-A")
            .unwrap()
            .iter()
            .any(|s| s.pin == Pin::Stale(&token))
    );
}

#[test]
fn repository_lineage_checks_the_exact_captured_range() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    use pm_agent::traceability::{Pin, lineage};
    let (_dir, w) = fixture();
    repo_fixture(&w);
    let mut r = Records::load(&w).unwrap();
    assert_eq!(lineage(&r, "EVD-CODE").unwrap()[0].pin, Pin::Current);
    let idx = r
        .active
        .iter()
        .position(|d| d.id.as_deref() == Some("EVD-CODE"))
        .unwrap();
    for locator in ["L0-L1", "L2-L1", "L1-L2", "wrong"] {
        r.active[idx].metadata["locator"] = json!(locator);
        assert!(lineage(&r, "EVD-CODE").is_err());
    }
    r.active[idx].metadata["locator"] = json!("L1-L1");
    let snapshot = r.active[idx].metadata["snapshot_id"].as_str().unwrap();
    std::fs::write(
        w.root
            .join(format!("03_Systems/Snapshots/{snapshot}/files/src/main.rs")),
        "tampered",
    )
    .unwrap();
    assert!(lineage(&r, "EVD-CODE").is_err());
}

#[test]
fn single_requirement_inference_and_consumer_views_use_the_same_case() {
    use pm_agent::traceability::{Relation, lineage, report};
    let (_dir, w) = fixture();
    put(
        &w,
        "04_Requirements/REQ-2.md",
        json!({"id":"REQ-2","type":"requirement","version":1}),
        "Other",
    );
    put(
        &w,
        "05_Backlog/PBI-A.md",
        json!({"id":"PBI-A","type":"pbi","work_type":"feature","satisfies":["REQ-1"]}),
        "AC-01: Print.",
    );
    let mut tc = json!({"id":"TC-A","type":"testcase","covers_ac":["PBI-A#AC-01"]});
    for requirements in [
        None,
        Some(json!([])),
        Some(json!(["REQ-2"])),
        Some(json!(["[[REQ-1#^absent]]"])),
        Some(json!(["REQ-1", "REQ-1"])),
        Some(json!(["REQ-1"])),
    ] {
        if let Some(ref req) = requirements {
            tc["requirements"] = req.clone();
        }
        put(&w, "08_Verification/TC-A.md", tc.clone(), "Design");
        let r = Records::load(&w).unwrap();
        let coverage = report(&r).unwrap();
        let valid = requirements.is_none() || requirements == Some(json!(["REQ-1"]));
        assert_eq!(
            coverage["mapping_diagnostics"]
                .as_array()
                .unwrap()
                .is_empty(),
            valid
        );
        let trace = lineage(&r, "TC-A");
        assert_eq!(trace.is_ok(), valid, "{requirements:?}");
        if valid {
            let trace = trace.unwrap();
            assert_eq!(
                trace
                    .iter()
                    .filter(|s| s.relation != Relation::Requirements)
                    .map(|s| s.relation)
                    .collect::<Vec<_>>(),
                [Relation::CoversAc, Relation::Satisfies]
            );
            assert_eq!(
                coverage["pbi_design"]["PBI-A"]["acceptance_criteria"]["AC-01"],
                json!(["TC-A"])
            );
            let req = coverage["coverage"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["requirement"] == "REQ-1")
                .unwrap();
            assert_eq!(req["design_freshness"]["TC-A"]["status"], "legacy_unpinned");
            assert!(!inspect(&w, "PBI-A", Target::Impact).candidates.is_empty());
            assert_eq!(
                baselines::impact(&r, "PBI-A").unwrap()["affected"],
                json!(["TC-A"])
            );
            assert!(
                inspect(&w, "REQ-1", Target::Impact)
                    .candidates
                    .iter()
                    .any(|c| c.id == "TC-A")
            );
        }
    }
    let pbi = records::read(&w, "05_Backlog/PBI-A.md").unwrap();
    tc["sources"] = json!([{"resource":pbi.path,"sha256":"0".repeat(64)}]);
    put(&w, "08_Verification/TC-A.md", tc, "Design");
    let r = Records::load(&w).unwrap();
    let report = report(&r).unwrap();
    assert!(
        report["coverage"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["design_freshness"]["TC-A"]["status"] == "review_required")
    );
    assert!(
        inspect(&w, "PBI-A", Target::Impact)
            .candidates
            .iter()
            .any(|c| c.id == "TC-A")
    );
    assert_eq!(
        baselines::impact(&r, "PBI-A").unwrap()["affected"],
        json!(["TC-A"])
    );
}

#[test]
fn bare_evidence_affects_the_same_consumers_as_wiki_syntax() {
    use pm_agent::traceability::{Pin, Relation, lineage};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (_dir, w) = fixture();
    repo_fixture(&w);
    let path = "04_Requirements/BRD-A.md";
    let meta = json!({"type":"brd","id":"BRD-A","evidence":["EVD-CODE"]});
    put(&w, path, meta.clone(), "Claim");
    let mut r = Records::load(&w).unwrap();
    let trace = lineage(&r, "BRD-A").unwrap();
    assert_eq!(trace[0].relation, Relation::Evidence);
    assert_eq!(trace[1].relation, Relation::Repository);
    assert_eq!(trace[1].pin, Pin::Current);
    assert!(
        inspect(&w, "EVD-CODE", Target::Impact)
            .candidates
            .iter()
            .any(|c| c.id == "BRD-A")
    );
    assert_eq!(
        baselines::impact(&r, "EVD-CODE").unwrap()["affected"],
        json!(["BRD-A"])
    );
    let idx = r
        .active
        .iter()
        .position(|d| d.kind == "repository")
        .unwrap();
    let original = r.active[idx].clone();
    for value in [json!("other"), Value::Null] {
        r.active[idx].metadata["repo_id"] = value;
        assert!(lineage(&r, "BRD-A").is_err());
    }
    r.active[idx] = original;
    r.active[idx].path = "03_Systems/Repositories/.private/REPO-test.md".into();
    assert!(lineage(&r, "EVD-CODE").is_err());
    put(&w, path, meta, "[[EVD-CODE]]");
    let r = Records::load(&w).unwrap();
    assert_eq!(lineage(&r, "BRD-A").unwrap().len(), 2);
    assert!(
        inspect(&w, "EVD-CODE", Target::Impact)
            .candidates
            .iter()
            .any(|c| c.id == "BRD-A")
    );
    assert_eq!(
        baselines::impact(&r, "EVD-CODE").unwrap()["affected"],
        json!(["BRD-A"])
    );
}

#[test]
fn first_print_design_does_not_cover_reprint() {
    use pm_agent::traceability::{lineage, report};
    let (_dir, w) = fixture();
    put(
        &w,
        "04_Requirements/REQ-2.md",
        json!({"id":"REQ-2","type":"requirement","version":1}),
        "Reprint",
    );
    let mut p = json!({"id":"PBI-A","type":"pbi","version":1,"work_type":"feature","satisfies":["REQ-1","REQ-2"],"ac_requirements":["AC-01=REQ-1","AC-02=REQ-2"]});
    let tc = json!({"id":"TC-A","type":"testcase","version":1,"covers_ac":["PBI-A#AC-01"]});
    put(
        &w,
        "08_Verification/TC-A.md",
        tc.clone(),
        "Compare case sets",
    );
    for mapping in [
        json!(["AC-01=REQ-1", "AC-02=REQ-2"]),
        json!([]),
        json!(["AC-01=REQ-1", "AC-01=REQ-2"]),
        json!(["AC-01=UNKNOWN"]),
        json!(["AC-01=REQ-1", "AC-03=REQ-2"]),
        json!(["AC-01"]),
    ] {
        let valid = mapping == json!(["AC-01=REQ-1", "AC-02=REQ-2"]);
        p["ac_requirements"] = mapping;
        put(
            &w,
            "05_Backlog/PBI-A.md",
            p.clone(),
            "AC-01: Print.\nAC-02: Reprint.",
        );
        let r = Records::load(&w).unwrap();
        let v = report(&r).unwrap();
        for row in v["coverage"].as_array().unwrap() {
            assert_eq!(
                row["cases"],
                if valid && row["requirement"] == "REQ-1" {
                    json!(["TC-A"])
                } else {
                    json!([])
                }
            );
        }
        assert_eq!(lineage(&r, "TC-A").is_ok(), valid);
        if valid {
            assert!(
                !inspect(&w, "REQ-2", Target::Impact)
                    .candidates
                    .iter()
                    .any(|d| d.id == "TC-A")
            );
            let q = "QUESTION-REPRINT";
            let meta=pm_agent::clarification::ask_metadata(&w,&json!({"question":"Which reprint policy?","blocking_scope":"records","affected_ids":["REQ-2"]}),q,"fixture").unwrap();
            put(&w, "07_Decisions/QUESTION-REPRINT.md", meta, "Open");
            let path = "08_Verification/TC-NEW.md";
            let mut next = tc.clone();
            next["id"] = json!("TC-NEW");
            for (ac, clear) in [("AC-01", true), ("AC-02", false)] {
                next["covers_ac"] = json!([format!("PBI-A#{ac}")]);
                let text = workspace::note(next.clone(), "# Test").unwrap();
                assert_eq!(
                    pm_agent::clarification::blockers(&w, path, Some(&text), &[])
                        .unwrap()
                        .is_empty(),
                    clear
                );
            }
        }
        assert_eq!(
            v["mapping_diagnostics"].as_array().unwrap().is_empty(),
            valid
        );
    }
}

#[test]
fn execution_scope_is_frozen_before_remapping() {
    use pm_agent::traceability::report;
    let (_dir, w) = fixture();
    put(
        &w,
        "04_Requirements/REQ-2.md",
        json!({"id":"REQ-2","type":"requirement","version":1}),
        "Reprint",
    );
    let owner = "05_Backlog/PBI-A.md";
    let mut p = json!({"id":"PBI-A","type":"pbi","version":1,"satisfies":["REQ-1","REQ-2"],"ac_requirements":["AC-01=REQ-1","AC-02=REQ-2"]});
    p["sources"] = json!(
        ["04_Requirements/REQ-1.md", "04_Requirements/REQ-2.md"]
            .map(|path| json!({"resource":path,"sha256":records::read(&w,path).unwrap().hash}))
    );
    let body = "AC-01: Print.\nAC-02: Reprint.";
    put(&w, owner, p.clone(), body);
    let tc = "08_Verification/TC-A.md";
    let mut m = json!({"id":"TC-A","type":"testcase","version":1,"covers_ac":["PBI-A#AC-01"],"sources":[{"resource":owner,"sha256":records::read(&w,owner).unwrap().hash}]});
    put(&w, tc, m.clone(), "Compare sets");
    let proof = "08_Verification/PROOF.md";
    put(
        &w,
        proof,
        json!({"id":"PROOF","type":"reference"}),
        "Before and after samples",
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .args([
            "pm",
            "execution-scope",
            "--case",
            "TC-A",
            "--build",
            "v1",
            "--evidence",
            "PROOF",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let frozen: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        frozen["execution_scope"]
            .to_string()
            .contains("PBI-A#AC-01")
    );
    assert!(!frozen["execution_scope"].to_string().contains("REQ-2"));
    let run = "08_Verification/TR-A.md";
    put(
        &w,
        run,
        json!({"id":"TR-A","type":"test_run","executed_at":"2026-10-02T08:00:00Z","executed_by":"QA","environment":"fixture","build":"v1","cases":["TC-A"],"evidence":["PROOF"],"result":"passed","requirement_versions":frozen["requirement_versions"],"execution_scope":frozen["execution_scope"]}),
        "Synthetic",
    );
    let saved = w.read(run).unwrap();
    let passes = || {
        report(&Records::load(&w).unwrap()).unwrap()["coverage"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["passed_runs"] == json!(["TR-A"]))
            .map(|v| v["requirement"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(passes(), vec![json!("REQ-1")]);
    let capture = |e: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args([
                "pm",
                "execution-scope",
                "--case",
                "TC-A",
                "--build",
                "v1",
                "--evidence",
                e,
            ])
            .output()
            .unwrap()
    };
    let sibling = "04_Requirements/REQ-2.md";
    let old = w.read(sibling).unwrap();
    put(
        &w,
        sibling,
        json!({"id":"REQ-2","type":"requirement","version":2}),
        "New reprint",
    );
    assert!(capture("PROOF").status.success());
    workspace::atomic_write(&w.path(sibling).unwrap(), old.as_bytes()).unwrap();
    let mut scheduled = p.clone();
    scheduled["sprint"] = json!(3);
    put(&w, owner, scheduled, body);
    assert_eq!(passes(), vec![json!("REQ-1")]);
    put(&w, owner, p.clone(), &body.replace("Print.", "Changed."));
    assert!(passes().is_empty());
    put(&w, owner, p.clone(), body);
    let mut malformed = records::read(&w, run).unwrap().metadata;
    malformed["execution_scope"]["cases"]["TC-A"]["criteria"]["PBI-A#AC-01"]["requirements"] =
        json!([]);
    put(&w, run, malformed, "Synthetic");
    assert!(passes().is_empty());
    workspace::atomic_write(&w.path(run).unwrap(), saved.as_bytes()).unwrap();
    put(&w, tc, m.clone(), "Different observation");
    assert!(passes().is_empty());
    put(&w, tc, m.clone(), "Compare sets");
    put(
        &w,
        proof,
        json!({"id":"PROOF","type":"reference"}),
        "Different proof",
    );
    assert!(passes().is_empty());
    put(
        &w,
        proof,
        json!({"id":"PROOF","type":"reference"}),
        "Before and after samples",
    );
    let bad = "08_Verification/BAD.md";
    let failed_path = "08_Verification/TR-B.md";
    put(&w, bad, json!({"id":"BAD","type":"reference"}), "failure");
    let f: Value = serde_json::from_slice(&capture("BAD").stdout).unwrap();
    let mut failed = records::read(&w, run).unwrap().metadata;
    failed["id"] = json!("TR-B");
    failed["executed_at"] = json!("2026-10-03T08:00:00Z");
    failed["evidence"] = json!(["BAD"]);
    failed["result"] = json!("failed");
    failed["execution_scope"] = f["execution_scope"].clone();
    put(&w, failed_path, failed, "Synthetic");
    assert!(passes().is_empty());
    put(
        &w,
        bad,
        json!({"id":"BAD","type":"reference"}),
        "corrected failure",
    );
    assert!(passes().is_empty());
    std::fs::remove_file(w.path(bad).unwrap()).unwrap();
    assert!(passes().is_empty());
    std::fs::remove_file(w.path(failed_path).unwrap()).unwrap();
    assert_eq!(passes(), vec![json!("REQ-1")]);
    p["ac_requirements"] = json!(["AC-01=REQ-2", "AC-02=REQ-1"]);
    put(&w, owner, p, body);
    m["sources"][0]["sha256"] = json!(records::read(&w, owner).unwrap().hash);
    put(&w, tc, m, "Compare sets");
    assert!(passes().is_empty());
    assert_eq!(saved, w.read(run).unwrap());
}

#[test]
fn issue_origin_execution_has_no_product_requirement() {
    use pm_agent::traceability::{latest_results, lineage};
    let (_dir, w) = fixture();
    let issue = "07_Decisions/ISSUE-1.md";
    put(
        &w,
        issue,
        json!({"type":"issue","id":"ISSUE-1"}),
        "Duplicate record",
    );
    let owner = "05_Backlog/PBI-BUG.md";
    let pin = |path: &str| json!({"resource":path,"sha256":records::read(&w,path).unwrap().hash});
    put(
        &w,
        owner,
        json!({"type":"pbi","version":1,"work_type":"bug","id":"PBI-BUG","origins":["ISSUE-1"],"sources":[pin(issue)]}),
        "AC-01: Preserve the record.",
    );
    put(
        &w,
        "08_Verification/TC-BUG.md",
        json!({"type":"testcase","id":"TC-BUG","version":1,"covers_ac":["PBI-BUG#AC-01"],"sources":[pin(owner)]}),
        "Verify original record",
    );
    put(
        &w,
        "08_Verification/PROOF.md",
        json!({"type":"reference","id":"PROOF"}),
        "Observed unchanged ID",
    );
    let capture = || {
        std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args([
                "pm",
                "execution-scope",
                "--case",
                "TC-BUG",
                "--build",
                "v1",
                "--evidence",
                "PROOF",
            ])
            .output()
            .unwrap()
    };
    let out = capture();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut run: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(run["requirement_versions"], json!([]));
    run.as_object_mut().unwrap().extend(json!({"id":"TR-BUG","type":"test_run","executed_by":"QA","executed_at":"2026-10-02T08:00:00Z","environment":"test","result":"passed"}).as_object().unwrap().clone());
    put(&w, "08_Verification/TR-BUG.md", run, "Synthetic result");
    let passes = || {
        let r = Records::load(&w).unwrap();
        assert!(
            lineage(&r, "TC-BUG")
                .unwrap()
                .iter()
                .any(|e| e.target.path == issue)
        );
        latest_results(&r, &[r.by_id("TC-BUG").unwrap().clone()], &[])
            .unwrap()
            .contains_key("TC-BUG")
    };
    assert!(passes());
    put(
        &w,
        issue,
        json!({"type":"issue","id":"ISSUE-1"}),
        "Changed expectation",
    );
    assert!(!passes());
    assert!(!capture().status.success());
}

#[test]

fn indirect_sibling() {
    let (_dir, w) = fixture();
    put(
        &w,
        "04_Requirements/REQ-2.md",
        json!({"id":"REQ-2","type":"requirement","version":1}),
        "Reprint",
    );
    put(
        &w,
        "05_Backlog/PBI-A.md",
        json!({"id":"PBI-A","type":"pbi","version":1,"satisfies":["REQ-1","REQ-2"],"ac_requirements":["AC-01=REQ-1","AC-02=REQ-2"]}),
        "AC-01: First print.\nAC-02: Reprint.",
    );
    put(
        &w,
        "03_Systems/Analysis/DES-A.md",
        json!({"id":"DES-A","type":"design","version":1,"sources":[{"resource":"04_Requirements/REQ-2.md","sha256":records::read(&w,"04_Requirements/REQ-2.md").unwrap().hash}]}),
        "Using [[04_Requirements/REQ-2]]",
    );
    put(
        &w,
        "08_Verification/TC-A.md",
        json!({"id":"TC-A","type":"testcase","version":1,"covers_ac":["PBI-A#AC-01"],"sources":[{"resource":"03_Systems/Analysis/DES-A.md","sha256":records::read(&w,"03_Systems/Analysis/DES-A.md").unwrap().hash}]}),
        "Rely on [[03_Systems/Analysis/DES-A]]",
    );
    assert!(
        baselines::impact(&Records::load(&w).unwrap(), "REQ-2").unwrap()["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("TC-A"))
    );
    assert!(
        inspect(&w, "REQ-2", Target::Impact)
            .candidates
            .iter()
            .any(|d| d.id == "TC-A")
    );
}
#[test]
fn mixed_anchors_must_match() {
    let (_dir, w) = fixture();
    put(
        &w,
        "04_Requirements/REQ-1.md",
        json!({"id":"REQ-1","type":"requirement","version":1}),
        "Print ^first\n\nReprint ^again",
    );
    put(
        &w,
        "05_Backlog/PBI-A.md",
        json!({"id":"PBI-A","type":"pbi","version":1,"satisfies":["[[REQ-1#^first]]"]}),
        "AC-01: Print.",
    );
    for (link, valid) in [
        ("[[04_Requirements/REQ-1#^first|Alias]]", true),
        ("[[REQ-1#^again]]", false),
        ("REQ-1", false),
    ] {
        put(
            &w,
            "08_Verification/TC-A.md",
            json!({"id":"TC-A","type":"testcase","requirements":[link],"covers_ac":["PBI-A#AC-01"]}),
            "Print",
        );
        let r = Records::load(&w).unwrap();
        assert_eq!(
            pm_agent::traceability::lineage(&r, "TC-A").is_ok(),
            valid,
            "{link}"
        );
        assert_eq!(
            pm_agent::traceability::report(&r).unwrap()["coverage"][0]["cases"] == json!(["TC-A"]),
            valid
        );
    }
}

#[test]
fn native_trace_distinguishes_direct_derived_and_navigation() {
    let (_dir, w) = fixture();
    put(
        &w,
        "04_Requirements/BRD-T.md",
        json!({"type":"brd","id":"BRD-T","version":1}),
        "# Need",
    );
    put(
        &w,
        "04_Requirements/PRD-T.md",
        json!({"type":"prd","id":"PRD-T","parents":["BRD-T"],"version":1}),
        "# Design",
    );
    put(
        &w,
        "04_Requirements/REQ-T.md",
        json!({"type":"requirement","id":"REQ-T","parents":["PRD-T"]}),
        "[[BRD-T]]",
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .args(["pm", "trace", "REQ-T"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let row: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(row["direct"][0]["id"], "PRD-T");
    assert_eq!(row["direct"].as_array().unwrap().len(), 1);
    assert_eq!(row["derived"][0]["id"], "BRD-T");
    assert_eq!(row["status"], "review_required");
}

#[test]
fn proposed_product_scope_rejects_wrong_anchor_alias_and_cycle() {
    let (_dir, w) = fixture();
    let parent = "04_Requirements/REQ-1.md";
    let pin = json!({"path":parent,"sha256":records::read(&w,parent).unwrap().hash});
    let write = |links: Value, depends: Value| {
        let meta = json!({"type":"pbi","id":"PBI-S","language":"en","title":"Work","doc_status":"draft","work_type":"feature","delivery_status":"proposed","satisfies":links,"depends_on":depends});
        w.save_draft(
            "05_Backlog/PBI-S.md",
            &workspace::note(meta, "# Work\nAC-01: Observe.").unwrap(),
            None,
            std::slice::from_ref(&pin),
        )
    };
    assert!(write(json!(["REQ-1#^missing"]), json!([])).is_err());
    assert!(write(json!(["REQ-1", "[[REQ-1|Other]]"]), json!([])).is_err());
    put(
        &w,
        "05_Backlog/PBI-L.md",
        json!({"type":"pbi","id":"PBI-L","depends_on":["PBI-S"]}),
        "# Other",
    );
    assert!(write(json!(["REQ-1"]), json!(["PBI-L"])).is_err());
}

#[test]
fn navigation_does_not_adopt_a_question_but_typed_scope_does() {
    let (_dir, w) = fixture();
    let meta = pm_agent::clarification::ask_metadata(
        &w,
        &json!({"question":"Which option?","blocking_scope":"records","affected_ids":["REQ-1"]}),
        "QUESTION-1",
        "fixture",
    )
    .unwrap();
    put(&w, "07_Decisions/QUESTION-1.md", meta, "Open");
    let path = "05_Backlog/PBI-N.md";
    for (links, clear) in [(json!([]), true), (json!(["REQ-1"]), false)] {
        let text = workspace::note(
            json!({"type":"pbi","work_type":"feature","id":"PBI-N","satisfies":links}),
            "# Navigation\n\n[[REQ-1]]",
        )
        .unwrap();
        workspace::atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap();
        let trace =
            pm_agent::traceability::trace(&pm_agent::records::Records::load(&w).unwrap(), "PBI-N")
                .unwrap();
        assert_eq!(
            trace["blockers"].as_array().unwrap().is_empty(),
            clear,
            "{trace}"
        );
        assert_eq!(
            pm_agent::clarification::blockers(&w, path, Some(&text), &[])
                .unwrap()
                .is_empty(),
            clear
        );
    }
}

#[test]
fn reviewed_draft_contract_matches_review_and_save() {
    let (_tmp, w) = fixture();
    let brd = "04_Requirements/BRD-1.md";
    let pbi = "05_Backlog/PBI-1.md";
    let dec = "07_Decisions/DEC-1.md";
    put(
        &w,
        brd,
        json!({"type":"brd","id":"BRD-1","version":1}),
        "# Need",
    );
    put(
        &w,
        pbi,
        json!({"type":"pbi","id":"PBI-1","version":1,"work_type":"feature","satisfies":["REQ-1"]}),
        "AC-01: Observe",
    );
    put(
        &w,
        dec,
        json!({"type":"decision","id":"DEC-1","workflow_status":"accepted","decision_evidence":["00_Governance/Project.md"]}),
        "# Candidate",
    );
    let yes = "07_Decisions/DEC-YES.md";
    let unrelated = "07_Decisions/DEC-OTHER.md";
    for (path, id, affected) in [(yes, "DEC-YES", brd), (unrelated, "DEC-OTHER", pbi)] {
        put(
            &w,
            path,
            json!({"type":"decision","id":id,"workflow_status":"accepted","decision_evidence":["00_Governance/Project.md"],"decided_by":"Operator","decided_at":"2026-10-02T09:00:00Z","affected_records":[affected],"sources":confirmed_inputs(&w,affected,"00_Governance/Project.md")}),
            "# Confirmed",
        );
    }
    for (kind, id, mut m, pins, ok) in [
        (
            "plan",
            "PLAN-E",
            json!({"parents":["BRD-1"],"basis":["DEC-YES"]}),
            vec![brd, yes],
            true,
        ),
        (
            "plan",
            "PLAN-F",
            json!({"parents":["BRD-1"],"basis":["DEC-OTHER"]}),
            vec![brd, unrelated],
            false,
        ),
        ("prd", "PRD-A", json!({}), vec![brd], false),
        (
            "prd",
            "PRD-B",
            json!({"parents":["BRD-1"]}),
            vec![brd],
            false,
        ),
        (
            "pbi",
            "PBI-B",
            json!({"work_type":"bug","delivery_status":"proposed"}),
            vec![brd],
            false,
        ),
        (
            "pbi",
            "PBI-F",
            json!({"work_type":"feature","delivery_status":"proposed"}),
            vec![brd],
            false,
        ),
        (
            "plan",
            "PLAN-A",
            json!({"parents":["BRD-1"],"items":["PBI-1"]}),
            vec![brd],
            false,
        ),
        (
            "plan",
            "PLAN-B",
            json!({"parents":["BRD-1"]}),
            vec![brd],
            true,
        ),
        (
            "plan",
            "PLAN-C",
            json!({"parents":["BRD-1"],"basis":["DEC-1"]}),
            vec![brd, dec],
            false,
        ),
        (
            "plan",
            "PLAN-D",
            json!({"parents":["BRD-1"],"items":["PBI-1"]}),
            vec![brd, pbi],
            true,
        ),
    ] {
        let folder = match kind {
            "prd" => "04_Requirements",
            "plan" => "09_Operations",
            _ => "05_Backlog",
        };
        let path = format!("{folder}/{id}.md");
        m.as_object_mut().unwrap().extend(
            json!({"type":kind,"id":id,"title":"Work","language":"en","doc_status":"draft"})
                .as_object()
                .unwrap()
                .clone(),
        );
        let content = workspace::note(m, "# Work\nAC-01: Observe.").unwrap();
        let pins: Vec<_> = pins
            .iter()
            .map(|p| json!({"path":p,"sha256":records::read(&w,p).unwrap().hash}))
            .collect();
        let prepared = pm_agent::grounding::Packet::prepare(
            &w,
            &json!({"path":path,"content":content,"citations":pins}),
        )
        .map(|_| ());
        let saved = w.save_draft(&path, &content, None, &pins);
        assert_eq!(
            (prepared.is_ok(), saved.is_ok()),
            (ok, ok),
            "{id} {prepared:?} {saved:?}"
        );
    }
}

#[test]
fn reviewed_bare_ids_are_not_filenames() {
    let (_tmp, w) = fixture();
    let actual = "03_Systems/Analysis/renamed.md";
    let other = "03_Systems/Analysis/DESIGN-X.md";
    for (path, id) in [(actual, "DESIGN-X"), (other, "DESIGN-OTHER")] {
        put(
            &w,
            path,
            json!({"type":"design","id":id,"version":1}),
            "# Design",
        );
    }
    let path = "09_Operations/PLAN-A.md";
    for (link, target) in [
        ("DESIGN-X", actual),
        (other, other),
        ("[[03_Systems/Analysis/DESIGN-X]]", other),
    ] {
        put(
            &w,
            path,
            json!({"type":"plan","id":"PLAN-A","basis":[link]}),
            "# Plan",
        );
        let r = Records::load(&w).unwrap();
        let trace = pm_agent::traceability::trace(&r, "PLAN-A").unwrap();
        assert_eq!(trace["direct"][0]["path"], target);
        assert_eq!(
            r.targets(Some(&json!([link])), &["design"]).unwrap()[0].path,
            target
        );
        assert_eq!(
            baselines::impact(&r, "DESIGN-X").unwrap()["affected"]
                .as_array()
                .unwrap()
                .contains(&json!("PLAN-A")),
            target == actual
        );
    }
}

fn review_save(w: &Workspace, path: &str, content: &str, inputs: &[&str], ok: bool) {
    let pins: Vec<_> = inputs
        .iter()
        .map(|p| json!({"path":p,"sha256":workspace::hash(w.read(p).unwrap().as_bytes())}))
        .collect();
    let old = w.read(path).ok().map(|s| workspace::hash(s.as_bytes()));
    let result = pm_agent::grounding::Packet::prepare(
        w,
        &json!({"path":path,"content":content,"expected_hash":old,"citations":pins}),
    )
    .map(drop);
    let saved = w.save_draft(path, content, old.as_deref(), &pins);
    assert_eq!(
        (result.is_ok(), saved.is_ok()),
        (ok, ok),
        "{path} {result:?} {saved:?}"
    );
}
#[test]
fn new_product_claim_pins_canonical_evd_and_original() {
    let (_d, w) = fixture();
    let src = "01_Sources/Assets/fact.txt";
    workspace::atomic_write(&w.path(src).unwrap(), b"Limit").unwrap();
    let hash = workspace::hash(b"Limit");
    put(
        &w,
        "01_Sources/Notes/SRC-L.md",
        json!({"id":"SRC-L","type":"source","asset":src,"sha256":hash}),
        "# Limit",
    );
    let actual = "01_Sources/Evidence/Renamed.md";
    let alias = "01_Sources/Evidence/EVD-L.md";
    for (p, id) in [(actual, "EVD-L"), (alias, "EVD-OTHER")] {
        put(
            &w,
            p,
            json!({"type":"evidence","id":id,"source_id":"SRC-L","source_sha256":hash,"locator":"line 1"}),
            "Limit ^first",
        );
    }
    let brd = "04_Requirements/BRD-1.md";
    put(
        &w,
        brd,
        json!({"id":"BRD-1","type":"brd","version":1}),
        "# Project",
    );
    for (i, (link, pins, ok)) in [
        ("EVD-L", vec![brd, alias, src], false),
        (actual, vec![brd], false),
        ("EVD-L", vec![brd, actual], false),
        ("EVD-L#^lost", vec![brd, actual, src], false),
        ("EVD-L#^first", vec![brd, actual, src], true),
        (
            "[[01_Sources/Evidence/Renamed#^first|claim]]",
            vec![brd, actual, src],
            true,
        ),
        (alias, vec![brd, alias, src], true),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("PRD-{i}");
        let content=workspace::note(json!({"id":id,"type":"prd","title":"Limit","language":"en","doc_status":"draft","parents":["BRD-1"],"evidence":[link]}),"# Limit").unwrap();
        review_save(&w, &format!("04_Requirements/{id}.md"), &content, &pins, ok);
    }
}
#[test]
fn scoped_decision_and_upstream_block_replacement() {
    let (_d, w) = fixture();
    let brd = "04_Requirements/BRD-1.md";
    let src = "00_Governance/Project.md";
    let body=workspace::note(json!({"id":"BRD-1","type":"brd","title":"Scope","language":"en","doc_status":"draft","version":1}),"# Scope\n\nScope ^first\n\nAlternative ^second").unwrap();
    workspace::atomic_write(&w.path(brd).unwrap(), body.as_bytes()).unwrap();
    for (key, scope, ok) in [
        ("OTHER", "BRD-1#^second", false),
        ("MISS", "BRD-1#^missing", false),
        ("OK", "[[04_Requirements/BRD-1#^first|Scope]]", true),
    ] {
        let dec = format!("07_Decisions/DEC-{key}.md");
        put(
            &w,
            &dec,
            json!({"id":format!("DEC-{key}"),"type":"decision","workflow_status":"accepted","decided_by":"Pat","decided_at":"2026-10-02T09:00:00Z","affected_records":[scope],"decision_evidence":[src],"sources":confirmed_inputs(&w,brd,src)}),
            "# Decision",
        );
        let draft=workspace::note(json!({"id":format!("PLAN-{key}"),"type":"plan","language":"en","doc_status":"draft","title":"Plan","parents":["BRD-1#^first"],"basis":[dec]}),"# Plan").unwrap();
        review_save(
            &w,
            &format!("09_Operations/PLAN-{key}.md"),
            &draft,
            &[brd, &dec],
            ok,
        );
    }
    let path = "09_Operations/PLAN-OK.md";
    let old = w.read(path).unwrap();
    review_save(&w, brd, &body.replace("^first", "^changed"), &[src], true);
    for text in ["next", "third"] {
        review_save(&w, brd, &body.replace("^first", text), &[src], true);
        assert!(
            !pm_agent::validation::inspect(&w)
                .unwrap()
                .iter()
                .any(|f| f.level == "ERROR" && f.file.ends_with("DEC-OK.md"))
        );
    }
    assert_eq!(w.read(path).unwrap(), old);
    let r = Records::load(&w).unwrap();
    assert_eq!(
        pm_agent::traceability::trace(&r, "DEC-OK").unwrap()["status"],
        "review_required"
    );
    assert_eq!(
        pm_agent::traceability::trace(&r, "PLAN-OK").unwrap()["status"],
        "review_required"
    );
    review_save(&w, path, &old, &[brd, "07_Decisions/DEC-OK.md"], false);
}

#[test]
fn retained_captured_claim_survives_retired_block_without_repinning() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (_dir, w) = fixture();
    repo_fixture(&w);
    let evd = "01_Sources/Evidence/EVD-CODE.md";
    let brd = "04_Requirements/BRD-1.md";
    let before=workspace::note(json!({"id":"BRD-1","type":"brd","title":"Scope","language":"en","version":1,"doc_status":"draft","evidence":["[[EVD-CODE]]"]}),"# Scope\n\nOne ^first\n\nTwo ^second").unwrap();
    workspace::atomic_write(&w.path(brd).unwrap(), before.as_bytes()).unwrap();
    let mut original = vec![];
    for (name, block) in [
        ("A", "BRD-1#^first"),
        ("B", "[[04_Requirements/BRD-1#^first|First]]"),
        ("C", "BRD-1#^second"),
    ] {
        let path = format!("09_Operations/PLAN-{name}.md");
        let body=workspace::note(json!({"id":format!("PLAN-{name}"),"type":"plan","title":"Scope","language":"en","doc_status":"draft","parents":[block]}),"# Scope").unwrap();
        review_save(&w, &path, &body, &[brd], true);
        original.push((path.clone(), w.read(&path).unwrap()));
    }
    let after = before.replace("^first", "^changed");
    let pin = json!({"path":evd,"sha256":workspace::hash(w.read(evd).unwrap().as_bytes())});
    let packet=pm_agent::grounding::Packet::prepare(&w,&json!({"path":brd,"content":after,"expected_hash":workspace::hash(before.as_bytes()),"citations":[pin]})).unwrap();
    assert!(
        packet
            .sources
            .iter()
            .any(|s| s.path.ends_with("/files/src/main.rs"))
    );
    for text in ["changed", "second edit", "third edit"] {
        review_save(&w, brd, &after.replace("One", text), &[evd], true);
    }
    let r = Records::load(&w).unwrap();
    for (p, old) in original {
        assert_eq!(w.read(&p).unwrap(), old);
    }
    for id in ["PLAN-A", "PLAN-B"] {
        let t = pm_agent::traceability::trace(&r, id).unwrap();
        assert_eq!(t["status"], "review_required");
        assert!(t["unresolved_locator"].as_str().unwrap().contains("^first"));
    }
    let valid = pm_agent::traceability::trace(&r, "PLAN-C").unwrap();
    assert!(valid.get("unresolved_locator").is_none());
    assert_eq!(valid["direct"][0]["locator"], "^second");
    assert_eq!(valid["direct"][0]["pin"], "stale");
}

#[test]
fn retired_edge_does_not_hide_invalid_siblings() {
    let (_dir, w) = fixture();
    let path = "04_Requirements/BRD-1.md";
    let plan = "09_Operations/PLAN-X.md";
    let src = "00_Governance/Project.md";
    let before=workspace::note(json!({"id":"BRD-1","type":"brd","title":"Scope","language":"en","version":1,"doc_status":"draft"}),"# Scope

One ^first").unwrap();
    workspace::atomic_write(&w.path(path).unwrap(), before.as_bytes()).unwrap();
    let body=workspace::note(json!({"id":"PLAN-X","type":"plan","title":"Scope","language":"en","doc_status":"draft","parents":["BRD-1#^first"]}),"# Scope").unwrap();
    review_save(&w, plan, &body, &[path], true);
    review_save(
        &w,
        path,
        &before.replace("^first", "^changed"),
        &[src],
        true,
    );
    let mut d = pm_agent::records::read(&w, plan).unwrap();
    for invalid in [
        json!(["ISSUE-MISSING", "PLAN-X"]),
        json!(["PLAN-X", "ISSUE-MISSING"]),
    ] {
        d.metadata["basis"] = invalid;
        put(&w, plan, d.metadata.clone(), &d.body);
        let errors: Vec<_> = pm_agent::validation::inspect(&w)
            .unwrap()
            .into_iter()
            .filter(|f| f.level == "ERROR" && f.file == plan)
            .map(|f| f.message)
            .collect();
        for id in ["ISSUE-MISSING", "PLAN-X"] {
            assert!(
                errors.iter().any(|s| s.contains(&format!("basis: {id}"))),
                "{errors:?}"
            );
        }
    }
    d.metadata["basis"] = json!([]);
    d.metadata["parents"] = json!(["BRD-1#^never"]);
    put(&w, plan, d.metadata.clone(), &d.body);
    assert!(pm_agent::traceability::trace(&Records::load(&w).unwrap(), "PLAN-X").is_err());
}

#[test]
fn retired_product_scopes_are_bound_to_the_observed_decision() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (_dir, w) = fixture();
    repo_fixture(&w);
    let evd = "01_Sources/Evidence/EVD-CODE.md";
    let e = records::read(&w, evd).unwrap();
    let snapshot = e.metadata["snapshot_id"].as_str().unwrap();
    let original = format!("03_Systems/Snapshots/{snapshot}/files/src/main.rs");
    let brd = "04_Requirements/BRD-1.md";
    put(
        &w,
        brd,
        json!({"id":"BRD-1","type":"brd","version":1}),
        "# Project",
    );
    for (id, kind, parent) in [
        ("PRD-1", "prd", brd),
        ("REQ-1", "requirement", "04_Requirements/PRD-1.md"),
    ] {
        let path = format!("04_Requirements/{id}.md");
        let body=workspace::note(json!({"id":id,"type":kind,"version":1,"title":"Scope","language":"en","doc_status":"draft","parents":[parent],"evidence":["EVD-CODE"]}),"# Scope\n\nOld ^first").unwrap();
        review_save(&w, &path, &body, &[parent, evd, &original], true);
        let dec = format!("07_Decisions/DEC-{id}.md");
        put(
            &w,
            &dec,
            json!({"id":format!("DEC-{id}"),"type":"decision","workflow_status":"accepted","decided_by":"Pat","decided_at":"2026-10-02T09:00:00Z","affected_records":[format!("[[{id}#^first|scope]]")],"decision_evidence":["00_Governance/Project.md"]}),
            "# Outcome",
        );
        for change in ["changed", "again"] {
            review_save(
                &w,
                &path,
                &body.replace("^first", change),
                &[parent, evd, &original],
                true,
            );
            let r = Records::load(&w).unwrap();
            let tr = pm_agent::traceability::trace(&r, &format!("DEC-{id}")).unwrap();
            assert_eq!(tr["direct"][0]["retired"], true);
            assert_eq!(tr["direct"][0]["pin"], "unpinned");
        }
        let raw = w.read(&dec).unwrap();
        workspace::atomic_write(
            &w.path(&dec).unwrap(),
            raw.replace("Outcome", "Different").as_bytes(),
        )
        .unwrap();
        assert!(
            pm_agent::traceability::trace(&Records::load(&w).unwrap(), &format!("DEC-{id}"))
                .is_err()
        );
    }
}
#[test]
fn matching_navigation_keeps_exact_retired_scope_only() {
    let (_dir, w) = fixture();
    let path = "04_Requirements/BRD-1.md";
    let src = "00_Governance/Project.md";
    let old=workspace::note(json!({"id":"BRD-1","type":"brd","title":"Scope","language":"en","version":1,"doc_status":"draft"}),"# Title\n\nOld ^first").unwrap();
    workspace::atomic_write(&w.path(path).unwrap(), old.as_bytes()).unwrap();
    let plan = "09_Operations/PLAN-A.md";
    let m = json!({"id":"PLAN-A","type":"plan","language":"en","title":"Plan","doc_status":"draft","parents":["BRD-1#^first"]});
    let body = "# Plan\n\n[[BRD-1#^first]]\n\n[[../04_Requirements/BRD-1#^first|Scope]]\n\n[Scope](../04_Requirements/BRD-1.md#^first)";
    let content = workspace::note(m.clone(), body).unwrap();
    review_save(&w, plan, &content, &[path], true);
    for suffix in ["second", "third"] {
        review_save(&w, path, &old.replace("^first", suffix), &[src], true);
        let findings = pm_agent::validation::inspect(&w).unwrap();
        assert!(
            !findings
                .iter()
                .any(|f| f.file == plan && f.level == "ERROR")
        );
        assert!(
            findings
                .iter()
                .filter(|f| f.file == plan && f.code == "SOURCE_BLOCK_STALE")
                .count()
                >= 4
        );
    }
    review_save(&w, plan, &content, &[path], false);
    for invalid in [
        "[[BRD-1#^other]]",
        "[Bad](../04_Requirements/BRD-1.md#^other)",
    ] {
        put(&w, plan, m.clone(), &format!("{body}\n\n{invalid}"));
        assert!(
            pm_agent::validation::inspect(&w)
                .unwrap()
                .iter()
                .any(|f| f.file == plan && f.code == "LINK" && f.level == "ERROR")
        );
    }
}
#[test]
fn decision_draft_checks_supplied_scope_before_review_and_save() {
    let (_dir, w) = fixture();
    let brd = "04_Requirements/BRD-1.md";
    put(
        &w,
        brd,
        json!({"id":"BRD-1","type":"brd","title":"Scope","language":"en","version":1}),
        "# Title\n\nOld ^first\n\nNew ^second",
    );
    let path = "07_Decisions/DEC-ONE.md";
    for (scope, valid) in [
        (json!(["BRD-1#^lost"]), false),
        (json!(["DEC-ONE"]), false),
        (
            json!(["BRD-1#^first", "[[04_Requirements/BRD-1#^first|one]]"]),
            false,
        ),
        (json!(["BRD-1#^first", "BRD-1#^second"]), true),
    ] {
        let content=workspace::note(json!({"id":"DEC-ONE","type":"decision","language":"en","title":"Scope","workflow_status":"draft","doc_status":"draft","affected_records":scope}),"# Draft").unwrap();
        review_save(&w, path, &content, &[brd], valid);
    }
    let forbidden=workspace::note(json!({"id":"DEC-AUTO","type":"decision","language":"en","title":"Scope","workflow_status":"accepted","doc_status":"draft","affected_records":["BRD-1"],"decision_evidence":["00_Governance/Project.md"],"decided_by":"Operator","decided_at":"2026-10-03T09:00:00Z"}),"# Cannot approve by draft").unwrap();
    review_save(
        &w,
        "07_Decisions/DEC-AUTO.md",
        &forbidden,
        &[brd, "00_Governance/Project.md"],
        false,
    );
    let mut d = records::read(&w, path).unwrap();
    d.metadata["affected_records"] =
        json!(["BRD-1#^first", "[[04_Requirements/BRD-1#^first|same]]"]);
    put(&w, path, d.metadata.clone(), &d.body);
    assert!(
        pm_agent::validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.file == path && f.code == "DEPENDENCY")
    );
    assert!(pm_agent::traceability::trace(&Records::load(&w).unwrap(), "DEC-ONE").is_err());
    d.metadata["affected_records"] = json!(["DEC-TWO"]);
    put(&w, path, d.metadata, &d.body);
    put(
        &w,
        "07_Decisions/DEC-TWO.md",
        json!({"id":"DEC-TWO","type":"decision","workflow_status":"draft","affected_records":["DEC-ONE"]}),
        "# Other",
    );
    assert!(pm_agent::traceability::trace(&Records::load(&w).unwrap(), "DEC-ONE").is_err());
    assert!(
        pm_agent::validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.file == path && f.code == "DEPENDENCY")
    );
}

#[test]
fn reused_label_does_not_transfer_decision_authority() {
    let (_dir, w) = fixture();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    repo_fixture(&w);
    let glossary = "02_Domain/test/CONTEXT.md";
    put(
        &w,
        glossary,
        json!({"id":"LANG-test","type":"glossary","context":"test","title":"Test","language":"en"}),
        "# Test",
    );
    let evd = "01_Sources/Evidence/EVD-CODE.md";
    let brd = "04_Requirements/BRD-1.md";
    let src = "00_Governance/Project.md";
    let v1=workspace::note(json!({"id":"BRD-1","type":"brd","title":"Scope","language":"en","doc_status":"draft","version":1,"owner":"Pat","contexts":["test"],"evidence":["[[EVD-CODE]]"]}),"# Scope\n\nPrint ^first").unwrap();
    workspace::atomic_write(&w.path(brd).unwrap(), v1.as_bytes()).unwrap();
    let dec = "07_Decisions/DEC-1.md";
    put(
        &w,
        dec,
        json!({"id":"DEC-1","type":"decision","workflow_status":"accepted","decided_by":"Pat","decided_at":"2026-10-02T09:00:00Z","affected_records":["[[BRD-1#^first|print]]"],"decision_evidence":[src],"sources":confirmed_inputs(&w,brd,src)}),
        "# Print",
    );
    let before = w.read(dec).unwrap();
    let scoped_plan = |id: &str, basis: &str, scope: &str, ok: bool| {
        let body=workspace::note(json!({"id":id,"type":"plan","language":"en","doc_status":"draft","title":"Plan","parents":[scope],"basis":[basis]}),"# Plan").unwrap();
        review_save(
            &w,
            &format!("09_Operations/{id}.md"),
            &body,
            &[brd, basis],
            ok,
        );
    };
    let plan = |id: &str, basis: &str, ok| scoped_plan(id, basis, "BRD-1#^first", ok);
    let mut legacy = records::read(&w, dec).unwrap().metadata;
    legacy.as_object_mut().unwrap().remove("sources");
    put(&w, dec, legacy, "# Print");
    plan("PLAN-LEGACY", dec, false);
    workspace::atomic_write(&w.path(dec).unwrap(), before.as_bytes()).unwrap();
    plan("PLAN-1", dec, true);
    review_save(
        &w,
        brd,
        &v1.replace("^first", "^changed"),
        &[evd, glossary],
        true,
    );
    review_save(
        &w,
        brd,
        &v1.replace("Print", "Reprint"),
        &[evd, glossary],
        true,
    );
    plan("PLAN-2", dec, false);
    assert_eq!(w.read(dec).unwrap(), before);
    let r = Records::load(&w).unwrap();
    let old = pm_agent::traceability::trace(&r, "DEC-1").unwrap();
    assert_eq!(old["status"], "review_required");
    assert_eq!(old["direct"][0]["retired"], true);
    let approve = |id: &str, scope: &str, evidence: &str| {
        let mut edit = pm_agent::editing::Edit::create(&w, "decision").unwrap();
        for (k, v) in [
            ("id", id),
            ("title", "Reprint"),
            ("workflow_status", "accepted"),
            ("decided_by", "Pat"),
            ("decided_at", "2026-10-03T09:00:00Z"),
            ("decision_evidence", evidence),
            ("affected_records", scope),
        ] {
            edit.apply(&pm_agent::editing::Target::Property(k.into()), v)
                .unwrap();
        }
        edit.apply(&pm_agent::editing::Target::Body, "# Reprint")
            .unwrap();
        edit.save(&w, &edit.preview(&w).unwrap()).unwrap()
    };
    let obs = "07_Decisions/OBS.md";
    put(
        &w,
        obs,
        json!({"id":"OBS","type":"reference","title":"Approval","language":"en"}),
        "Approved ^e",
    );
    let whole = approve("DEC-WHOLE", "BRD-1", "OBS#^e");
    scoped_plan("PLAN-WHOLE", &whole.path, "BRD-1", true);
    plan("PLAN-NARROW", &whole.path, false);
    let evidence = w.read(obs).unwrap();
    workspace::atomic_write(
        &w.path(obs).unwrap(),
        evidence.replace("Approved", "Rescinded").as_bytes(),
    )
    .unwrap();
    scoped_plan("PLAN-STALE", &whole.path, "BRD-1", false);
    let saved = approve("DEC-3", "BRD-1#^first", src);
    plan("PLAN-3", &saved.path, true);
    let original = w.read(src).unwrap();
    workspace::atomic_write(
        &w.path(src).unwrap(),
        format!("{original}\nChanged approval evidence").as_bytes(),
    )
    .unwrap();
    plan("PLAN-WITHDRAWN", &saved.path, false);
    workspace::atomic_write(&w.path(src).unwrap(), original.as_bytes()).unwrap();
    assert!(
        pm_agent::validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.file == dec && f.code == "SOURCE_BLOCK_STALE")
    );

    workspace::atomic_write(&w.path(obs).unwrap(), evidence.as_bytes()).unwrap();
    review_save(
        &w,
        brd,
        &v1.replace("Print", "Export"),
        &[evd, glossary],
        true,
    );
    plan("PLAN-4", &saved.path, false);
    scoped_plan("PLAN-REVISED", &whole.path, "BRD-1", false);
    let renewed = approve("DEC-RENEWED", "BRD-1", "OBS");
    scoped_plan("PLAN-RENEWED", &renewed.path, "BRD-1", true);
}

#[test]
fn direct_plan_adoption_preserves_approved_content_and_sources() {
    let (_dir, w) = fixture();
    let brd = "04_Requirements/BRD-1.md";
    let proof = "00_Governance/Project.md";
    put(
        &w,
        brd,
        json!({"id":"BRD-1","type":"brd","title":"Scope","language":"en","doc_status":"draft","version":1}),
        "# Scope",
    );
    let path = "09_Operations/PLAN-DIRECT.md";
    let meta = json!({"id":"PLAN-DIRECT","type":"plan","language":"en","doc_status":"draft","title":"Plan","parents":["BRD-1"]});
    let orig = workspace::note(meta.clone(), "# Plan draft\n\nPrint ^first").unwrap();
    review_save(&w, path, &orig, &[brd], true);
    let dec = "07_Decisions/DEC-WHOLE.md";
    let approve = |scope: &str| {
        put(
            &w,
            dec,
            json!({"id":"DEC-WHOLE","type":"decision","doc_status":"draft","workflow_status":"accepted","decided_by":"Pat","decided_at":"2026-10-02T09:00:00Z","affected_records":[scope],"decision_evidence":[proof],"sources":confirmed_inputs(&w,path,proof)}),
            "# Print",
        )
    };
    let mut m = meta;
    m["basis"] = json!(["DEC-WHOLE"]);
    let c = workspace::note(m, "# Plan draft\n\nPrint ^first").unwrap();
    approve("PLAN-DIRECT#^first");
    review_save(&w, path, &c, &[brd, dec], false);
    approve("PLAN-DIRECT");
    let old = w.read(path).unwrap();
    review_save(&w, path, &c.replace("Print", "Reprint"), &[brd, dec], false);
    review_save(&w, path, &c, &[brd, dec, proof], false);
    workspace::atomic_write(
        &w.path(path).unwrap(),
        old.replace("Print", "Changed").as_bytes(),
    )
    .unwrap();
    review_save(&w, path, &c, &[brd, dec], false);
    workspace::atomic_write(&w.path(path).unwrap(), old.as_bytes()).unwrap();
    review_save(&w, path, &c, &[brd, dec], true);
    review_save(&w, path, &c, &[brd, dec], true);
    let trace = pm_agent::traceability::trace(&Records::load(&w).unwrap(), "PLAN-DIRECT").unwrap();
    assert_eq!(trace["status"], "structural_only");
    assert!(
        trace["derived"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["approved_predecessor_sha256"] == workspace::hash(old.as_bytes()))
    );
    let downstream=workspace::note(json!({"id":"PLAN-NEXT","type":"plan","language":"en","doc_status":"draft","title":"Next","parents":["BRD-1"]}),"# Next").unwrap();
    review_save(
        &w,
        "09_Operations/PLAN-NEXT.md",
        &downstream,
        &[brd, path],
        true,
    );
    review_save(&w, path, &c.replace("Print", "Reprint"), &[brd, dec], false);
    let impact = |id: &str| baselines::impact(&Records::load(&w).unwrap(), id).unwrap();
    let direct = impact("PLAN-DIRECT");
    assert_eq!(direct["source_review"]["steps"], json!([]));
    assert_eq!(direct["affected"], json!(["PLAN-NEXT"]));
    let decision = impact("DEC-WHOLE");
    assert!(
        decision["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("PLAN-DIRECT"))
    );
    let observation = w.read(proof).unwrap();
    workspace::atomic_write(
        &w.path(proof).unwrap(),
        format!("{observation}\nWithdrawn.").as_bytes(),
    )
    .unwrap();
    let stale = impact("PROJECT-TEST");
    let steps = stale["source_review"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0]["path"], dec);
    assert_eq!(steps[0]["state"], "controlled_review");
    assert_eq!(steps[1]["upstream"], json!([dec]));
    assert_eq!(steps[2]["upstream"], json!([path]));
    workspace::atomic_write(&w.path(proof).unwrap(), observation.as_bytes()).unwrap();
    let initial = w.read(brd).unwrap();
    workspace::atomic_write(
        &w.path(brd).unwrap(),
        format!("{initial}\nChanged scope.").as_bytes(),
    )
    .unwrap();
    let report = impact("BRD-1");
    let review = &report["source_review"];
    assert_eq!(review["frontier"], json!([path]), "{review}");
    assert_eq!(review["steps"][0]["state"], "review_now");
    assert_eq!(review["steps"][1]["state"], "wait_for_upstream");
    assert_eq!(review["steps"][1]["upstream"], json!([path]));
    assert!(
        !report["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("DEC-WHOLE"))
    );
    let r = Records::load(&w).unwrap();
    assert_eq!(
        pm_agent::traceability::trace(&r, "PLAN-DIRECT").unwrap()["status"],
        "review_required"
    );
    assert_eq!(
        pm_agent::traceability::trace(&r, "DEC-WHOLE").unwrap()["status"],
        "structural_only"
    );
    // Without exact adoption proof the same pair of source pins is a real cycle.
    let changed = w.read(path).unwrap().replace("Print", "Reprint");
    workspace::atomic_write(&w.path(path).unwrap(), changed.as_bytes()).unwrap();
    let changed = impact("PLAN-DIRECT");
    assert!(
        changed["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("DEC-WHOLE"))
    );
    let steps = changed["source_review"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert!(
        steps
            .iter()
            .all(|row| row["state"] == "cycle_or_downstream")
    );
}

#[test]
fn context_readiness_distinguishes_missing_from_unusable_and_promoted() {
    for mode in ["full", "delivery-focused"] {
        let (_dir, w) = fixture();
        put(
            &w,
            "00_Governance/Settings.md",
            json!({"type":"project_settings","title":"Settings","language":"en","document_language":"en","agent_language":"en","clarification_mode":mode}),
            "# Settings",
        );
        let path = "04_Requirements/REQ-1.md";
        let verify = |status: &str, contexts: Value, expected: Option<(&str, &str)>| {
            put(
                &w,
                path,
                json!({"type":"requirement","id":"REQ-1","owner":"Fixture","title":"Synthetic","language":"en","version":1,"doc_status":status,"contexts":contexts}),
                "# Scoped draft",
            );
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                .arg("--vault")
                .arg(&w.root)
                .args(["pm", "validate"])
                .output()
                .unwrap();
            let result: Value = serde_json::from_slice(&output.stdout).unwrap();
            let actual: Vec<_> = result["findings"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|f| {
                    f["file"] == path
                        && matches!(
                            f["code"].as_str(),
                            Some("CONTEXT" | "GLOSSARY_UNCONFIRMED" | "PROPERTY_TYPE")
                        )
                })
                .map(|f| (f["code"].as_str().unwrap(), f["level"].as_str().unwrap()))
                .collect();
            assert_eq!(
                actual,
                expected.into_iter().collect::<Vec<_>>(),
                "{mode} {contexts} {status}"
            );
        };
        let error = Some(("CONTEXT", "ERROR"));
        verify("draft", json!([]), Some(("CONTEXT", "WARN")));
        verify("draft", json!([false]), Some(("PROPERTY_TYPE", "ERROR")));
        verify("approved", json!([]), error);
        verify("draft", json!(["enrollment"]), error);
        let glossary = |id: &str, status: &str| {
            put(
                &w,
                &format!("02_Domain/{id}.md"),
                json!({"type":"glossary","context":"enrollment","id":id,"version":1,"doc_status":status,"title":"Enrollment","language":"en"}),
                "# Enrollment",
            )
        };
        glossary("LANG-A", "draft");
        verify("draft", json!(["enrollment"]), None);
        verify(
            "approved",
            json!(["enrollment"]),
            Some(("GLOSSARY_UNCONFIRMED", "ERROR")),
        );
        glossary("LANG-A", "approved");
        verify("approved", json!(["enrollment"]), None);
        glossary("LANG-B", "draft");
        verify("draft", json!(["enrollment"]), error);
    }
}
