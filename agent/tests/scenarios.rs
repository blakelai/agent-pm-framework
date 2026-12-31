//! Synthetic planning inputs and the offline scenario CLI.
use pm_agent::{
    scenarios,
    workspace::{self, Workspace},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const A: &str = "05_Backlog/PBI-A.md";
const B: &str = "05_Backlog/PBI-B.md";
const QUESTION: &str = "07_Decisions/QUESTION-1.md";
const REPORT: &str = "06_Delivery/Plan-Report.md";

fn put(w: &Workspace, path: &str, meta: Value, body: &str) {
    write(w, path, &workspace::note(meta, body).unwrap());
}

fn write(w: &Workspace, path: &str, text: &str) {
    workspace::atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap();
}

fn fixture() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().to_owned());
    put(
        &w,
        "00_Governance/Project.md",
        json!({"id":"PROJECT-TEST","type":"project","title":"Synthetic","language":"en"}),
        "# Project",
    );
    put(
        &w,
        "00_Governance/Settings.md",
        json!({"type":"project_settings","title":"Settings","document_language":"en","agent_language":"en","language":"en"}),
        "# Settings",
    );
    write(
        &w,
        "tools/locales/en.json",
        include_str!("../../tools/locales/en.json"),
    );
    put(
        &w,
        "06_Delivery/Planning.md",
        json!({"type":"planning_config","title":"Planning","language":"en","as_of":"2026-11-02"}),
        "# Planning",
    );
    put(
        &w,
        "06_Delivery/Iterations.md",
        json!({"type":"Reference","title":"Iterations","language":"en"}),
        "# Iterations\n\n| Sprint | Start | End | Goal |\n|---|---|---|---|\n| 1 | 2026-11-02 | 2026-11-13 | First |\n| 2 | 2026-11-16 | 2026-11-27 | Second |",
    );
    put(
        &w,
        "06_Delivery/People.md",
        json!({"type":"Reference","title":"People","language":"en"}),
        "# People\n\n| Person | Role | Sprint | Project | FTE | Workdays | Absence | Focus | Reserve |\n|---|---|---|---|---|---|---|---|---|\n| Test | Backend | 1 | PROJECT-TEST | 0.6 | 10 | 0 | 1 | 0 |\n| Test | Backend | 2 | PROJECT-TEST | 0.2 | 10 | 0 | 1 | 0 |",
    );
    put(
        &w,
        "02_Domain/test/CONTEXT.md",
        json!({"id":"LANG-test","type":"glossary","context":"test","title":"Test glossary","language":"en","version":1,"doc_status":"draft"}),
        "# Test glossary",
    );
    put(
        &w,
        QUESTION,
        json!({"id":"QUESTION-1","type":"question","title":"Synthetic question","language":"en","workflow_status":"open"}),
        "# Synthetic question",
    );
    for (path, id, sprint, effort, dependencies) in [
        (A, "PBI-A", Some(1), Some(3), vec![]),
        (B, "PBI-B", Some(2), Some(2), vec!["[[05_Backlog/PBI-A]]"]),
        ("05_Backlog/PBI-C.md", "PBI-C", None, None, vec![]),
    ] {
        let estimate = effort
            .map(|n| {
                format!(
                    "\n\n| Role | O | M | P |\n|---|---|---|---|\n|  Backend  | {n} | {n} | {n} |"
                )
            })
            .unwrap_or_default();
        let meta = json!({"id":id,"type":"pbi","title":id,"language":"en","owner":"Synthetic owner","contexts":["test"],
            "work_type":"enabler","delivery_status":"proposed","origins":["[[07_Decisions/QUESTION-1]]"],"sprint":sprint,
            "depends_on":dependencies,"custom_property":"preserved"});
        let text = workspace::note(
            meta,
            &format!("# {id}\n\n- AC-01: Fixture outcome.{estimate}"),
        )
        .unwrap();
        write(&w, path, &text.replace('\n', "\r\n"));
    }
    put(
        &w,
        REPORT,
        json!({"type":"report","title":"Historical forecast","language":"en"}),
        "# Historical forecast",
    );
    (dir, w)
}

fn cli(w: &Workspace, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pm-agent"));
    cmd.args([
        "--vault",
        w.root.to_str().unwrap(),
        "--config",
        "/missing-provider.toml",
        "scenario",
    ]);
    cmd.args(args).env("PATH", "").output().unwrap()
}

fn value(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn rejected(output: Output, message: &str) {
    assert!(!output.status.success());
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains(message), "{diagnostic}");
}

fn specification() -> tempfile::NamedTempFile {
    let input = tempfile::NamedTempFile::new().unwrap();
    let data = json!({"scenarios":[
        {"id":"Swap","moves":[{"pbi":"PBI-A","sprint":2},{"pbi":"PBI-B","sprint":1}]},
        {"id":"Together","moves":[{"pbi":"PBI-A","sprint":2}]},
        {"id":"MissingEstimate","moves":[{"pbi":"PBI-C","sprint":2}]},
    ]});
    fs::write(input.path(), serde_json::to_vec(&data).unwrap()).unwrap();
    input
}

fn save_comparison(w: &Workspace, input: &Path) -> Value {
    value(cli(
        w,
        &["compare", input.to_str().unwrap(), "--id", "MODEL-1"],
    ))
}

#[test]
fn compares_pinned_capacity_dependencies_and_applies_only_the_reviewed_assignments() {
    let (_dir, w) = fixture();
    let before_a = w.read(A).unwrap();
    let before_b = w.read(B).unwrap();
    let historical_report = w.read(REPORT).unwrap();
    let spec = specification();
    let comparison = save_comparison(&w, spec.path());
    assert_eq!(comparison["simulation"], true);
    assert_eq!(
        comparison["inputs"][A],
        workspace::hash(before_a.as_bytes())
    );
    assert_eq!(
        comparison["inputs"]["tools/locales/en.json"],
        workspace::hash(include_bytes!("../../tools/locales/en.json"))
    );
    let swap = &comparison["scenarios"]["Swap"]["forecast"];
    let together = &comparison["scenarios"]["Together"]["forecast"];
    assert_eq!(swap["caps"][1]["capacity"], 2.0);
    assert_eq!(swap["caps"][1]["effort"], 3.0);
    assert_eq!(together["caps"][1]["effort"], 5.0);
    assert_ne!(swap["messages"], together["messages"]);
    assert!(swap["messages"].to_string().contains("PBI-A"));
    assert_eq!(
        comparison["scenarios"]["MissingEstimate"]["status"],
        "blocked"
    );
    assert!(
        comparison["scenarios"]["MissingEstimate"]["error"]
            .as_str()
            .unwrap()
            .contains("PBI-C")
    );
    assert_eq!(w.read(A).unwrap(), before_a);
    assert_eq!(w.read(B).unwrap(), before_b);
    assert_eq!(w.read(REPORT).unwrap(), historical_report);
    assert_eq!(value(cli(&w, &["show", "MODEL-1"])), comparison);
    let saved = scenarios::load(&w, "MODEL-1").unwrap();
    assert!(saved.describe("Swap").unwrap().contains("Over capacity"));
    rejected(cli(&w, &["review", "MODEL-1", "MissingEstimate"]), "PBI-C");

    let review = value(cli(&w, &["review", "MODEL-1", "Swap"]));
    assert_eq!(review["simulation"], true);
    assert_eq!(review["proposal"]["moves"].as_array().unwrap().len(), 2);
    let token = review["review_sha256"].as_str().unwrap();
    rejected(
        cli(
            &w,
            &["apply", "MODEL-1", "Swap", "--expect-review", "wrong"],
        ),
        "Scenario review changed",
    );
    let people = w.read("06_Delivery/People.md").unwrap();
    write(&w, "06_Delivery/People.md", &people.replace("0.2", "0.3"));
    rejected(
        cli(&w, &["apply", "MODEL-1", "Swap", "--expect-review", token]),
        "Planning inputs changed since simulation",
    );
    assert_eq!(value(cli(&w, &["show", "MODEL-1"])), comparison);
    write(&w, "06_Delivery/People.md", &people);
    let question = w.read(QUESTION).unwrap();
    write(&w, QUESTION, &(question.clone() + "\nOther source text.\n"));
    rejected(
        cli(&w, &["apply", "MODEL-1", "Swap", "--expect-review", token]),
        "Scenario review changed",
    );
    write(&w, QUESTION, &question);
    assert_eq!(w.read(A).unwrap(), before_a);
    assert_eq!(w.read(B).unwrap(), before_b);

    let applied = value(cli(
        &w,
        &["apply", "MODEL-1", "Swap", "--expect-review", token],
    ));
    assert_eq!(applied["status"], "applied");
    assert_eq!(
        w.read(A).unwrap(),
        before_a.replace("sprint: 1\r\n", "sprint: 2\r\n")
    );
    assert_eq!(
        w.read(B).unwrap(),
        before_b.replace("sprint: 2\r\n", "sprint: 1\r\n")
    );
    let audit = w.read(applied["audit_path"].as_str().unwrap()).unwrap();
    assert!(audit.contains("Simulated impact") && audit.contains(token));
    assert_eq!(w.read(REPORT).unwrap(), historical_report);
    rejected(
        cli(&w, &["apply", "MODEL-1", "Swap", "--expect-review", token]),
        "Planning inputs changed since simulation",
    );
}

#[test]
fn failed_batch_audit_rolls_back_all_assignments_and_missing_destinations_are_rejected() {
    let (_dir, w) = fixture();
    let spec = specification();
    let before = [w.read(A).unwrap(), w.read(B).unwrap()];
    save_comparison(&w, spec.path());
    let review = value(cli(&w, &["review", "MODEL-1", "Swap"]));
    // An ordinary file in the intended audit directory's place makes publication fail.
    write(&w, "90_Agent/Runs", "Synthetic writer obstruction");
    let token = review["review_sha256"].as_str().unwrap();
    rejected(
        cli(&w, &["apply", "MODEL-1", "Swap", "--expect-review", token]),
        "rolled back",
    );
    assert_eq!([w.read(A).unwrap(), w.read(B).unwrap()], before);
    assert!(
        !w.path(".pm-agent/planning-scenario-apply.json")
            .unwrap()
            .exists()
    );
    fs::remove_file(w.path("90_Agent/Runs").unwrap()).unwrap();
    let invalid = r#"{"scenarios":[{"id":"A","moves":[{"pbi":"PBI-A"}]},{"id":"B","moves":[{"pbi":"PBI-B","sprint":null}]}]}"#;
    fs::write(spec.path(), invalid).unwrap();
    rejected(
        cli(
            &w,
            &["compare", spec.path().to_str().unwrap(), "--id", "INVALID"],
        ),
        "missing field",
    );
}

#[test]
fn advisory_simulation_does_not_schedule_an_unassigned_estimate() {
    let (_dir, w) = fixture();
    let (mut m, b) = workspace::parse_note(&w.read(A).unwrap()).unwrap();
    m["owner"] = Value::Null;
    m["sprint"] = Value::Null;
    put(&w, A, m.clone(), &b);
    let original = w.read(A).unwrap();
    let report = pm_agent::planning::run(&w, &[]).unwrap();
    let items = &report["forecast"]["items"];
    for (id, state) in [
        ("PBI-A", "estimated_unassigned"),
        ("PBI-B", "assigned"),
        ("PBI-C", "unestimated"),
    ] {
        assert!(
            items
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["id"] == id && i["assignment_status"] == state),
            "{items}"
        );
    }
    let markdown = w.read(REPORT).unwrap();
    assert!(
        markdown
            .lines()
            .any(|l| l.contains("PBI-A") && l.contains("3.00") && l.contains("Unscheduled"))
    );
    assert!(
        markdown
            .lines()
            .any(|l| l.contains("PBI-C") && l.contains("Unestimated") && l.contains("Unscheduled"))
    );
    let model = save_comparison(&w, specification().path());
    assert_eq!(
        model["scenarios"]["Together"]["forecast"]["caps"][1]["effort"],
        5.
    );
    rejected(cli(&w, &["review", "MODEL-1", "Together"]), "OWNERSHIP");
    assert_eq!(w.read(A).unwrap(), original);
    m["owner"] = json!("Synthetic developer");
    put(&w, A, m, &b);
    rejected(
        cli(&w, &["review", "MODEL-1", "Together"]),
        "Planning inputs changed",
    );
}

#[test]
fn native_estimate_headers_preserve_bytes_and_distinguish_unknown_effort() {
    let (_dir, w) = fixture();
    let (mut meta, _) = workspace::parse_note(&w.read(A).unwrap()).unwrap();
    meta["sprint"] = Value::Null;
    let plan = || {
        Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(["--config", "/missing-provider.toml", "pm", "plan"])
            .output()
            .unwrap()
    };
    let write_est = |meta: &Value, table: &str| {
        put(
            &w,
            A,
            meta.clone(),
            &format!("# Work\n\n- AC-01: Outcome.\n\n## Estimates and assumptions\n\n{table}"),
        )
    };
    let row = |h: &str, n: &str| format!("| {h} |\n|---|---|---|---|\n| 開發 | {n} |");
    let good = row("Role | O | M | P", "1 | 2 | 3");
    let alias = row("角色 | O | M | P", "1 | 2 | 3");
    let sample = format!("## Examples\n\n{good}");
    let unrelated = "| Person | Role |\n|---|---|\n| Team | QA |";
    for (t, state) in [
        (good.clone(), "ok"),
        (format!("{good}\n條件式人日，未指派。"), "ok"),
        (format!("{alias}\n\n條件式人日。"), "ok"),
        (format!("{alias}\n測試 | 0.5 | 1 | 1.5 |"), "invalid"),
        (format!("{alias}\n| 開發 | 1 | 2 | 3 |"), "invalid"),
        (
            format!("{alias}\n條件式。\n| 測試 | 1 | 2 | 3 |"),
            "invalid",
        ),
        (alias.clone(), "ok"),
        (format!("{alias}\n\n{sample}"), "ok"),
        (format!("{good}\n\n{alias}"), "invalid"),
        (row("role | O | M | P", "1 | 2 | 3"), "invalid"),
        (row("Team | O | M | P", "1 | 2 | 3"), "invalid"),
        (row("角色 | M | O | P", "1 | 2 | 3"), "invalid"),
        (row("Role | O | M | P", "1 | bad | 3"), "invalid"),
        (row("角色 | O | M | P", "3 | 2 | 1"), "invalid"),
        (row("角色 | O | M | P", " | | "), "missing"),
        (String::new(), "missing"),
        (sample, "missing"),
        (unrelated.into(), "missing"),
        (format!("```md\n{alias}\n```"), "missing"),
    ] {
        write_est(&meta, &t);
        let before = w.read(A).unwrap();
        let result = value(plan());
        assert_eq!(
            pm_agent::validation::inspect(&w)
                .unwrap()
                .iter()
                .any(|f| f.code == "ESTIMATE" && f.file == A),
            state == "invalid",
            "{t}"
        );
        assert_eq!(before, w.read(A).unwrap());
        let f = &result["forecast"];
        let a = f["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == "PBI-A")
            .unwrap();
        assert!(
            f["caps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|c| !c["items"].as_array().unwrap().contains(&json!("PBI-A")))
        );
        if state == "ok" {
            assert_eq!(a["original"], 2.0, "{t} {a}");
            assert_eq!(a["assignment_status"], "estimated_unassigned");
        } else {
            assert_eq!(a["estimate_issue"]["kind"], state, "{t} {a}");
            assert!(a["remaining"].is_null() && a["sprint"].is_null());
            let message = a["estimate_issue"]["message"].as_str().unwrap();
            assert!(message.contains("PBI-A") && message.contains("Role | O | M | P"));
            let mut assigned = meta.clone();
            assigned["sprint"] = json!(1);
            write_est(&assigned, &t);
            let bad = plan();
            assert!(!bad.status.success());
            let problem: Value = serde_json::from_slice(&bad.stdout).unwrap();
            assert!(
                problem["forecast"].is_null()
                    && problem["stderr"].as_str().unwrap().contains("PBI-A")
            );
        }
    }
    let people = "06_Delivery/People.md";
    write(
        &w,
        people,
        &w.read(people).unwrap().replace("Backend", "開發"),
    );
    let b = w.read(B).unwrap().replace("Backend", "開發");
    write(&w, B, &b);
    meta["delivery_status"] = json!("in_progress");
    meta["sprint"] = json!(1);
    for h in ["Role", "角色"] {
        let remaining = row(
            &format!("{h} | Remaining O | Remaining M | Remaining P"),
            "0 | 1 | 2",
        );
        write_est(&meta, &format!("{alias}\n\n{remaining}"));
        let result = value(plan());
        let f = &result["forecast"];
        assert_eq!(f["caps"][0]["effort"], 1.);
        assert_eq!(f["items"][0]["original"], 2.);
    }
    write_est(
        &meta,
        &format!(
            "{alias}\n\n{}",
            row(
                "角色 | Remaining M | Remaining O | Remaining P",
                "0 | 1 | 2"
            )
        ),
    );
    assert!(!plan().status.success());
}

#[test]
fn p2_only_unsectioned_or_designated_estimates_reach_the_move_preview() {
    let (_dir, w) = fixture();
    let (mut m, _) = workspace::parse_note(&w.read(A).unwrap()).unwrap();
    m["sprint"] = Value::Null;
    for (prefix, valid) in [
        ("## Example", false),
        ("### Example", false),
        ("# Work\n\n## Example", false),
        ("", true),
        ("# Work", true),
        ("# Work\n\n## Estimates", true),
        ("# Work\n\n## 估算", true),
        ("## Estimates", true),
        ("## 估算", true),
    ] {
        let text = format!(
            "{prefix}\n\n- AC-01: Fixture outcome.\n\n| 角色 | O | M | P |\n|---|---|---|---|\n| Backend | 1 | 2 | 3 |"
        );
        put(&w, A, m.clone(), &text);
        let before = w.read(A).unwrap();
        let f = value(
            Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                .arg("--vault")
                .arg(&w.root)
                .args(["--config", "/missing-provider.toml", "pm", "plan"])
                .output()
                .unwrap(),
        );
        let item = &f["forecast"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == "PBI-A")
            .unwrap();
        assert_eq!(item["original"].as_f64(), valid.then_some(2.), "{prefix}");
        let e = pm_agent::schedule::propose(&w, A, &workspace::hash(before.as_bytes()), Some(1))
            .unwrap();
        let r = e.preview(&w);
        if prefix.starts_with("# ") {
            assert_eq!(r.is_ok(), valid, "{prefix}: {:?}", r.err());
        } else {
            // Legacy inputs are readable. Editing still requires a document title.
            assert!(r.err().unwrap().to_string().contains("document heading"));
        }
        assert_eq!(before, w.read(A).unwrap());
    }
}

#[test]
fn editor_starts_from_the_same_schedule_as_plan_and_scenario_comparison() {
    use pm_agent::editing::{Edit, Target};
    let (_dir, w) = fixture();
    let plan = pm_agent::planning::run(&w, &[]).unwrap();
    let mut edit = Edit::load(&w, "06_Delivery/People.md").unwrap();
    edit.apply(&Target::Cell(0, 0, 4), "0.4").unwrap();
    let preview = edit.preview(&w).unwrap();
    assert!(preview.planning_changes.iter().any(|line| line.contains(
        "capacity 6.00, demand 3.00, balance 3.00 → capacity 4.00, demand 3.00, balance 1.00"
    )));
    let comparison = save_comparison(&w, specification().path());
    assert_eq!(comparison["current_schedule"]["forecast"], plan["forecast"]);
    assert_eq!(plan["forecast"]["caps"][0]["capacity"], 6.0);
    // Saving an unrelated simulation does not invalidate a reviewed edit.
    edit.save(&w, &preview).unwrap();
    assert_eq!(
        pm_agent::planning::calculate(&w).unwrap().caps[0].capacity,
        4.0
    );
}
