use pm_agent::{
    baselines,
    records::{self, Records},
    tools,
    workspace::{Workspace, atomic_write, note, parse_note},
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn fixtures() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    python(dir.path(), None);
    dir
}
fn python(path: &Path, mode: Option<&str>) {
    let mut command =
        Command::new(std::env::var("PM_TEST_PYTHON").unwrap_or_else(|_| "python3".into()));
    command
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/governance_fixtures.py"))
        .arg(path);
    if let Some(mode) = mode {
        command.arg(mode);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
async fn run(w: &Workspace, command: &str, args: &[&str]) -> Value {
    let args: Vec<_> = args.iter().map(|s| s.to_string()).collect();
    let result = tools::run_pm(w, command, &args).await.unwrap();
    assert_eq!(result["engine"], "rust");
    result
}

#[tokio::test]
async fn settings_block_yaml_is_read_consistently_without_migrating_the_note() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().to_owned());
    let path = "00_Governance/Settings.md";
    let original = "\u{feff}---\r\ntype: project_settings\r\nid: SETTINGS\r\ndocument_language: zh-TW # current locale\r\nagent_language: en\r\ngenerated:\r\n  by: '班務小組'\r\n  options:\r\n    - active: true\r\n      label: '01'\r\ndescription: |-\r\n  Two lines\r\n  of context.\r\n---\r\n\r\n# 班務設定\r\n";
    let put = |content: &str| atomic_write(&w.path(path).unwrap(), content.as_bytes()).unwrap();
    put(original);
    assert_eq!(
        run(&w, "settings", &[]).await["settings"]["document_language"],
        "zh-TW"
    );
    assert_eq!(run(&w, "coverage", &[]).await["exit_code"], 0);
    let raw = tools::execute(&w, "read_document", &json!({"path":path}))
        .await
        .unwrap();
    assert_eq!(raw["content"], original);
    let d = records::read(&w, path).unwrap();
    assert_eq!(
        d.metadata["generated"],
        json!({"by":"班務小組","options":[{"active":true,"label":"01"}]})
    );
    assert_eq!(d.metadata["description"], "Two lines\nof context.");
    assert_eq!(w.read(path).unwrap(), original);

    assert_eq!(
        run(&w, "settings", &["--document-language", "ja-JP"]).await["exit_code"],
        0
    );
    assert_eq!(
        w.read(path).unwrap(),
        original.replace("zh-TW #", "\"ja-JP\" #")
    );
    let updated = records::read(&w, path).unwrap();
    let mut expected = d.metadata;
    expected["document_language"] = json!("ja-JP");
    assert_eq!(updated.metadata, expected);
    assert_eq!(updated.body, d.body);

    let folded = original.replace("zh-TW # current locale", ">- # current locale\r\n  zh-TW");
    put(&folded);
    assert_eq!(w.language().unwrap(), "zh-TW");
    let result = run(&w, "settings", &["--document-language", "ja"]).await;
    assert_ne!(result["exit_code"], 0);
    assert!(result.to_string().contains("Obsidian"));
    assert_eq!(w.read(path).unwrap(), folded);

    for (field, expected) in [
        ("generated:\n  by: [broken}", "file line 6"),
        ("extra:\n  42: numeric-key", "property \"extra\""),
        ("extra: .nan", "property \"extra\""),
        ("extra: !custom tagged", "property \"extra\""),
        ("document_language: fr", "duplicate"),
    ] {
        let text = format!(
            "---\ntype: project_settings\ndocument_language: en\nagent_language: en\n{field}\n---\n# Settings\n"
        );
        put(&text);
        let error = format!("{:#}", records::read(&w, path).unwrap_err());
        assert!(error.contains(path) && error.contains(expected), "{error}");
        assert_ne!(
            run(&w, "settings", &["--document-language", "ja"]).await["exit_code"],
            0
        );
        assert_eq!(w.read(path).unwrap(), text);
    }
    let unrelated = "04_Requirements/REQ-TEST.md";
    atomic_write(&w.path(unrelated).unwrap(), original.as_bytes()).unwrap();
    assert!(records::read(&w, unrelated).is_err());
}

#[tokio::test]
async fn changing_only_a_pbi_mapping_updates_requirement_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let put = |path: &str, meta: Value| {
        atomic_write(
            &dir.path().join(path),
            note(meta, "# Synthetic coverage record")
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
    };
    put(
        "00_Governance/Project.md",
        json!({"type":"project","id":"PROJECT-TEST","title":"Synthetic project","language":"en"}),
    );
    put(
        "00_Governance/Settings.md",
        json!({"type":"project_settings","title":"Synthetic settings","language":"en","document_language":"en","agent_language":"en"}),
    );
    let w = Workspace::open(dir.path()).unwrap();
    let empty = run(&w, "coverage", &[]).await;
    assert_eq!(empty["coverage"], json!([]));
    assert_eq!(empty["exit_code"], 0);
    assert_eq!(
        empty["summary"],
        "No atomic requirements. No traceability to assess."
    );
    for id in ["REQ-A", "REQ-B"] {
        put(
            &format!("04_Requirements/Items/{id}.md"),
            json!({"type":"requirement","id":id,"title":id,"language":"en","version":1,"doc_status":"draft"}),
        );
    }
    for (target, other) in [("REQ-A", "REQ-B"), ("REQ-B", "REQ-A")] {
        put(
            "05_Backlog/PBI-001.md",
            json!({"type":"pbi","id":"PBI-001","title":"Synthetic PBI","language":"en","work_type":"feature","delivery_status":"proposed","satisfies":[format!("[[04_Requirements/Items/{target}]]")]}),
        );
        let result = run(&w, "coverage", &[]).await;
        assert_eq!(result["successful"], true, "{result}");
        assert_eq!(result["summary"], "Requirements have traceability gaps.");
        let rows = result["coverage"].as_array().unwrap();
        let pbis = |id| &rows.iter().find(|row| row["requirement"] == id).unwrap()["pbis"];
        assert_eq!(pbis(target), &json!(["PBI-001"]));
        assert_eq!(pbis(other), &json!([]));
    }
}

#[tokio::test]
async fn governance_matches_legacy_reports_and_baseline_decisions_without_python() {
    let dir = fixtures();
    let cases: Vec<Value> =
        serde_json::from_slice(&fs::read(dir.path().join("cases.json")).unwrap()).unwrap();
    assert_eq!(cases.len(), 34);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let w = Workspace::open(&dir.path().join(name)).unwrap();
        for (key, command, args) in [
            ("coverage", "coverage", vec![]),
            ("status", "status", vec![]),
            ("impact", "impact", vec!["PRD-001"]),
            ("context_impact", "impact", vec!["LANG-alpha"]),
        ] {
            let result = run(&w, command, &args).await;
            assert_eq!(
                result["successful"],
                case.get(format!("{key}_error")).is_none(),
                "{name}/{key}: {result}"
            );
            if result["successful"] == true {
                if command == "coverage" {
                    let rows = result["coverage"].as_array().unwrap();
                    if !rows.is_empty()
                        && rows
                            .iter()
                            .all(|row| row["gaps"].as_array().unwrap().is_empty())
                    {
                        assert_eq!(
                            result["summary"],
                            "All assessed requirements have complete recorded traceability."
                        );
                    }
                }
                let (_, body) =
                    parse_note(result["reports"][0]["content"].as_str().unwrap()).unwrap();
                if command == "coverage" {
                    // Older Vault reports have no per-AC design findings. Compare every
                    // original column and gap after removing only the additional details.
                    let table = body
                        .split("\n## Acceptance criterion design coverage\n")
                        .next()
                        .unwrap();
                    let normalized = table
                        .lines()
                        .map(|line| {
                            let Some((columns, gaps)) =
                                line.strip_suffix(" |").and_then(|s| s.rsplit_once(" | "))
                            else {
                                return line.to_owned();
                            };
                            let original = gaps
                                .split("；")
                                .filter(|g| !g.starts_with("Missing test design for "))
                                .collect::<Vec<_>>();
                            let gaps = if original.is_empty() {
                                "Coverage complete".to_owned()
                            } else {
                                original.join("；")
                            };
                            format!("{columns} | {gaps} |")
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    assert_eq!(
                        normalized.trim(),
                        case[key].as_str().unwrap(),
                        "{name}/{key}"
                    );
                } else {
                    assert_eq!(body.trim(), case[key].as_str().unwrap(), "{name}/{key}");
                }
            }
        }
        let result = run(&w, "fingerprint", &["REQ-001"]).await;
        assert_eq!(
            result["fingerprint"], case["fingerprint"],
            "{name}: {result}"
        );
        if case.get("pinned").is_some() || case.get("pinned_error").is_some() {
            let result = run(&w, "fingerprint", &["REQ-001", "--baseline", "BASE-TEST"]).await;
            assert_eq!(
                result["successful"],
                case.get("pinned_error").is_none(),
                "{name}: {result}"
            );
            if result["successful"] == true {
                assert_eq!(result["fingerprint"], case["pinned"], "{name}");
            }
        }
    }
}
#[test]
fn semantic_hashes_preserve_existing_unicode_numeric_and_annotation_contract() {
    let dir = fixtures();
    let cases: Vec<Value> =
        serde_json::from_slice(&fs::read(dir.path().join("hashes.json")).unwrap()).unwrap();
    assert_eq!(cases.len(), 262);
    for case in cases {
        assert_eq!(
            records::content_hash(&case["meta"], case["body"].as_str().unwrap()).unwrap(),
            case["hash"],
            "{}",
            case["meta"]
        );
        let mut meta = case["meta"].clone();
        meta["doc_status"] = json!("approved");
        meta["baseline_id"] = json!("BASE-TEST");
        assert_eq!(
            records::content_hash(&meta, case["body"].as_str().unwrap()).unwrap(),
            case["hash"]
        );
    }
    let cases: Vec<Value> =
        serde_json::from_slice(&fs::read(dir.path().join("notes.json")).unwrap()).unwrap();
    for case in cases {
        let (meta, body) = records::parse_project_note(case["text"].as_str().unwrap()).unwrap();
        assert_eq!(meta, case["meta"]);
        assert_eq!(body.trim(), case["body"].as_str().unwrap());
        assert_eq!(records::content_hash(&meta, &body).unwrap(), case["hash"]);
    }
}
#[tokio::test]
async fn native_candidates_are_compatible_immutable_and_never_self_approve() {
    let dir = fixtures();
    let w = Workspace::open(&dir.path().join("base")).unwrap();
    let before = w.read("04_Requirements/Items/REQ-001.md").unwrap();
    let args = [
        "--id",
        "BASE-NATIVE",
        "--include",
        "PRD-001",
        "--include",
        "REQ-001",
        "--include",
        "LANG-alpha",
    ];
    let captured = run(&w, "baseline", &args).await;
    assert_eq!(captured["successful"], true, "{captured}");
    assert_eq!(captured["approved"], false);
    python(&w.root, Some("verify-native"));
    assert_eq!(w.read("04_Requirements/Items/REQ-001.md").unwrap(), before);
    assert!(baselines::approval(&Records::load(&w).unwrap(), "BASE-NATIVE").is_err());
    let manifest_path = w
        .path("00_Governance/Baselines/BASE-NATIVE/manifest.json")
        .unwrap();
    let original = fs::read(&manifest_path).unwrap();
    assert_eq!(run(&w, "baseline", &args).await["successful"], false);
    assert_eq!(fs::read(&manifest_path).unwrap(), original);
    let mut manifest: Value = serde_json::from_slice(&original).unwrap();
    manifest["documents"]["REQ-001"]["snapshot"] =
        json!("../../../04_Requirements/Items/REQ-001.md");
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(baselines::load(&w, "BASE-NATIVE").is_err());
    assert_eq!(
        run(
            &w,
            "baseline",
            &["--id", "../outside", "--include", "REQ-001"]
        )
        .await["successful"],
        false
    );
}
#[tokio::test]
async fn settings_packets_and_invalid_inputs_preserve_project_intent() {
    let dir = fixtures();
    let w = Workspace::open(&dir.path().join("base")).unwrap();
    let before = w.read("04_Requirements/Items/REQ-001.md").unwrap();
    let changed = run(&w, "settings", &["--document-language", "jA-jp"]).await;
    assert_eq!(changed["settings"]["document_language"], "ja-JP");
    assert_eq!(w.read("04_Requirements/Items/REQ-001.md").unwrap(), before);
    assert_eq!(
        run(&w, "settings", &["--document-language", "../en"]).await["successful"],
        false
    );
    let packet = run(&w, "prepare", &["review", "--focus", "REQ-001"]).await;
    assert_eq!(packet["successful"], true, "{packet}");
    let (meta, body) = parse_note(packet["reports"][0]["content"].as_str().unwrap()).unwrap();
    assert_eq!(meta["language"], "en");
    assert_eq!(meta["workflow_status"], "prepared");
    assert!(body.contains("Project document language: ja-JP"));
    assert!(body.contains("REQ-001"));
    assert!(!body.contains("REQ-002"));
    assert_eq!(
        run(&w, "prepare", &["unknown-stage"]).await["successful"],
        false
    );
    assert_eq!(run(&w, "coverage", &["--help"]).await["successful"], true);
    assert_eq!(
        run(&w, "coverage", &["--invented"]).await["successful"],
        false
    );
    let duplicate = w.path("05_Backlog/duplicate.md").unwrap();
    fs::write(
        &duplicate,
        note(json!({"id":"PBI-001","type":"pbi"}), "# Duplicate fixture").unwrap(),
    )
    .unwrap();
    assert_eq!(run(&w, "coverage", &[]).await["successful"], false);
    fs::remove_file(&duplicate).unwrap();
    #[cfg(unix)]
    {
        let path = w.path("05_Backlog/PBI-001.md").unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(dir.path().join("passed/05_Backlog/PBI-001.md"), &path).unwrap();
        assert_eq!(run(&w, "coverage", &[]).await["successful"], false);
    }
}
