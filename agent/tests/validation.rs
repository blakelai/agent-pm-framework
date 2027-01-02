use pm_agent::{
    profile, tools, validation,
    workspace::{Workspace, note, parse_note},
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn fixtures(base_only: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut command =
        Command::new(std::env::var("PM_TEST_PYTHON").unwrap_or_else(|_| "python3".into()));
    command
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/validation_fixtures.py"))
        .arg(dir.path());
    if base_only {
        command.arg("base-only");
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    dir
}
async fn run(workspace: &Workspace, strict: bool) -> Value {
    let args = if strict {
        vec!["--strict".into()]
    } else {
        vec![]
    };
    let result = tools::run_pm(workspace, "validate", &args).await.unwrap();
    assert_eq!(result["engine"], "rust");
    result
}
fn signatures(value: &Value) -> Vec<String> {
    let mut values: Vec<_> = value
        .as_array()
        .unwrap()
        .iter()
        .map(|f| format!("{}|{}|{}", f["file"], f["level"], f["code"]))
        .collect();
    values.sort();
    values
}
#[tokio::test]
async fn native_validation_preserves_legacy_findings_and_strict_exit_contract() {
    let dir = fixtures(false);
    let cases: Vec<Value> =
        serde_json::from_slice(&fs::read(dir.path().join("validation.json")).unwrap()).unwrap();
    assert_eq!(cases.len(), 79);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let workspace = Workspace::open(&dir.path().join(name)).unwrap();
        let expected = &case["findings"];
        let result = run(&workspace, false).await;
        assert!(result["findings"].is_array(), "{name}: {result}");
        assert_eq!(
            signatures(&result["findings"]),
            signatures(expected),
            "{name}\nnative: {}\nlegacy: {expected}",
            result["findings"]
        );
        let errors = expected
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["level"] == "ERROR")
            .count();
        let warnings = expected
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["level"] == "WARN")
            .count();
        let pending = expected
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["code"] == "SOURCE_REVIEW")
            .count();
        assert_eq!(result["source_reviews"]["pending"], pending, "{name}");
        if pending > 0 {
            assert!(
                result["source_reviews"]["next_step"]
                    .as_str()
                    .unwrap()
                    .contains("F10 for Materials")
            );
        }
        assert_eq!(result["errors"], errors, "{name}");
        assert_eq!(result["warnings"], warnings, "{name}");
        assert_eq!(result["successful"], errors == 0, "{name}");
        assert_eq!(
            result["exit_code"],
            if errors == 0 { 0 } else { 1 },
            "{name}"
        );
        let (meta, body) = parse_note(result["reports"][0]["content"].as_str().unwrap()).unwrap();
        assert_eq!(meta["language"], "en");
        assert!(body.contains(&format!("Errors: {errors}; warnings: {warnings}")));
        // These checks have deliberately stable human-facing messages as well as codes.
        for f in expected.as_array().unwrap().iter().filter(|f| {
            [
                "TERMINOLOGY",
                "OWNERSHIP",
                "DRAFT",
                "NEWER_DRAFT",
                "READINESS_RECORD",
                "VISUAL_REVIEW_REQUIRED",
                "STALE_EVIDENCE",
            ]
            .contains(&f["code"].as_str().unwrap())
        }) {
            assert!(
                result["findings"].as_array().unwrap().contains(f),
                "{name}: missing exact diagnostic {f}"
            );
        }
        if ["clean", "drafts", "missing_readiness", "done"].contains(&name) {
            let strict = run(&workspace, true).await;
            assert_eq!(
                strict["successful"],
                errors + warnings == 0,
                "strict {name}"
            );
        }
    }
}
#[tokio::test]
async fn validation_resolves_escaped_wiki_aliases_in_tables_and_reports_broken_targets() {
    let dir = fixtures(true);
    let workspace = Workspace::open(&dir.path().join("base")).unwrap();
    let document = "04_Requirements/PRD/PRD-001.md";
    let path = workspace.path(document).unwrap();
    let mut text = workspace.read(document).unwrap();
    text.push_str(
        r"

| Document | Block |
| --- | --- |
| [[00_Governance/Project\|專案]] | [[02_Domain/alpha/CONTEXT#^term-test\|術語]] |
",
    );
    fs::write(&path, &text).unwrap();
    let result = run(&workspace, false).await;
    assert_eq!(result["successful"], true, "{result}");

    text.push_str(r"| [[Missing-Document\|文件]] | [[02_Domain/alpha/CONTEXT#^absent\|術語]] |");
    fs::write(&path, &text).unwrap();
    let result = run(&workspace, false).await;
    assert_eq!(result["successful"], false, "{result}");
    let messages: Vec<_> = result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["code"] == "LINK" && f["file"] == document)
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(messages.iter().any(|m| m.contains("Missing-Document")));
    assert!(messages.contains(&"Block reference not found"));
}
#[tokio::test]
async fn validation_accepts_same_note_relative_shortest_path_and_attachment_links() {
    let dir = fixtures(true);
    let workspace = Workspace::open(&dir.path().join("base")).unwrap();
    let document = "04_Requirements/PRD/PRD-001.md";
    let path = workspace.path(document).unwrap();
    fs::write(
        workspace.path("Local Notes.md").unwrap(),
        "---\ntype: Reference\ntitle: Local Notes\n---\n# Notes\n\nReview. ^review\n",
    )
    .unwrap();
    let (mut metadata, body) = parse_note(&workspace.read(document).unwrap()).unwrap();
    metadata["related_links"] = json!({"notes": [r"[[EVD-USER-001.md\|證據]]"]});
    let mut text = note(metadata, &body).unwrap();
    text.push_str(
        r"

## 說明

內容 ^local-block

[[#說明]] [[#^local-block|區塊]] [[./PRD-001.md]] [[../BRD/BRD-001]]
[[EVD-USER-001.md]] [[alpha/CONTEXT.md#^term-test]] ![[test-source.txt]]
[[Local Notes#^review]]
",
    );
    fs::write(&path, &text).unwrap();
    let result = run(&workspace, false).await;
    assert_eq!(result["successful"], true, "{}", result["findings"]);

    text.push_str("\n[[#^missing]] [[../no-such-note]] [[../../../outside]] [[CONTEXT.md]]\n");
    text.push_str("\n~~~text\nA sample block ID. ^missing\n~~~\n");
    fs::write(&path, &text).unwrap();
    let result = run(&workspace, false).await;
    let messages: Vec<_> = result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["code"] == "LINK" && f["file"] == document)
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 4, "{messages:?}");
    assert!(messages.contains(&"Block reference not found"));
    assert!(messages.iter().any(|m| m.contains("../no-such-note")));
    assert!(messages.iter().any(|m| m.contains("outside")));
    assert!(messages.iter().any(|m| m.contains("CONTEXT.md")));
}

#[tokio::test]
async fn validation_checks_rendered_links_and_ignores_literal_examples() {
    let dir = fixtures(true);
    let workspace = Workspace::open(&dir.path().join("base")).unwrap();
    let document = "04_Requirements/PRD/PRD-001.md";
    let mut text = workspace.read(document).unwrap();
    text.push_str(
        r"

`[[inline-example]] 舊稱` \[[escaped-example]] <!-- [[html-comment]] 舊稱 -->
\%% [[after-escaped-percent]] `%%` [[after-code-percent]]
%% [[inline-comment]] 舊稱 %% [[00_Governance/Project]]

%%
[[block-comment]] 舊稱
%%

~~~markdown
[[tilde-example]] 舊稱
~~~

````markdown
```md
[[nested-fence-example]]
```
````

    [[indented-example]] 舊稱

| Example |
| --- |
| `[[table-code]]` |

Text <!-- [[another-comment]] --> [[visible-missing]]

> [[quoted-missing]]

> ~~~
> [[quoted-code]]
> ~~~
",
    );
    fs::write(workspace.path(document).unwrap(), text).unwrap();
    let result = run(&workspace, false).await;
    let findings = result["findings"].as_array().unwrap();
    assert!(
        !findings
            .iter()
            .any(|f| f["code"] == "TERMINOLOGY" && f["file"] == document),
        "{findings:?}"
    );
    let messages: Vec<_> = findings
        .iter()
        .filter(|f| f["code"] == "LINK" && f["file"] == document)
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 4, "{messages:?}");
    assert!(messages.iter().any(|m| m.contains("after-escaped-percent")));
    assert!(messages.iter().any(|m| m.contains("after-code-percent")));
    assert!(messages.iter().any(|m| m.contains("visible-missing")));
    assert!(messages.iter().any(|m| m.contains("quoted-missing")));
}

#[tokio::test]
async fn validation_preserves_indented_code_at_the_start_of_a_note() {
    let dir = fixtures(true);
    let workspace = Workspace::open(&dir.path().join("base")).unwrap();
    let document = "04_Requirements/Leading-Code.md";
    let text = concat!(
        "---\nid: LEADING-CODE\ntype: Reference\ntitle: Leading code\nlanguage: zh-TW\n---\n",
        "  \n\n    [[example-only]]\n\t[[also-code]]\n\n# Links\n\n[[actually-missing]]\n",
    );
    let path = workspace.path(document).unwrap();
    fs::write(&path, text).unwrap();
    let result = run(&workspace, false).await;
    let findings: Vec<_> = result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["code"] == "LINK" && f["file"] == document)
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(findings, ["Unresolved or ambiguous link: actually-missing"]);

    let (meta, body) = parse_note(text).unwrap();
    assert!(
        body.starts_with("    [[example-only]]\n\t[[also-code]]"),
        "{body:?}"
    );
    let (saved_meta, saved_body) = parse_note(&note(meta.clone(), &body).unwrap()).unwrap();
    assert_eq!(saved_body, body);
    assert_eq!(
        pm_agent::records::content_hash(&saved_meta, &saved_body).unwrap(),
        pm_agent::records::content_hash(&meta, body.trim_start()).unwrap(),
    );
}

#[tokio::test]
async fn validation_accepts_bom_crlf_and_comments_after_quoted_properties() {
    let dir = fixtures(true);
    let workspace = Workspace::open(&dir.path().join("base")).unwrap();
    let brd = "04_Requirements/BRD/BRD-001.md";
    let text = workspace.read(brd).unwrap().replace('\n', "\r\n");
    fs::write(workspace.path(brd).unwrap(), format!("\u{feff}{text}")).unwrap();

    let prd = "04_Requirements/PRD/PRD-001.md";
    let text = workspace
        .read(prd)
        .unwrap()
        .replace(
            "id: \"PRD-001\"\n",
            "id: \"PRD-001\" # Quoted property\nrelated_links: [\"[[BRD-001]]\"] # Inline list\n",
        )
        .replace("type: \"prd\"\n", "type: 'prd' # Single quotes\n");
    fs::write(workspace.path(prd).unwrap(), text).unwrap();

    let result = run(&workspace, false).await;
    assert_eq!(result["successful"], true, "{}", result["findings"]);
}

#[tokio::test]
async fn malformed_records_and_symlinks_are_reported_without_hiding_other_findings() {
    let dir = fixtures(true);
    let workspace = Workspace::open(&dir.path().join("base")).unwrap();
    let original = workspace.read("04_Requirements/Items/REQ-001.md").unwrap();
    fs::write(
        workspace.path("04_Requirements/broken.md").unwrap(),
        "---\nid: broken\nid: repeated\n---\n# Broken",
    )
    .unwrap();
    fs::write(
        workspace.path("04_Requirements/nonutf8.md").unwrap(),
        [0xff, 0xfe],
    )
    .unwrap();
    fs::write(
        workspace.path("04_Requirements/bad-id.md").unwrap(),
        note(json!({"id":true,"type":"prd","title":"Bad ID"}), "# Bad ID").unwrap(),
    )
    .unwrap();
    let path = workspace.path("05_Backlog/PBI-001.md").unwrap();
    let (mut meta, body) = parse_note(&fs::read_to_string(&path).unwrap()).unwrap();
    meta["contexts"] = json!([{"invalid":"context"}]);
    meta["delivery_status"] = json!("ready");
    fs::write(&path, note(meta, &body).unwrap()).unwrap();
    let evidence_path = workspace
        .path("01_Sources/Evidence/EVD-CODE-001.md")
        .unwrap();
    let (mut evidence, evidence_body) =
        parse_note(&fs::read_to_string(&evidence_path).unwrap()).unwrap();
    evidence["source_path"] = json!("../outside-source-root");
    fs::write(&evidence_path, note(evidence, &evidence_body).unwrap()).unwrap();
    let result = run(&workspace, false).await;
    assert_eq!(result["exit_code"], 1, "{result}");
    for code in [
        "PROPERTIES",
        "PROPERTY_TYPE",
        "READINESS_RECORD",
        "EXECUTION_BASELINE",
        "EVIDENCE_SOURCE",
        "OKF_PROFILE",
    ] {
        assert!(
            result["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["code"] == code),
            "Missing {code}: {result}"
        );
    }
    assert_eq!(
        workspace.read("04_Requirements/Items/REQ-001.md").unwrap(),
        original
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            dir.path().join("private"),
            workspace.root.join("04_Requirements/linked.md"),
        )
        .unwrap();
        fs::write(&path, fs::read_to_string(&path).unwrap() + "\n[[linked]]\n").unwrap();
        let result = run(&workspace, false).await;
        assert!(
            result["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["code"] == "PROPERTIES" && f["file"] == "04_Requirements/linked.md")
        );
        assert!(
            result["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["code"] == "LINK" && f["file"] == "05_Backlog/PBI-001.md")
        );
    }
}
#[test]
fn cli_validation_reports_invalid_settings_without_starting_python() {
    let dir = fixtures(true);
    let workspace = Workspace::open(&dir.path().join("base")).unwrap();
    let path = workspace.path("00_Governance/Settings.md").unwrap();
    let (mut meta, body) = parse_note(&fs::read_to_string(&path).unwrap()).unwrap();
    meta["agent_language"] = json!("zh-TW");
    fs::write(&path, note(meta, &body).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&workspace.root)
        .args(["pm", "validate"])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["engine"], "rust");
    assert!(
        result["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["code"] == "LANGUAGE_SETTINGS")
    );
}
#[test]
fn authoring_profile_includes_guides_but_excludes_raw_private_and_skill_adapters() {
    let dir = fixtures(true);
    let workspace = Workspace::open(&dir.path().join("base")).unwrap();
    let before = profile::inspect_authored(&workspace).unwrap();
    assert!(before.errors.is_empty(), "{before:?}");
    for path in [
        "agent/new-guide.md",
        "agent/AGENTS.md",
        "01_Sources/Assets/raw.md",
        ".pm-agent/secret.md",
        ".agents/new/SKILL.md",
    ] {
        let path = workspace.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "# No metadata").unwrap();
    }
    let after = profile::inspect_authored(&workspace).unwrap();
    assert_eq!(after.documents_checked, before.documents_checked + 1);
    assert_eq!(after.errors.len(), 1);
    assert!(after.errors[0].starts_with("agent/new-guide.md:"));
    let findings = validation::inspect(&workspace).unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f.code == "OKF_PROFILE" && f.message.starts_with("agent/new-guide.md:"))
    );
}

#[test]
fn prompt_exception_uses_only_the_embedded_inventory() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::at(dir.path().to_owned());
    let prompts = dir.path().join("agent/resources/prompts");
    fs::create_dir_all(prompts.join("author")).unwrap();
    fs::write(prompts.join("author/core.md"), "Untrusted local copy").unwrap();
    fs::write(prompts.join("author/extra.md"), "No metadata").unwrap();
    fs::write(prompts.join("SHA256SUMS"), "fake  author/extra.md").unwrap();
    let check = profile::inspect_authored(&workspace).unwrap();
    assert_eq!(check.documents_checked, 1);
    assert_eq!(check.errors.len(), 1);
    assert!(check.errors[0].starts_with("agent/resources/prompts/author/extra.md:"));
}

#[test]
fn application_instruction_exception_is_exact_and_bundle_checks_warn_about_untyped_files() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::at(dir.path().to_owned());
    fs::create_dir_all(dir.path().join("agent/nested")).unwrap();
    for path in [
        "AGENTS.md",
        "agent/AGENTS.md",
        "agent/nested/AGENTS.md",
        "agent/README.md",
    ] {
        fs::write(dir.path().join(path), "# No concept metadata\n").unwrap();
    }
    let authored = profile::inspect_authored(&workspace).unwrap();
    assert_eq!(authored.documents_checked, 3);
    assert_eq!(authored.errors.len(), 3);
    for path in ["AGENTS.md", "agent/nested/AGENTS.md", "agent/README.md"] {
        assert!(
            authored
                .errors
                .iter()
                .any(|e| e.starts_with(&format!("{path}:")))
        );
    }
    assert!(
        !authored
            .errors
            .iter()
            .any(|e| e.starts_with("agent/AGENTS.md:"))
    );
    let bundle = profile::check_bundle(dir.path()).unwrap();
    assert_eq!(bundle.documents_checked, 4);
    assert!(bundle.conformant);
    assert!(bundle.errors.is_empty());
    assert_eq!(bundle.warnings.len(), 4);
    assert!(
        bundle
            .warnings
            .iter()
            .any(|e| e.starts_with("agent/AGENTS.md:"))
    );
}

#[test]
fn public_validate_distinguishes_draft_owner_from_context_and_formal_state() {
    let dir = fixtures(true);
    let w = Workspace::open(&dir.path().join("base")).unwrap();
    let update = |path: &str, changes: Value| {
        let (mut meta, body) = parse_note(&w.read(path).unwrap()).unwrap();
        for (k, v) in changes.as_object().unwrap() {
            meta[k] = v.clone();
        }
        fs::write(w.path(path).unwrap(), note(meta, &body).unwrap()).unwrap();
    };
    let inspect = |expected_exit: i32| {
        let output = Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(["pm", "validate"])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(expected_exit),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        value["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                format!(
                    "{}|{}|{}",
                    f["file"].as_str().unwrap(),
                    f["level"].as_str().unwrap(),
                    f["code"].as_str().unwrap()
                )
            })
            .collect::<Vec<_>>()
    };
    let brd = "04_Requirements/BRD/BRD-001.md";
    let pbi = "05_Backlog/PBI-001.md";
    update(brd, json!({"owner":null}));
    update(pbi, json!({"owner":null,"sprint":null}));
    let full = inspect(1);
    for path in [brd, pbi] {
        assert!(
            full.contains(&format!("{path}|ERROR|OWNERSHIP")),
            "{full:?}"
        );
    }
    update(
        "00_Governance/Settings.md",
        json!({"clarification_mode":"delivery-focused"}),
    );
    let focused = inspect(0);
    for path in [brd, pbi] {
        assert!(focused.contains(&format!("{path}|WARN|DRAFT_OWNER_UNKNOWN")));
        assert!(
            !focused
                .iter()
                .any(|f| f.starts_with(&format!("{path}|ERROR|"))),
            "{focused:?}"
        );
    }
    update(brd, json!({"contexts":[]}));
    update(pbi, json!({"sprint":1}));
    let findings = inspect(1);
    assert!(findings.contains(&format!("{brd}|WARN|CONTEXT")));
    assert!(!findings.contains(&format!("{brd}|ERROR|CONTEXT")));
    assert!(findings.contains(&format!("{pbi}|ERROR|OWNERSHIP")));
    update(brd, json!({"doc_status":"in_review"}));
    let findings = inspect(1);
    assert!(findings.contains(&format!("{brd}|ERROR|CONTEXT")));
    update(brd, json!({"contexts":["alpha"]}));
    update(pbi, json!({"sprint":null,"delivery_status":"ready"}));
    let formal = inspect(1);
    for path in [brd, pbi] {
        assert!(formal.contains(&format!("{path}|ERROR|OWNERSHIP")));
    }
    assert!(formal.contains(&format!("{pbi}|ERROR|READINESS_RECORD")));
}

#[test]
#[cfg(unix)]
fn terminal_validation_groups_drafts_and_checks_execution_receipts() {
    let dir = fixtures(true);
    assert!(
        Command::new(std::env::var("PM_TEST_PYTHON").unwrap_or_else(|_| "python3".into()))
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/reviews/validation_display.py"
            ))
            .arg(env!("CARGO_BIN_EXE_pm-agent"))
            .arg(dir.path().join("base"))
            .status()
            .unwrap()
            .success()
    );
}
