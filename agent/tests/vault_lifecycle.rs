use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};

const CONTRIBUTOR_GUIDE: &str = "agent/AGENTS.md";
const MARKER: &str = "00_Governance/Framework-Version.json";
const HISTORICAL_PATH: &str = "90_Agent/Working-with-Agents.md";
const HISTORICAL_BYTES: &[u8] = include_bytes!("fixtures/vault/working-with-agents-09b7053.md.in");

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
    assert!(!vault.join(CONTRIBUTOR_GUIDE).exists());
    assert!(
        vault
            .join(".agents/skills/pm-agent-tools/SKILL.md")
            .is_file()
    );
    assert!(vault.join(".obsidian/app.json").is_file());
    assert!(vault.join("07_Decisions").is_dir());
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
    ];
    for (path, bytes) in data {
        fs::write(vault.join(path), bytes).unwrap();
    }

    let status = result(cli(root, &vault, &["vault", "status"]));
    assert_eq!(status["status"], "legacy");
    assert!(status["matching_legacy_files"].as_u64().unwrap() > 0);
    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(preview["can_apply"], false);
    assert_eq!(action(&preview, HISTORICAL_PATH), "update");
    assert_eq!(action(&preview, template), "conflict");
    assert!(planned_file(&preview, CONTRIBUTOR_GUIDE).is_none());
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
