use pm_agent::{
    profile, records, tools,
    workspace::{Workspace, hash, note, parse_note},
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::var("PM_TEST_PYTHON").unwrap_or_else(|_| "python3".into()))
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/source_fixtures.py"))
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    dir
}
async fn run(w: &Workspace, command: &str, args: &[&str]) -> Value {
    tools::run_pm(
        w,
        command,
        &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
    )
    .await
    .unwrap()
}
fn document(root: &Path, path: &str) -> (Value, String) {
    parse_note(&fs::read_to_string(root.join(path)).unwrap()).unwrap()
}
fn without_dates(mut meta: Value) -> Value {
    for key in ["imported_at", "captured_at", "created_at"] {
        meta.as_object_mut().unwrap().remove(key);
    }
    meta
}

#[tokio::test]
async fn imported_sources_preserve_bytes_locators_languages_and_legacy_metadata() {
    let dir = fixture();
    let w = Workspace::open(&dir.path().join("native")).unwrap();
    let legacy = dir.path().join("legacy");
    let expected: Value =
        serde_json::from_slice(&fs::read(dir.path().join("expected.json")).unwrap()).unwrap();
    for case in expected["ingest"].as_array().unwrap() {
        let file = case["file"].as_str().unwrap();
        let result = run(&w, "ingest", &[file]).await;
        assert_eq!(result["successful"], true, "{file}: {result}");
        assert_eq!(result["engine"], "rust");
        let path = case["path"].as_str().unwrap();
        let (meta, body) = document(&w.root, path);
        assert_eq!(
            without_dates(meta.clone()),
            without_dates(case["meta"].clone()),
            "{file}"
        );
        assert_eq!(
            fs::read(w.root.join(meta["asset"].as_str().unwrap())).unwrap(),
            fs::read(file).unwrap()
        );
        if meta["extraction_status"] != "extraction_failed" {
            assert_eq!(body.trim(), case["body"].as_str().unwrap().trim());
        }
        let extracted = format!("01_Sources/Extracted/{}.md", meta["id"].as_str().unwrap());
        let text = fs::read_to_string(w.root.join(&extracted)).unwrap();
        if file.ends_with("pages.pdf") {
            for marker in [
                "page-1",
                "page-2",
                "page-3",
                "Page one",
                "Page two",
                "(No text extracted;",
            ] {
                assert!(text.contains(marker), "{text}");
            }
        } else {
            assert_eq!(text, fs::read_to_string(legacy.join(extracted)).unwrap());
        }
        let amended = note(meta.clone(), &format!("{body}\nHuman annotation")).unwrap();
        fs::write(w.root.join(path), &amended).unwrap();
        assert_eq!(run(&w, "ingest", &[file]).await["successful"], true);
        assert_eq!(fs::read_to_string(w.root.join(path)).unwrap(), amended);
    }
    let source = expected["ingest"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["file"].as_str().unwrap().ends_with("原文.txt"))
        .unwrap();
    let misuse = run(
        &w,
        "evidence",
        &[
            "--id",
            "EVD-MATERIAL",
            "--source",
            source["meta"]["asset"].as_str().unwrap(),
            "--locator",
            "text",
            "--claim",
            "Provided claim",
        ],
    )
    .await;
    assert_eq!(misuse["successful"], false);
    assert!(
        misuse["stderr"]
            .as_str()
            .unwrap()
            .contains(source["meta"]["id"].as_str().unwrap())
    );
    assert!(!w.root.join("01_Sources/Evidence/EVD-MATERIAL.md").exists());
    let result = run(
        &w,
        "evidence",
        &[
            "--id",
            "EVD-MATERIAL",
            "--source",
            source["meta"]["id"].as_str().unwrap(),
            "--locator",
            "text",
            "--claim",
            "Provided claim",
        ],
    )
    .await;
    assert_eq!(result["successful"], true, "{result}");
    let (meta, _) = document(&w.root, "01_Sources/Evidence/EVD-MATERIAL.md");
    assert_eq!(meta["assertion_type"], "reported_need");
    assert_eq!(meta["workflow_status"], "draft");
    assert_eq!(meta["source_sha256"], source["meta"]["sha256"]);
    fs::write(
        w.root.join(source["meta"]["asset"].as_str().unwrap()),
        "tampered",
    )
    .unwrap();
    assert_eq!(
        run(&w, "ingest", &[source["file"].as_str().unwrap()]).await["successful"],
        false
    );
    assert_eq!(
        run(
            &w,
            "evidence",
            &[
                "--id",
                "EVD-TAMPER",
                "--source",
                source["meta"]["id"].as_str().unwrap(),
                "--locator",
                "text",
                "--claim",
                "Claim"
            ]
        )
        .await["successful"],
        false
    );
}

#[tokio::test]
async fn snapshots_and_evidence_match_legacy_and_reject_changed_pinned_bytes() {
    let dir = fixture();
    let w = Workspace::open(&dir.path().join("native")).unwrap();
    let legacy = dir.path().join("legacy");
    let args = [
        "--id",
        "service",
        "--path",
        "01_Sources/Assets/repository",
        "--wiki",
        "openwiki",
        "--code-root",
        "src",
        "--code-root",
        "missing",
    ];
    assert_eq!(run(&w, "repo-add", &args).await["successful"], true);
    let (mut registered, body) = document(&legacy, "03_Systems/Repositories/REPO-service.md");
    registered["latest_snapshot"] = Value::Null;
    assert_eq!(
        document(&w.root, "03_Systems/Repositories/REPO-service.md"),
        (registered, body)
    );
    let result = run(&w, "sync", &["--repo", "service"]).await;
    assert_eq!(result["successful"], true, "{result}");
    let expected: Value =
        serde_json::from_slice(&fs::read(dir.path().join("expected.json")).unwrap()).unwrap();
    assert_eq!(result["reports"][0]["path"], expected["snapshot"]);
    let base = Path::new(expected["snapshot"].as_str().unwrap())
        .parent()
        .unwrap();
    let read_manifest = |root: &Path| {
        serde_json::from_slice::<Value>(&fs::read(root.join(base).join("manifest.json")).unwrap())
            .unwrap()
    };
    let m = read_manifest(&w.root);
    assert_eq!(
        without_dates(m.clone()),
        without_dates(read_manifest(&legacy))
    );
    for path in m["files"].as_object().unwrap().keys() {
        assert_eq!(
            fs::read(w.root.join(base).join("files").join(path)).unwrap(),
            fs::read(legacy.join(base).join("files").join(path)).unwrap()
        );
    }
    let manifest_bytes = fs::read(w.root.join(base).join("manifest.json")).unwrap();
    assert_eq!(
        run(&w, "sync", &["--repo", "service"]).await["successful"],
        true
    );
    assert_eq!(
        fs::read(w.root.join(base).join("manifest.json")).unwrap(),
        manifest_bytes
    );
    for (id, path, claim) in [
        ("EVD-CODE", "src/handler.rs", "Static observation"),
        ("EVD-WIKI", "openwiki/overview.md", "Documented behavior"),
    ] {
        let args = [
            "--id", id, "--repo", "service", "--path", path, "--start", "1", "--end", "3",
            "--claim", claim,
        ];
        assert_eq!(run(&w, "evidence", &args).await["successful"], true);
        let (m, b) = document(&w.root, &format!("01_Sources/Evidence/{id}.md"));
        let (old, old_body) = document(&legacy, &format!("01_Sources/Evidence/{id}.md"));
        assert_eq!(without_dates(m), without_dates(old));
        assert_eq!(b.trim(), old_body.trim());
        assert_eq!(run(&w, "evidence", &args).await["successful"], false);
    }
    fs::write(w.root.join(base).join("files/src/handler.rs"), "tampered\n").unwrap();
    assert_eq!(
        run(&w, "sync", &["--repo", "service"]).await["successful"],
        false
    );
    assert_eq!(
        run(
            &w,
            "evidence",
            &[
                "--id",
                "EVD-TAMPER",
                "--repo",
                "service",
                "--path",
                "src/handler.rs",
                "--start",
                "1",
                "--end",
                "1",
                "--claim",
                "Claim"
            ]
        )
        .await["successful"],
        false
    );
    assert!(!w.root.join("01_Sources/Evidence/EVD-TAMPER.md").exists());
}

#[tokio::test]
async fn source_scope_path_and_argument_errors_do_not_publish_records() {
    let dir = fixture();
    let w = Workspace::open(&dir.path().join("native")).unwrap();
    for args in [
        vec![
            "--id",
            "bad",
            "--path",
            "01_Sources/Assets/repository",
            "--wiki",
            "../../outside",
        ],
        vec!["--id", "../bad", "--path", "01_Sources/Assets/repository"],
        vec![
            "--id",
            "bad",
            "--path",
            "01_Sources/Assets/repository",
            "--code-root",
            "../outside",
        ],
    ] {
        assert_eq!(run(&w, "repo-add", &args).await["successful"], false);
    }
    assert!(!w.root.join("03_Systems/Repositories/REPO-bad.md").exists());
    assert_eq!(
        run(
            &w,
            "repo-add",
            &["--id", "service", "--path", "01_Sources/Assets/repository"]
        )
        .await["successful"],
        true
    );
    fs::write(
        w.root.join("01_Sources/Assets/repository/.openwikiignore"),
        "!src/handler.rs",
    )
    .unwrap();
    assert_eq!(
        run(&w, "sync", &["--repo", "service"]).await["successful"],
        false
    );
    fs::write(
        w.root.join("01_Sources/Assets/repository/.openwikiignore"),
        "**/*.rs\nopenwiki/\n",
    )
    .unwrap();
    assert_eq!(
        run(&w, "sync", &["--repo", "service"]).await["successful"],
        false
    );
    assert_eq!(
        run(&w, "evidence", &["--id", "EVD-MISSING", "--claim", "Claim"]).await["exit_code"],
        2
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            dir.path().join("inputs/原文.txt"),
            w.root.join("01_Sources/Assets/linked.txt"),
        )
        .unwrap();
        assert_eq!(
            run(&w, "ingest", &["01_Sources/Assets/linked.txt"]).await["successful"],
            false
        );
        std::os::unix::fs::symlink(
            dir.path().join("inputs"),
            w.root.join("01_Sources/Assets/repository/linked"),
        )
        .unwrap();
        assert_eq!(
            run(
                &w,
                "repo-add",
                &[
                    "--id",
                    "linked",
                    "--path",
                    "01_Sources/Assets/repository",
                    "--wiki",
                    "linked"
                ]
            )
            .await["successful"],
            false
        );
    }
}

#[tokio::test]
async fn portable_bundles_preserve_attachments_and_use_distinct_core_validation() {
    let dir = fixture();
    let w = Workspace::open(&dir.path().join("legacy")).unwrap();
    let checks: Value =
        serde_json::from_slice(&fs::read(dir.path().join("checks.json")).unwrap()).unwrap();
    for (name, expected) in checks.as_object().unwrap() {
        let path = dir.path().join("checks").join(name);
        let result = run(&w, "okf-check", &[path.to_str().unwrap()]).await;
        let actual = &result["validation"];
        assert_eq!(actual["okf_version"], "0.3");
        // These cases intentionally diverge from the frozen v0.2 oracle.
        if matches!(
            name.as_str(),
            "invalid" | "raw_not_excluded" | "private_not_excluded" | "empty"
        ) {
            let visible = matches!(name.as_str(), "invalid" | "raw_not_excluded");
            assert_eq!(actual["conformant"], true, "{name}: {result}");
            assert_eq!(actual["documents_checked"], usize::from(visible));
            assert_eq!(
                actual["warnings"].as_array().unwrap().len(),
                usize::from(visible)
            );
            assert_eq!(result["successful"], true);
            continue;
        }
        for key in ["conformant", "documents_checked", "scope", "warnings"] {
            assert_eq!(actual[key], expected[key], "{name}: {result}");
        }
        assert_eq!(
            actual["errors"].as_array().unwrap().len(),
            expected["errors"].as_array().unwrap().len()
        );
        assert_eq!(result["successful"], expected["conformant"]);
    }
    let source = w.root.join(".agents/skills/pm-prd/SKILL.md");
    let before = fs::read(&source).unwrap();
    let raw = "01_Sources/Assets/repository/openwiki/overview.md";
    let output = dir.path().join("bundle");
    let result = run(&w, "okf-export", &["--output", output.to_str().unwrap()]).await;
    assert_eq!(result["successful"], true, "{result}");
    assert!(profile::check_bundle(&output).unwrap().conformant);
    assert_eq!(fs::read(&source).unwrap(), before);
    assert_eq!(
        fs::read(output.join(format!("{raw}.txt"))).unwrap(),
        fs::read(w.root.join(raw)).unwrap()
    );
    let (meta, body) = document(&output, "90_Agent/Skills/pm-prd.md");
    assert_eq!(meta["type"], "Agent Skill");
    assert!(!body.contains("[["));
    assert!(body.contains("../../AGENTS.md"));
    let map: Value =
        serde_json::from_slice(&fs::read(output.join("export-map.json")).unwrap()).unwrap();
    assert_eq!(map["paths"]["agent/AGENTS.md"], "agent/AGENTS.md.txt");
    assert_eq!(
        fs::read(output.join("agent/AGENTS.md.txt")).unwrap(),
        fs::read(w.root.join("agent/AGENTS.md")).unwrap()
    );
    assert!(!output.join("agent/AGENTS.md").exists());
    let oracle = dir.path().join("legacy-bundle");
    let legacy_map: Value =
        serde_json::from_slice(&fs::read(oracle.join("export-map.json")).unwrap()).unwrap();
    let visible_paths = legacy_map["paths"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, to)| {
            !to.as_str()
                .unwrap()
                .split('/')
                .any(|part| part.starts_with('.'))
        })
        .map(|(from, to)| (from.clone(), to.clone()))
        .collect::<serde_json::Map<_, _>>();
    assert_eq!(map["paths"], Value::Object(visible_paths));
    for dest in map["paths"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_str)
    {
        if dest.ends_with(".md")
            && !matches!(
                Path::new(dest).file_name().unwrap().to_str(),
                Some("index.md" | "log.md")
            )
        {
            let (meta, body) = document(&output, dest);
            let (expected, expected_body) = document(&oracle, dest);
            assert_eq!(meta, expected, "{dest}");
            assert_eq!(body.trim(), expected_body.trim(), "{dest}");
        }
    }
    for (from, to) in map["paths"].as_object().unwrap() {
        if to.as_str().unwrap().ends_with(".md.txt") {
            assert_eq!(
                hash(&fs::read(w.root.join(from)).unwrap()),
                hash(&fs::read(output.join(to.as_str().unwrap())).unwrap())
            );
        }
    }
    for path in [output, w.root.join("exports/nested"), dir.path().to_owned()] {
        assert_eq!(
            run(&w, "okf-export", &["--output", path.to_str().unwrap()]).await["successful"],
            false
        );
    }
    let broken = w.root.join("90_Agent/invalid.md");
    fs::write(&broken, "# Missing profile metadata").unwrap();
    let failed = dir.path().join("failed");
    assert_eq!(
        run(&w, "okf-export", &["--output", failed.to_str().unwrap()]).await["successful"],
        false
    );
    assert!(!failed.exists());
}

#[tokio::test]
async fn okf_v03_checks_reserved_files_and_accepts_optional_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().to_owned());
    let bundle = dir.path().join("bundle");
    fs::create_dir_all(bundle.join(".private")).unwrap();
    fs::write(bundle.join(".private/bad.md"), "---\ninvalid: [\n---\n").unwrap();
    fs::write(bundle.join("README.md"), "# Ordinary Markdown\n").unwrap();
    fs::write(bundle.join("guide.md"), "---\ntitle: Guide\n---\n").unwrap();
    fs::write(
        bundle.join("concept.md"),
        concat!(
            "---\ntype: Custom\nsources: {resource: external scope, x-demo-note: keep}\n",
            "verified: {by: human:reviewer, at: 2026-05-21}\n",
            "generated: {by: process:editor, at: '2026-05-22T12:00:00+08:00'}\n",
            "parameters: {name: region, type: string}\ntags: 'one,two'\n",
            "status: deprecated\nsuperseded_by: /future.md\n---\n# Concept\n",
        ),
    )
    .unwrap();
    fs::write(bundle.join("index.md"), concat!(
        "---\nokf_version: '0.9'\ntitle: Fixtures\ndescription: Test bundle\nlicense: CC-BY-4.0\n",
        "x-demo-index: {owner: team:fixtures}\n---\n# Items\n- [Concept][concept]\n\n",
        "[concept]: concept.md\n",
    )).unwrap();
    let result = run(&w, "okf-check", &[bundle.to_str().unwrap()]).await;
    assert_eq!(result["successful"], true, "{result}");
    assert_eq!(result["validation"]["documents_checked"], 4);
    assert_eq!(
        result["validation"]["warnings"].as_array().unwrap().len(),
        2
    );

    fs::write(
        bundle.join("log.md"),
        "# History\n\n## 2026-01-01\n- First\n\n## 2026-01-02\n- Second\n",
    )
    .unwrap();
    fs::write(bundle.join("bad.md"), "---\n- not a mapping\n---\n").unwrap();
    let result = run(&w, "okf-check", &[bundle.to_str().unwrap()]).await;
    assert_eq!(result["successful"], false, "{result}");
    let errors = result["validation"]["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2);
    assert!(
        errors[0]
            .as_str()
            .unwrap()
            .contains("Frontmatter must be a mapping")
    );
    assert!(
        errors[1]
            .as_str()
            .unwrap()
            .contains("Log dates must be newest first")
    );
}

#[tokio::test]
async fn okf_check_requires_a_list_entry_for_every_log_date() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().to_owned());
    let bundle = dir.path().join("bundle");
    fs::create_dir(&bundle).unwrap();
    for (body, empty_date) in [
        ("## 2026-12-04\n", "2026-12-04"),
        (
            "## 2026-12-04\n- First entry\n\n## 2026-12-03\n\n## 2026-12-02\n- Last entry\n",
            "2026-12-03",
        ),
        (
            "## 2026-12-04\n\n> - Quoted list\n\n```md\n- Example\n```\n",
            "2026-12-04",
        ),
    ] {
        fs::write(bundle.join("log.md"), body).unwrap();
        let result = run(&w, "okf-check", &[bundle.to_str().unwrap()]).await;
        assert_eq!(result["successful"], false, "{result}");
        assert_eq!(
            result["validation"]["errors"],
            json!([format!(
                "log.md: Log date group {empty_date} needs a list entry"
            )])
        );
    }
    fs::write(
        bundle.join("log.md"),
        "# History\n\n## 2026-12-04\n- First entry\n\n## 2026-12-03\n* Second entry\n",
    )
    .unwrap();
    let result = run(&w, "okf-check", &[bundle.to_str().unwrap()]).await;
    assert_eq!(result["successful"], true, "{result}");
}

#[tokio::test]
async fn okf_export_preserves_table_aliases_and_block_destinations() {
    use pulldown_cmark::{Event, Options, Parser, Tag};

    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().join("vault"));
    fs::create_dir_all(w.root.join("guide")).unwrap();
    fs::create_dir_all(w.root.join("notes")).unwrap();
    fs::write(
        w.root.join("notes/Destination.md"),
        "---\ntype: Custom\ntitle: Destination\n---\n# Destination\n\nDetails. ^details\n",
    )
    .unwrap();
    fs::write(
        w.root.join("guide/Guide.md"),
        concat!(
            "---\ntype: Custom\ntitle: Guide\n---\n# Guide\n\n",
            "## Two words\n\nLocal details. ^local-block\n\n",
            "[[#^local-block]] [[#Two words]] [[../notes/Destination#^details|Relative details]]\n\n",
            "| Document | Block |\n| --- | --- |\n",
            r"| [[Destination\|Overview]] | [[Destination#^details\|Details]] |",
            "\n\n",
            r"`[[Destination\|Overview]]`",
            "\n\n",
            r"Text <!-- [[Destination\|Overview]] -->",
            "\n\n",
            r"%% [[Destination\|Overview]] %% [[Destination|Visible]]",
            "\n\n",
            r"    [[Destination\|Overview]]",
            "\n",
        ),
    )
    .unwrap();

    let output = dir.path().join("bundle");
    let result = run(&w, "okf-export", &["--output", output.to_str().unwrap()]).await;
    assert_eq!(result["successful"], true, "{result}");
    let (_, body) = document(&output, "guide/Guide.md");
    let destinations: Vec<_> = Parser::new_ext(&body, Options::ENABLE_TABLES)
        .filter_map(|event| match event {
            Event::Start(Tag::Link { dest_url, .. }) => Some(dest_url.into_string()),
            _ => None,
        })
        .collect();
    assert_eq!(
        destinations,
        [
            "#local-block",
            "#two-words",
            "../notes/Destination.md#details",
            "../notes/Destination.md",
            "../notes/Destination.md#details",
            "../notes/Destination.md",
        ],
        "{body}"
    );
    assert!(
        body.contains("Local details. <a id=\"local-block\"></a>"),
        "{body}"
    );
    let (_, target) = document(&output, "notes/Destination.md");
    assert!(target.contains("<a id=\"details\"></a>"), "{target}");
    for example in [
        r"`[[Destination\|Overview]]`",
        r"<!-- [[Destination\|Overview]] -->",
        r"%% [[Destination\|Overview]] %% [Visible](../notes/Destination.md)",
        r"    [[Destination\|Overview]]",
    ] {
        assert!(body.contains(example), "Missing {example:?} in {body}");
    }
}

#[tokio::test]
async fn okf_export_links_nested_headings_to_their_own_explicit_anchors() {
    use pulldown_cmark::{Event, Parser, Tag};

    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().join("vault"));
    fs::create_dir_all(w.root.join("guide")).unwrap();
    fs::create_dir_all(w.root.join("notes")).unwrap();
    fs::write(
        w.root.join("notes/Destination.md"),
        concat!(
            "---\ntype: Custom\ntitle: Destination\n---\n# Guide\n\n",
            "[[#Setup#Details|Local setup]] [[#Troubleshooting#Details|Local troubleshooting]]\n\n",
            "[[#Missing#Details|Unknown parent]] [[#Duplicate#Details|Ambiguous]]\n\n",
            "Existing block. ^okf-heading-guide-setup-details\n\n",
            "## Setup\n\n### **Details** ###\n\nSetup section.\n\n",
            "# Troubleshooting\n\nDetails\n-------\n\nTroubleshooting section.\n\n",
            "## Duplicate\n\n### Details\n\nFirst copy.\n\n",
            "## Duplicate\n\n### Details\n\nSecond copy.\n",
        ),
    )
    .unwrap();
    fs::write(
        w.root.join("guide/Guide.md"),
        concat!(
            "---\ntype: Custom\ntitle: Guide\n---\n# Guide\n\n",
            "[[../notes/Destination#Setup#Details|Remote setup]] ",
            "[[../notes/Destination#Troubleshooting#Details|Remote troubleshooting]]\n",
        ),
    )
    .unwrap();

    let output = dir.path().join("bundle");
    let result = run(&w, "okf-export", &["--output", output.to_str().unwrap()]).await;
    assert_eq!(result["successful"], true, "{result}");
    let link_destinations = |body: &str| {
        Parser::new(body)
            .filter_map(|event| match event {
                Event::Start(Tag::Link { dest_url, .. }) => Some(dest_url.into_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (_, target) = document(&output, "notes/Destination.md");
    let local = link_destinations(&target);
    assert_eq!(local.len(), 2, "{target}");
    assert_ne!(local[0], local[1], "{target}");
    let setup = local[0].strip_prefix('#').unwrap();
    let troubleshooting = local[1].strip_prefix('#').unwrap();
    assert_ne!(setup, "okf-heading-guide-setup-details");
    assert!(
        target.contains(&format!(
            "## Setup\n\n### **Details** <a id=\"{setup}\"></a> ###"
        )),
        "{target}"
    );
    assert!(
        target.contains(&format!(
            "# Troubleshooting\n\nDetails <a id=\"{troubleshooting}\"></a>\n-------"
        )),
        "{target}"
    );
    assert!(
        target.contains("[[#Missing#Details|Unknown parent]]"),
        "{target}"
    );
    assert!(
        target.contains("[[#Duplicate#Details|Ambiguous]]"),
        "{target}"
    );
    let (_, source) = document(&output, "guide/Guide.md");
    assert_eq!(
        link_destinations(&source),
        local
            .iter()
            .map(|dest| format!("../notes/Destination.md{dest}"))
            .collect::<Vec<_>>(),
        "{source}"
    );
}

#[tokio::test]
async fn okf_export_rebases_markdown_reference_definitions_to_copied_attachments() {
    use pulldown_cmark::{Event, LinkType, Parser, Tag};

    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().join("vault"));
    fs::create_dir_all(w.root.join("guide")).unwrap();
    fs::create_dir_all(w.root.join("01_Sources/Assets")).unwrap();
    fs::write(
        w.root.join("01_Sources/Assets/Spec.md"),
        b"# Specification\r\n",
    )
    .unwrap();
    fs::write(
        w.root.join("01_Sources/Assets/Spec Terms.md"),
        b"# Terms\r\n",
    )
    .unwrap();
    let note = concat!(
        "---\ntype: Custom\ntitle: Guide\n---\n# Guide\n\n",
        "[Spec][root] and [Terms][relative] and [Appendix][quoted].\n\n",
        "[root]: /01_Sources/Assets/Spec.md\n",
        "[relative]:\n  <../01_Sources/Assets/Spec%20Terms.md?one=1&amp;two=2#section> \"Terms [example](/01_Sources/Assets/Spec.md)\"\n",
        "[external]: https://example.test/Spec.md \"External title\"\n",
        "[missing]: /01_Sources/Assets/Future.md\n\n",
        "> [quoted]:\n>   <../01_Sources/Assets/Spec.md> 'Quoted title'\n\n",
        "```md\n[example]: /01_Sources/Assets/Spec.md\n```\n",
    );
    fs::write(w.root.join("guide/note.md"), note).unwrap();

    let output = dir.path().join("bundle");
    let result = run(&w, "okf-export", &["--output", output.to_str().unwrap()]).await;
    assert_eq!(result["successful"], true, "{result}");
    let (_, body) = document(&output, "guide/note.md");
    let links: Vec<_> = Parser::new(&body)
        .filter_map(|event| {
            if let Event::Start(Tag::Link {
                link_type: LinkType::Reference,
                dest_url,
                title,
                ..
            }) = event
            {
                Some((dest_url, title))
            } else {
                None
            }
        })
        .collect();
    let expected = [
        (
            "../01_Sources/Assets/Spec.md.txt",
            "",
            b"# Specification\r\n".as_slice(),
        ),
        (
            "../01_Sources/Assets/Spec%20Terms.md.txt?one=1&two=2#section",
            "Terms [example](/01_Sources/Assets/Spec.md)",
            b"# Terms\r\n".as_slice(),
        ),
        (
            "../01_Sources/Assets/Spec.md.txt",
            "Quoted title",
            b"# Specification\r\n".as_slice(),
        ),
    ];
    assert_eq!(links.len(), expected.len(), "{body}");
    for ((target, title), (expected_target, expected_title, bytes)) in links.iter().zip(expected) {
        assert_eq!(target.as_ref(), expected_target);
        assert_eq!(title.as_ref(), expected_title);
        let attachment = target.split(['?', '#']).next().unwrap().replace("%20", " ");
        assert_eq!(
            fs::read(output.join("guide").join(attachment)).unwrap(),
            bytes
        );
    }
    assert!(body.contains("[external]: https://example.test/Spec.md \"External title\""));
    assert!(body.contains("[missing]: /01_Sources/Assets/Future.md"));
    assert!(body.contains("```md\n[example]: /01_Sources/Assets/Spec.md\n```"));
    assert_eq!(
        fs::read_to_string(w.root.join("guide/note.md")).unwrap(),
        note
    );
}

#[tokio::test]
async fn okf_v03_export_preserves_metadata_and_rebases_known_path_fields() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().join("vault"));
    fs::create_dir_all(w.root.join("guide")).unwrap();
    fs::create_dir_all(w.root.join("01_Sources/Assets")).unwrap();
    let index = concat!(
        "---\nokf_version: '0.2'\ntitle: Example bundle\n",
        "description: Example knowledge\nlicense: /01_Sources/Assets/License%20Terms.md\n",
        "x-demo-bundle: {owner: team:example}\n---\n# Navigation\n- [Guide](guide/note.md)\n"
    );
    let concept = concat!(
        "---\ntype: Custom\ntitle: Guide\nstatus: deprecated\n",
        "resource: 01_Sources/Assets/License%20Terms.md\n",
        "sources:\n  resource: /01_Sources/Assets/License%20Terms.md\n  x-demo-signal: retain\n",
        "computation: ../01_Sources/Assets/License%20Terms.md#section\n",
        "executor: {resource: 'https://example.test/a%20b?x=1'}\n",
        "attester: {resource: runner.sh}\n",
        "superseded_by: /replacement.md\n",
        "x-demo-extension: {resource: 01_Sources/Assets/License%20Terms.md}\n",
        "---\n# Guide\n[Terms](../01_Sources/Assets/License%20Terms.md#section)\n",
    );
    fs::write(w.root.join("index.md"), index).unwrap();
    fs::write(w.root.join("guide/note.md"), concept).unwrap();
    let replacement =
        "---\n# Keep the original style.\ntype: 'Custom'\ntitle: Replacement\n---\n# Replacement\n";
    fs::write(w.root.join("replacement.md"), replacement).unwrap();
    fs::write(
        w.root.join("01_Sources/Assets/License Terms.md"),
        b"# Terms\r\n",
    )
    .unwrap();
    fs::write(w.root.join("runner.sh"), "root").unwrap();
    fs::write(w.root.join("guide/runner.sh"), "sibling").unwrap();

    let output = dir.path().join("from-v02");
    let result = run(&w, "okf-export", &["--output", output.to_str().unwrap()]).await;
    assert_eq!(result["successful"], true, "{result}");
    let (bundle, _) = document(&output, "index.md");
    assert_eq!(
        bundle,
        json!({"okf_version":"0.3", "title":"Example bundle", "description":"Example knowledge",
        "license":"01_Sources/Assets/License%20Terms.md.txt", "x-demo-bundle":{"owner":"team:example"}})
    );
    let (meta, body) = document(&output, "guide/note.md");
    let relocated = "../01_Sources/Assets/License%20Terms.md.txt";
    assert_eq!(meta["resource"], relocated);
    assert_eq!(
        meta["sources"],
        json!({"resource":relocated,"x-demo-signal":"retain"})
    );
    assert_eq!(meta["computation"], format!("{relocated}#section"));
    assert_eq!(meta["attester"]["resource"], "runner.sh");
    assert_eq!(
        meta["executor"]["resource"],
        "https://example.test/a%20b?x=1"
    );
    assert_eq!(meta["superseded_by"], "/replacement.md");
    assert_eq!(
        meta["x-demo-extension"]["resource"],
        "01_Sources/Assets/License%20Terms.md"
    );
    assert!(body.contains(&format!("[Terms]({relocated}#section)")));
    assert_eq!(
        fs::read(output.join("01_Sources/Assets/License Terms.md.txt")).unwrap(),
        b"# Terms\r\n"
    );
    assert_eq!(
        fs::read_to_string(output.join("replacement.md")).unwrap(),
        replacement
    );
    assert_eq!(fs::read_to_string(w.root.join("index.md")).unwrap(), index);
    assert_eq!(
        fs::read_to_string(w.root.join("guide/note.md")).unwrap(),
        concept
    );

    fs::write(w.root.join("index.md"), index.replace("'0.2'", "'0.3'")).unwrap();
    let output = dir.path().join("from-v03");
    let result = run(&w, "okf-export", &["--output", output.to_str().unwrap()]).await;
    assert_eq!(result["successful"], true, "{result}");
    let (meta, _) = document(&output, "guide/note.md");
    assert_eq!(meta["resource"], "01_Sources/Assets/License%20Terms.md");
    assert_eq!(meta["sources"]["resource"], relocated);
}

#[test]
fn every_pm_entry_runs_as_a_binary_with_no_python_or_model_configuration() {
    let dir = fixture();
    let vault = dir.path().join("native");
    let pm = tools::specs().into_iter().find(|s| s.name == "pm").unwrap();
    let commands = pm.parameters["properties"]["command"]["enum"]
        .as_array()
        .unwrap();
    assert!(!commands.is_empty());
    for command in commands {
        let command = command.as_str().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .env("PATH", dir.path().join("empty-path"))
            .arg("--vault")
            .arg(&vault)
            .args(["pm", command, "--help"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["successful"], true, "{command}: {result}");
        assert!(!result["stdout"].as_str().unwrap().is_empty(), "{command}");
        assert_eq!(result["engine"], "rust");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .env("PATH", dir.path().join("empty-path"))
        .arg("--vault")
        .arg(&vault)
        .args(["pm", "ingest"])
        .arg(dir.path().join("inputs/pages.pdf"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["engine"], "rust");
    let d = records::read(
        &Workspace::open(&vault).unwrap(),
        result["reports"][0]["path"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(
        d.metadata["extraction_status"],
        json!("visual_review_required")
    );
}

#[tokio::test]
async fn office_limits_and_external_entities_preserve_source_with_failure_status() {
    let dir = fixture();
    let w = Workspace::open(&dir.path().join("native")).unwrap();
    for name in ["entities.docx", "oversize.docx"] {
        let input = dir.path().join("unsafe").join(name);
        let result = run(&w, "ingest", &[input.to_str().unwrap()]).await;
        assert_eq!(result["successful"], true, "{result}");
        let (meta, body) = document(&w.root, result["reports"][0]["path"].as_str().unwrap());
        assert_eq!(meta["extraction_status"], "extraction_failed");
        assert_eq!(meta["review_status"], "pending");
        assert!(!body.contains("NEVER-EXTRACT-THIS-PRIVATE-FIXTURE"));
        assert_eq!(
            fs::read(w.root.join(meta["asset"].as_str().unwrap())).unwrap(),
            fs::read(input).unwrap()
        );
    }
}

#[tokio::test]
async fn git_revision_and_dirty_state_are_read_without_running_repository_hooks() {
    let dir = fixture();
    let w = Workspace::open(&dir.path().join("native")).unwrap();
    let repo = w.root.join("01_Sources/Assets/repository");
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init"]);
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "core.hooksPath=/dev/null",
        "commit",
        "-m",
        "Synthetic test fixture",
    ]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let hook = repo.join(".git/hooks/fixture-monitor");
        fs::write(&hook, "#!/bin/sh\nprintf unsafe > .git/fixture-hook-ran\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
        git(&["config", "core.fsmonitor", hook.to_str().unwrap()]);
    }
    // Maximum-length repository IDs still produce valid, reusable snapshot IDs.
    let id = "r".repeat(80);
    assert_eq!(
        run(
            &w,
            "repo-add",
            &["--id", &id, "--path", repo.to_str().unwrap()]
        )
        .await["successful"],
        true
    );
    let first = run(&w, "sync", &["--repo", &id]).await;
    assert_eq!(first["successful"], true, "{first}");
    let path = first["reports"][0]["path"].as_str().unwrap();
    let (old, _) = document(&w.root, path);
    assert_eq!(old["dirty"], false);
    assert_ne!(old["revision"], "unversioned");
    assert_eq!(run(&w, "sync", &["--repo", &id]).await["successful"], true);
    fs::write(repo.join("src/handler.rs"), "// changed\n").unwrap();
    let second = run(&w, "sync", &["--repo", &id]).await;
    assert_eq!(second["successful"], true, "{second}");
    let (new, _) = document(&w.root, second["reports"][0]["path"].as_str().unwrap());
    assert_eq!(new["dirty"], true);
    assert_eq!(new["revision"], old["revision"]);
    assert_ne!(new["id"], old["id"]);
    assert!(!repo.join(".git/fixture-hook-ran").exists());
}

#[tokio::test]
async fn native_creation_reserves_ids_before_writing_sources_or_registering_repositories() {
    let dir = fixture();
    let w = Workspace::open(&dir.path().join("native")).unwrap();
    let input = "01_Sources/Inbox/request.md";
    fs::create_dir_all(w.path("01_Sources/Inbox").unwrap()).unwrap();
    fs::write(w.path(input).unwrap(), "First").unwrap();
    let id = format!("SRC-{}", &hash(b"First")[..16]);
    let canonical = format!("01_Sources/Notes/{id}.md");
    let moved = "01_Sources/Notes/moved.md";
    let ingest = [input];
    assert_eq!(run(&w, "intake", &[]).await["exit_code"], 0);
    let text = w.read(&canonical).unwrap();
    assert_eq!(run(&w, "ingest", &ingest).await["exit_code"], 0);
    fs::rename(w.path(&canonical).unwrap(), w.path(moved).unwrap()).unwrap();
    assert_eq!(run(&w, "ingest", &ingest).await["exit_code"], 2);
    assert_eq!(run(&w, "intake", &[]).await["failed"], 1);
    assert!(!w.path(&canonical).unwrap().exists());
    fs::rename(w.path(moved).unwrap(), w.path(&canonical).unwrap()).unwrap();
    fs::write(w.path(&canonical).unwrap(), text.replace(&id, "SRC-WRONG")).unwrap();
    assert_eq!(run(&w, "ingest", &ingest).await["exit_code"], 2);
    fs::write(w.path(&canonical).unwrap(), &text).unwrap();
    let future = format!("SRC-{}", &hash(b"Second")[..16]);
    fs::write(w.path("01_Sources/Assets/alias.txt").unwrap(), "First").unwrap();
    assert_eq!(
        run(&w, "ingest", &["01_Sources/Assets/alias.txt"]).await["exit_code"],
        2
    );
    for key in [&future, "REPO-demo", "REPORT-PLAN"] {
        let saved = run(
            &w,
            "evidence",
            &[
                "--id",
                key,
                "--source",
                &id,
                "--claim",
                "First",
                "--locator",
                "text:1",
            ],
        )
        .await;
        assert_eq!(saved["exit_code"], 0, "{saved}");
    }
    let report = run(&w, "plan", &[]).await;
    assert_eq!(report["exit_code"], 2);
    assert!(
        report["stderr"]
            .as_str()
            .unwrap()
            .contains("Duplicate document ID"),
        "{report}"
    );
    fs::write(w.path("01_Sources/Inbox/two.md").unwrap(), "Second").unwrap();
    assert_eq!(run(&w, "intake", &[]).await["failed"], 1);
    assert!(
        !w.path(&format!("01_Sources/Notes/{future}.md"))
            .unwrap()
            .exists()
    );
    assert!(
        !w.path(&format!("01_Sources/Extracted/{future}.md"))
            .unwrap()
            .exists()
    );
    assert_eq!(
        run(
            &w,
            "evidence",
            &[
                "--id",
                "EVD-MIX",
                "--source",
                &id,
                "--claim",
                "First",
                "--locator",
                "text:1",
                "--end",
                "1"
            ]
        )
        .await["exit_code"],
        2
    );
    assert!(!w.path("01_Sources/Evidence/EVD-MIX.md").unwrap().exists());
    let repo = "01_Sources/Assets/repository";
    assert_eq!(
        run(&w, "repo-add", &["--id", "demo", "--path", repo]).await["exit_code"],
        2
    );
    assert!(
        !w.path("03_Systems/Repositories/REPO-demo.md")
            .unwrap()
            .exists()
    );
    let long = "x".repeat(80);
    let full = format!("REPO-{long}");
    assert_eq!(
        run(&w, "repo-add", &["--id", &long, "--path", repo]).await["exit_code"],
        0
    );
    let inspected = run(&w, "inspect", &[&full]).await;
    assert_eq!(inspected["exit_code"], 0, "{inspected}");
    assert!(records::identifier(&full).is_err());
    assert_eq!(
        run(&w, "repo-add", &["--id", &full, "--path", repo]).await["exit_code"],
        2
    );
    let sync = run(&w, "sync", &["--repo", &long]).await;
    assert_eq!(sync["exit_code"], 0, "{sync}");
    let files = tools::execute(&w, "list_source_files", &json!({"source_id":full}))
        .await
        .unwrap();
    let file = &files["files"][0];
    tools::execute(
        &w,
        "query_context",
        &json!({"query":file["path"],"expect_sha256":file["sha256"]}),
    )
    .await
    .unwrap();
    fs::write(
        w.path("04_Requirements/Invalid.md").unwrap(),
        "---\ntype: brd\nid: REPO-reserved\nnested:\n  invalid: true\n---\n",
    )
    .unwrap();
    let rejected = run(&w, "repo-add", &["--id", "reserved", "--path", repo]).await;
    assert_eq!(rejected["exit_code"], 2, "{rejected}");
    assert!(
        rejected["stderr"]
            .as_str()
            .unwrap()
            .contains("Duplicate document ID")
    );
    assert_eq!(w.read(&canonical).unwrap(), text);
}

#[test]
fn registration_drift_cannot_publish_captures_or_evidence() {
    let dir = fixture();
    let w = Workspace::open(&dir.path().join("native")).unwrap();
    let pm = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("pm")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(
        pm(&[
            "repo-add",
            "--id",
            "demo",
            "--path",
            "01_Sources/Assets/repository"
        ])
        .status
        .success()
    );
    let path = w.path("03_Systems/Repositories/moved.md").unwrap();
    fs::rename(
        w.path("03_Systems/Repositories/REPO-demo.md").unwrap(),
        &path,
    )
    .unwrap();
    let sync = ["sync", "--repo", "demo"];
    let ev = [
        "evidence",
        "--mnemonic",
        "DEMO",
        "--repo",
        "demo",
        "--path",
        "src/handler.rs",
        "--start",
        "1",
        "--end",
        "1",
        "--claim",
        "handler",
    ];
    let snapshots = || {
        fs::read_dir(w.path("03_Systems/Snapshots").unwrap())
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    for synced in [false, true] {
        let original = fs::read_to_string(&path).unwrap();
        if synced {
            fs::write(
                w.path("01_Sources/Assets/repository/src/new.rs").unwrap(),
                "changed",
            )
            .unwrap();
        }
        let before = snapshots();
        for (key, value) in [
            ("repo_id", "other"),
            ("type", "reference"),
            ("id", "REPO-other"),
        ] {
            let (mut m, b) = parse_note(&original).unwrap();
            m[key] = json!(value);
            let drift = note(m, &b).unwrap();
            fs::write(&path, &drift).unwrap();
            for args in [&sync[..], &ev[..]] {
                let out = pm(args);
                assert!(!out.status.success(), "{synced} {key} {args:?}");
                assert_eq!(fs::read_to_string(&path).unwrap(), drift);
                assert_eq!(snapshots(), before);
                assert!(!w.path("01_Sources/Evidence/EVD-DEMO.md").unwrap().exists());
            }
            if key == "repo_id" {
                let audit = pm(&["validate"]);
                assert!(!audit.status.success());
                assert!(
                    String::from_utf8_lossy(&audit.stdout).contains("REPOSITORY_IDENTITY"),
                    "{audit:?}"
                );
            }
        }
        fs::write(&path, original).unwrap();
        assert!(pm(&sync).status.success());
    }
    let out = pm(&ev);
    assert!(out.status.success(), "{out:?}");
}
