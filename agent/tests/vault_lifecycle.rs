use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};

const CONTRIBUTOR_GUIDE: &str = "agent/AGENTS.md";
const APPLICATION_GUIDE: &str = "agent/Delivery-Workflows.md";
const CONFIG_EXAMPLE: &str = "agent/config.example.toml";
const CONTEXT_MAP: &str = "CONTEXT-MAP.md";
const TEST_GUIDE: &str = "tests/README.md";
const MARKER: &str = "00_Governance/Framework-Version.json";
const HISTORICAL_PATH: &str = "90_Agent/Skills-Index.md";
const HISTORICAL_BYTES: &[u8] = include_bytes!("fixtures/vault/skills-index-09b7053.md.in");

fn cli(cwd: &Path, vault: &Path, command: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .current_dir(cwd)
        .env("PATH", cwd.join("no-external-programs"))
        .arg("--vault")
        .arg(vault)
        .args(command)
        .output()
        .unwrap()
}

fn result(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn rejected(output: Output, message: &str) {
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(message), "{stderr}");
}

fn planned_file<'a>(plan: &'a Value, path: &str) -> Option<&'a Value> {
    plan["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == path)
}

fn action(plan: &Value, path: &str) -> Value {
    planned_file(plan, path).unwrap()["action"].clone()
}

#[cfg(unix)]
fn unix_access(path: &Path) -> (u32, u32, u32) {
    let metadata = fs::metadata(path).unwrap();
    (metadata.mode() & 0o7777, metadata.uid(), metadata.gid())
}

#[test]
fn standalone_init_creates_a_clean_valid_vault_and_refuses_existing_contents() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("Project With Spaces");
    fs::create_dir(&vault).unwrap();
    let initialized = result(cli(root, &vault, &["vault", "init"]));
    assert_eq!(initialized["status"], "initialized");
    assert!(vault.join("80_Templates/PBI.md").is_file());
    assert!(vault.join("AGENTS.md").is_file());
    for path in [
        "README.md",
        "index.md",
        "HOME.md",
        "References.md",
        "Framework.canvas",
        "agent/README.md",
        "agent/Installation.md",
        "90_Agent/Evals/Evaluation-Method.md",
        "90_Agent/Working-with-Agents.md",
    ] {
        assert!(
            !vault.join(path).exists(),
            "Unexpected Starter file: {path}"
        );
    }
    assert!(!vault.join(CONTRIBUTOR_GUIDE).exists());
    assert!(vault.join(APPLICATION_GUIDE).is_file());
    assert!(!vault.join(TEST_GUIDE).exists());
    assert!(vault.join(CONTEXT_MAP).is_file());
    assert!(!vault.join("log.md").exists());
    let marker: Value = serde_json::from_slice(&fs::read(vault.join(MARKER)).unwrap()).unwrap();
    for directory in [
        "00_Governance/Baselines",
        "01_Sources/Assets",
        "01_Sources/Evidence",
        "01_Sources/Extracted",
        "01_Sources/Inbox",
        "01_Sources/Notes",
        "03_Systems/Analysis",
        "03_Systems/Repositories",
        "03_Systems/Snapshots",
        "04_Requirements/BRD",
        "04_Requirements/Items",
        "04_Requirements/PRD",
        "05_Backlog",
        "07_Decisions",
        "08_Verification/Cases",
        "90_Agent/Reports",
        "90_Agent/Runs",
    ] {
        let path = format!("{directory}/.gitkeep");
        let bytes = fs::read(vault.join(&path)).unwrap_or_else(|error| panic!("{path}: {error}"));
        assert!(bytes.is_empty(), "{path}");
        assert!(marker["managed"][&path].is_null(), "{path}");
    }
    assert!(
        vault
            .join(".agents/skills/pm-agent-tools/SKILL.md")
            .is_file()
    );
    assert!(!vault.join(".obsidian").exists());
    assert_eq!(
        fs::read(vault.join(".gitignore")).unwrap(),
        include_bytes!("../../.gitignore")
    );
    assert!(!vault.join(".git").exists());
    assert!(!vault.join(".pm-agent").exists());
    let status = result(cli(root, &vault, &["vault", "status"]));
    assert_eq!(status["status"], "current");
    assert_eq!(
        status["framework_version"],
        initialized["framework_version"]
    );
    assert_eq!(status["framework_version"], status["available_version"]);
    assert!(!vault.join(".pm-agent").exists());
    rejected(cli(root, &vault, &["vault", "init"]), "missing or empty");
    let validation = result(cli(root, &vault, &["pm", "validate"]));
    assert_eq!(validation["errors"], 0);
    assert_eq!(validation["findings"][0]["code"], "PROJECT_SETUP");

    let export = root.join("knowledge");
    let outcome = result(cli(
        root,
        &vault,
        &["pm", "okf-export", "--output", export.to_str().unwrap()],
    ));
    assert_eq!(outcome["validation"]["conformant"], true);
    assert!(!export.join(MARKER).exists());
}

#[test]
fn freshly_initialized_vault_prepares_evaluation_without_development_files() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("vault");
    let output = root.join("evaluations");
    fs::create_dir(&output).unwrap();
    result(cli(root, &vault, &["vault", "init"]));
    let evaluation = result(cli(
        root,
        &vault,
        &[
            "eval",
            "prepare",
            "--case",
            "missing-inputs",
            "--output",
            output.to_str().unwrap(),
            "--language",
            "en",
        ],
    ));
    assert_eq!(evaluation["state"], "prepared");
    let case = Path::new(evaluation["directory"].as_str().unwrap()).join("vault");
    assert!(case.join(APPLICATION_GUIDE).is_file());
    assert!(!case.join(TEST_GUIDE).exists());
    assert!(!case.join(CONTRIBUTOR_GUIDE).exists());
    assert!(!case.join("agent/README.md").exists());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "vault_lifecycle/terminal.rs"]
mod terminal;

#[cfg(unix)]
#[test]
fn init_preserves_private_and_shared_empty_directory_access() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    for (name, mode) in [("private", 0o700), ("shared", 0o775)] {
        let vault = root.join(name);
        fs::create_dir(&vault).unwrap();
        fs::set_permissions(&vault, fs::Permissions::from_mode(mode)).unwrap();
        let before = unix_access(&vault);
        assert_eq!(
            result(cli(root, &vault, &["vault", "init"]))["status"],
            "initialized"
        );
        assert_eq!(unix_access(&vault), before);
    }
}

#[test]
fn upgrades_recognized_legacy_bytes_with_review_and_preserves_project_records() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("legacy");
    let initialized = result(cli(root, &vault, &["vault", "init"]));
    let upgraded_file = fs::read(vault.join(HISTORICAL_PATH)).unwrap();
    assert_ne!(upgraded_file, HISTORICAL_BYTES);
    fs::remove_file(vault.join(MARKER)).unwrap();
    let historical_path = vault.join(HISTORICAL_PATH);
    fs::write(&historical_path, HISTORICAL_BYTES).unwrap();
    #[cfg(unix)]
    let previous_access = {
        fs::set_permissions(&historical_path, fs::Permissions::from_mode(0o664)).unwrap();
        unix_access(&historical_path)
    };
    let template = "80_Templates/PBI.md";
    let default = fs::read_to_string(vault.join(template)).unwrap();
    let custom = format!("{default}\n<!-- Project-specific instructions -->\n");
    fs::write(vault.join(template), &custom).unwrap();
    let settings = vault.join("00_Governance/Settings.md");
    fs::write(
        &settings,
        fs::read_to_string(&settings)
            .unwrap()
            .replace("document_language: \"en\"", "document_language: \"zh-TW\""),
    )
    .unwrap();
    let data = [
        (
            "00_Governance/Baselines/snapshot.md",
            b"pinned project bytes".as_slice(),
        ),
        ("01_Sources/Assets/original.pdf", b"source bytes"),
        (".obsidian/app.json", b"{\"projectPreference\":true}"),
        (".gitignore", b"local-ignore\n"),
    ];
    for (path, bytes) in data {
        let target = vault.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, bytes).unwrap();
    }

    let status = result(cli(root, &vault, &["vault", "status"]));
    assert_eq!(status["status"], "legacy");
    assert!(status["matching_legacy_files"].as_u64().unwrap() > 0);
    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(preview["can_apply"], false);
    assert_eq!(action(&preview, HISTORICAL_PATH), "update");
    assert_eq!(action(&preview, template), "conflict");
    assert!(planned_file(&preview, CONTRIBUTOR_GUIDE).is_none());
    assert_eq!(action(&preview, APPLICATION_GUIDE), "unchanged");
    assert!(planned_file(&preview, TEST_GUIDE).is_none());
    assert!(!vault.join(".pm-agent").exists());
    rejected(
        cli(
            root,
            &vault,
            &[
                "vault",
                "upgrade",
                "--apply",
                "--expect",
                preview["plan_sha256"].as_str().unwrap(),
            ],
        ),
        "Resolve all Vault upgrade conflicts",
    );

    let contributor_bytes = b"# Local instructions for application development\n";
    fs::write(vault.join(CONTRIBUTOR_GUIDE), contributor_bytes).unwrap();
    let preview = result(cli(root, &vault, &["vault", "upgrade", "--keep", template]));
    assert!(planned_file(&preview, CONTRIBUTOR_GUIDE).is_none());
    assert_eq!(preview["can_apply"], true);
    assert_eq!(action(&preview, template), "preserve");
    let apply = &[
        "vault",
        "upgrade",
        "--apply",
        "--keep",
        template,
        "--expect",
        preview["plan_sha256"].as_str().unwrap(),
    ];
    fs::write(
        vault.join(template),
        format!("{custom}<!-- Later edit -->\n"),
    )
    .unwrap();
    rejected(cli(root, &vault, apply), "plan changed");
    assert_eq!(
        fs::read(vault.join(HISTORICAL_PATH)).unwrap(),
        HISTORICAL_BYTES
    );
    fs::write(vault.join(template), &custom).unwrap();

    #[cfg(unix)]
    {
        fs::set_permissions(&historical_path, fs::Permissions::from_mode(0o640)).unwrap();
        rejected(cli(root, &vault, apply), "plan changed");
        fs::set_permissions(
            &historical_path,
            fs::Permissions::from_mode(previous_access.0),
        )
        .unwrap();
    }

    fs::create_dir_all(vault.join(".pm-agent")).unwrap();
    fs::write(
        vault.join(".pm-agent/runtime.sqlite3"),
        b"opaque runtime bytes",
    )
    .unwrap();
    let applied = result(cli(root, &vault, apply));
    assert_eq!(applied["status"], "upgraded");
    assert_eq!(
        applied["framework_version"],
        initialized["framework_version"]
    );
    assert_eq!(applied["changed_files"], 1);
    let backup: Value =
        serde_json::from_slice(&fs::read(vault.join(applied["backup"].as_str().unwrap())).unwrap())
            .unwrap();
    assert_eq!(backup["files"][0]["path"], HISTORICAL_PATH);
    let original: Vec<u8> =
        serde_json::from_value(backup["files"][0]["original"]["bytes"].clone()).unwrap();
    assert_eq!(original, HISTORICAL_BYTES);
    assert_eq!(fs::read(&historical_path).unwrap(), upgraded_file);
    assert_eq!(
        fs::read(vault.join(CONTRIBUTOR_GUIDE)).unwrap(),
        contributor_bytes
    );
    #[cfg(unix)]
    {
        assert_eq!(unix_access(&historical_path), previous_access);
        assert_eq!(
            backup["files"][0]["original"]["access"]["mode"],
            previous_access.0
        );
    }
    assert_eq!(fs::read_to_string(vault.join(template)).unwrap(), custom);
    assert!(
        fs::read_to_string(settings)
            .unwrap()
            .contains("document_language: \"zh-TW\"")
    );
    assert_eq!(
        fs::read(vault.join(".pm-agent/runtime.sqlite3")).unwrap(),
        b"opaque runtime bytes"
    );
    for (path, bytes) in data {
        assert_eq!(fs::read(vault.join(path)).unwrap(), bytes);
    }

    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(action(&preview, template), "preserve");
    let no_op = result(cli(
        root,
        &vault,
        &[
            "vault",
            "upgrade",
            "--apply",
            "--expect",
            preview["plan_sha256"].as_str().unwrap(),
        ],
    ));
    assert_eq!(no_op["status"], "current");

    let archive = root.join("vault.pmbak");
    result(cli(
        root,
        &vault,
        &["backup", "create", "--output", archive.to_str().unwrap()],
    ));
    let restored = result(cli(
        root,
        &vault,
        &[
            "backup",
            "restore",
            archive.to_str().unwrap(),
            "--parent",
            root.to_str().unwrap(),
        ],
    ));
    let recovered = Path::new(restored["path"].as_str().unwrap());
    let status = result(cli(root, recovered, &["vault", "status"]));
    assert_eq!(
        status["framework_version"],
        initialized["framework_version"]
    );
    assert_eq!(status["local_overrides"], 1);
}

#[test]
fn versioned_upgrade_reviews_newly_managed_guides_and_preserves_seed_files() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("versioned");
    result(cli(root, &vault, &["vault", "init"]));

    let releases: Vec<Value> =
        serde_json::from_str(include_str!("../framework/releases.json")).unwrap();
    let prior = releases
        .iter()
        .find(|release| release["managed"][APPLICATION_GUIDE].is_null())
        .expect("previous release has initialization-only guides");
    fs::write(vault.join(MARKER), serde_json::to_vec(prior).unwrap()).unwrap();
    fs::write(vault.join(APPLICATION_GUIDE), b"local application guide").unwrap();
    let context = vault.join(CONTEXT_MAP);
    let local_context = format!(
        "{}\n<!-- local terms -->\n",
        fs::read_to_string(&context).unwrap()
    );
    fs::write(&context, &local_context).unwrap();
    fs::write(vault.join(CONTRIBUTOR_GUIDE), b"local contributor guide").unwrap();
    fs::create_dir(vault.join("tests")).unwrap();
    fs::write(vault.join(TEST_GUIDE), b"local test guide").unwrap();
    fs::create_dir(vault.join("test")).unwrap();
    fs::write(vault.join("test/notes.md"), b"local test notes").unwrap();

    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(preview["source_version"], prior["version"]);
    assert_eq!(preview["can_apply"], false);
    assert_eq!(action(&preview, APPLICATION_GUIDE), "conflict");
    for path in [
        CONTEXT_MAP,
        CONFIG_EXAMPLE,
        CONTRIBUTOR_GUIDE,
        TEST_GUIDE,
        ".gitignore",
        "test/notes.md",
    ] {
        assert!(planned_file(&preview, path).is_none());
    }

    let preview = result(cli(
        root,
        &vault,
        &["vault", "upgrade", "--keep", APPLICATION_GUIDE],
    ));
    assert_eq!(preview["can_apply"], true);
    let applied = result(cli(
        root,
        &vault,
        &[
            "vault",
            "upgrade",
            "--apply",
            "--keep",
            APPLICATION_GUIDE,
            "--expect",
            preview["plan_sha256"].as_str().unwrap(),
        ],
    ));
    assert_eq!(applied["status"], "upgraded");
    assert_eq!(
        fs::read(vault.join(CONTRIBUTOR_GUIDE)).unwrap(),
        b"local contributor guide"
    );
    assert_eq!(fs::read_to_string(context).unwrap(), local_context);
    assert_eq!(
        fs::read(vault.join(APPLICATION_GUIDE)).unwrap(),
        b"local application guide"
    );
    assert_eq!(
        fs::read(vault.join("test/notes.md")).unwrap(),
        b"local test notes"
    );
    assert_eq!(
        fs::read(vault.join(TEST_GUIDE)).unwrap(),
        b"local test guide"
    );
    let marker: Value = serde_json::from_slice(&fs::read(vault.join(MARKER)).unwrap()).unwrap();
    assert_eq!(marker["version"], preview["target_version"]);
    assert!(marker["managed"][APPLICATION_GUIDE].is_string());
    for path in [
        CONTEXT_MAP,
        CONFIG_EXAMPLE,
        CONTRIBUTOR_GUIDE,
        TEST_GUIDE,
        ".gitignore",
        "test/notes.md",
    ] {
        assert!(marker["managed"][path].is_null());
    }
}

#[test]
fn upgrade_reviews_retired_repository_readme_before_removing_it() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("vault");
    result(cli(root, &vault, &["vault", "init"]));

    let path = "README.md";
    let prior_readme = include_bytes!("../../README.md");
    let prior_hash = pm_agent::workspace::hash(prior_readme);
    let releases: Vec<Value> =
        serde_json::from_str(include_str!("../framework/releases.json")).unwrap();
    let prior = releases
        .iter()
        .find(|release| release["managed"][path].as_str() == Some(prior_hash.as_str()))
        .expect("a prior release managed the repository README");
    fs::write(vault.join(MARKER), serde_json::to_vec(prior).unwrap()).unwrap();
    fs::write(vault.join(path), prior_readme).unwrap();

    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(action(&preview, path), "remove");
    assert!(vault.join(path).is_file());

    let local = b"# Local project README\n";
    fs::write(vault.join(path), local).unwrap();
    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(action(&preview, path), "conflict");
    let kept = result(cli(root, &vault, &["vault", "upgrade", "--keep", path]));
    assert_eq!(action(&kept, path), "preserve");
    let applied = result(cli(
        root,
        &vault,
        &[
            "vault",
            "upgrade",
            "--apply",
            "--keep",
            path,
            "--expect",
            kept["plan_sha256"].as_str().unwrap(),
        ],
    ));
    assert_eq!(applied["status"], "upgraded");
    assert_eq!(fs::read(vault.join(path)).unwrap(), local);
}

#[test]
fn unsupported_version_metadata_is_reported_and_left_intact() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("unsupported");
    result(cli(root, &vault, &["vault", "init"]));
    let marker = vault.join(MARKER);
    let mut version: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    version["version"] = Value::String("sha256:unknown".into());
    let bytes = serde_json::to_vec(&version).unwrap();
    fs::write(&marker, &bytes).unwrap();
    let status = result(cli(root, &vault, &["vault", "status"]));
    assert_eq!(status["status"], "version_unavailable");
    rejected(
        cli(root, &vault, &["vault", "upgrade"]),
        "Unsupported Vault Framework version",
    );
    assert_eq!(fs::read(marker).unwrap(), bytes);
    assert!(!vault.join(".pm-agent").exists());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "vault_lifecycle/acl.rs"]
mod acl_tests;

#[test]
fn offline_previous_baseline_upgrades_without_rewriting_unchanged_files() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("project");
    let history = result(cli(root, &vault, &["vault", "history"]));
    assert!(!vault.exists());
    let previous = &history["previous"].as_array().unwrap().last().unwrap()["release"];
    let current = &history["current"];
    assert_eq!(current["version"], env!("CARGO_PKG_VERSION"));
    result(cli(root, &vault, &["vault", "init"]));
    let installed: Value = serde_json::from_slice(&fs::read(vault.join(MARKER)).unwrap()).unwrap();
    assert_eq!(installed, *current);
    let version = previous["version"].as_str().unwrap();
    let old = previous["managed"].as_object().unwrap();
    let mut unchanged = Vec::new();
    for (path, sha) in old {
        let target = vault.join(path);
        let file = result(cli(
            root,
            &vault,
            &["vault", "history", "--version", version, "--path", path],
        ));
        let bytes = STANDARD.decode(file["base64"].as_str().unwrap()).unwrap();
        assert_eq!(file["sha256"], *sha);
        assert_eq!(pm_agent::workspace::hash(&bytes), sha.as_str().unwrap());
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, bytes).unwrap();
        if current["managed"].get(path) == Some(sha) {
            unchanged.push((
                target.clone(),
                fs::metadata(target).unwrap().modified().unwrap(),
            ));
        }
    }
    for path in current["managed"].as_object().unwrap().keys() {
        if !old.contains_key(path) {
            fs::remove_file(vault.join(path)).unwrap();
        }
    }
    fs::write(vault.join(MARKER), serde_json::to_vec(previous).unwrap()).unwrap();
    let plan = result(cli(root, &vault, &["vault", "upgrade"]));
    result(cli(
        root,
        &vault,
        &[
            "vault",
            "upgrade",
            "--apply",
            "--expect",
            plan["plan_sha256"].as_str().unwrap(),
        ],
    ));
    let policy =
        fs::read_to_string(vault.join("90_Agent/Evidence-and-Clarification-Policy.md")).unwrap();
    assert!(policy.contains("Before dependent work, after each answer and at handoff"));
    for (path, mtime) in unchanged {
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), mtime);
    }
    let installed: Value = serde_json::from_slice(&fs::read(vault.join(MARKER)).unwrap()).unwrap();
    assert_eq!(installed, *current);
    rejected(
        cli(
            root,
            &vault,
            &[
                "vault",
                "history",
                "--version",
                version,
                "--path",
                "../private",
            ],
        ),
        "outside this baseline",
    );
}

#[test]
fn reset_reviews_current_inventory_only_and_blocks_unknown_or_newer_markers() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("classroom");
    result(cli(root, &vault, &["vault", "init"]));
    let marker = vault.join(MARKER);
    let mut old: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    let path = "80_Templates/PBI.md";
    let upstream = fs::read(vault.join(path)).unwrap();
    fs::write(vault.join(path), "local classroom change").unwrap();
    fs::write(vault.join("retired.md"), "unknown historical ownership").unwrap();
    let settings = fs::read(vault.join("00_Governance/Settings.md")).unwrap();
    for invalid in ["999.0.0", "not-a-version"] {
        old["version"] = Value::from(invalid);
        fs::write(&marker, serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(
            !cli(root, &vault, &["vault", "upgrade", "--reset-managed"])
                .status
                .success()
        );
    }
    old["version"] = Value::from("0.0.1");
    fs::write(&marker, serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(!cli(root, &vault, &["vault", "upgrade"]).status.success());
    let args = ["vault", "upgrade", "--reset-managed"];
    let plan = result(cli(root, &vault, &args));
    assert!(
        planned_file(&plan, path).unwrap()["diff"]
            .as_str()
            .unwrap()
            .contains("-local classroom change")
    );
    let apply = [
        "vault",
        "upgrade",
        "--reset-managed",
        "--apply",
        "--expect",
        plan["plan_sha256"].as_str().unwrap(),
    ];
    fs::write(vault.join(path), "edit after preview").unwrap();
    rejected(cli(root, &vault, &apply), "plan changed");
    fs::write(vault.join(path), "local classroom change").unwrap();
    result(cli(root, &vault, &apply));
    assert_eq!(fs::read(vault.join(path)).unwrap(), upstream);
    assert_eq!(
        fs::read(vault.join("00_Governance/Settings.md")).unwrap(),
        settings
    );
    assert_eq!(
        fs::read_to_string(vault.join("retired.md")).unwrap(),
        "unknown historical ownership"
    );
}

#[test]
fn preview_upgrade_recognizes_only_the_exact_managed_inventory() {
    for known in [
        include_str!("fixtures/framework-2a83bd7.json"),
        include_str!("fixtures/framework-205bfb7.json"),
        include_str!("fixtures/framework-9e2ddbe.json"),
        include_str!("fixtures/framework-c7964de.json"),
        include_str!("fixtures/framework-62a863d.json"),
        include_str!("fixtures/framework-e91b853.json"),
        include_str!("fixtures/framework-00d5aed.json"),
        include_str!("fixtures/framework-2b5b47e.json"),
    ] {
        for edited in [false, true] {
            preview_upgrade(known.as_bytes(), edited);
        }
    }
}
fn preview_upgrade(known: &[u8], edited: bool) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("project");
    result(cli(root, &vault, &["vault", "init"]));
    let marker = vault.join(MARKER);
    let current = fs::read(&marker).unwrap();
    let prior: Value = serde_json::from_slice(known).unwrap();
    // Materialize actual managed bytes from each Git tree. Only store
    // differences absent from both release history and the starter.
    let delta: Value = serde_json::from_str(include_str!("fixtures/preview-bytes.json")).unwrap();
    for (name, sha) in prior["managed"].as_object().unwrap() {
        let digest = sha.as_str().unwrap();
        let target = vault.join(name);
        let bytes = if let Some(raw) = delta[digest].as_str() {
            raw.as_bytes().to_vec()
        } else {
            fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("framework/history/blobs")
                    .join(digest),
            )
            .unwrap_or_else(|_| fs::read(&target).unwrap())
        };
        assert_eq!(pm_agent::workspace::hash(&bytes), digest, "{name}");
        fs::write(target, bytes).unwrap();
    }
    let installed: Value = serde_json::from_slice(&current).unwrap();
    let template = [
        "80_Templates/TestCase.md",
        "80_Templates/Question.md",
        "80_Templates/PBI.md",
        "00_Governance/Schema.md",
    ]
    .into_iter()
    .find(|&name| prior["managed"][name] != installed["managed"][name])
    .expect("Each preview must exercise a changed template");
    let ledger = vault.join(".pm-agent/preview-receipt.json");
    fs::create_dir_all(ledger.parent().unwrap()).unwrap();
    fs::write(&ledger, b"synthetic receipt").unwrap();
    let mut altered: Value = serde_json::from_slice(known).unwrap();
    altered["managed"]["AGENTS.md"] = Value::String("0".repeat(64));
    fs::write(&marker, serde_json::to_vec(&altered).unwrap()).unwrap();
    assert!(!cli(root, &vault, &["vault", "upgrade"]).status.success());
    altered["content_sha256"] = Value::String(pm_agent::workspace::hash(
        &serde_json::to_vec(&altered["managed"]).unwrap(),
    ));
    fs::write(&marker, serde_json::to_vec(&altered).unwrap()).unwrap();
    assert!(!cli(root, &vault, &["vault", "upgrade"]).status.success());
    fs::write(&marker, known).unwrap();
    let original = vault.join("08_Verification/Cases/TC-OLD.md");
    fs::create_dir_all(original.parent().unwrap()).unwrap();
    fs::write(&original, b"Legacy project work").unwrap();
    assert_eq!(
        result(cli(root, &vault, &["vault", "status"]))["status"],
        "upgrade_available"
    );
    let mut args = vec!["vault", "upgrade"];
    if edited {
        fs::write(vault.join(template), "local edit").unwrap();
        args.extend(["--keep", template]);
    }
    let plan = result(cli(root, &vault, &args));
    args.extend(["--apply", "--expect", plan["plan_sha256"].as_str().unwrap()]);
    result(cli(root, &vault, &args));
    if edited {
        assert_eq!(fs::read(vault.join(template)).unwrap(), b"local edit");
    } else {
        assert_eq!(
            pm_agent::workspace::hash(&fs::read(vault.join(template)).unwrap()),
            installed["managed"][template]
        );
    }
    assert_eq!(fs::read(&ledger).unwrap(), b"synthetic receipt");
    assert_eq!(fs::read(&marker).unwrap(), current);
    assert_eq!(fs::read(&original).unwrap(), b"Legacy project work");
}
