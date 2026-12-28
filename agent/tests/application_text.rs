//! Application messages must work without project files or a source checkout.
use std::collections::BTreeSet;
use std::{fs, path::Path, process::Command};

#[test]
fn help_is_embedded_and_independent_of_vault_and_environment_language() {
    let temp = tempfile::tempdir().unwrap();
    let locales = temp.path().join("tools/locales");
    fs::create_dir_all(&locales).unwrap();
    for lang in ["en", "zh-TW"] {
        fs::write(locales.join(format!("{lang}.json")), "{").unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .current_dir(temp.path())
            .env("LANG", lang)
            .args(["chat", "--help"])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert!(String::from_utf8(output.stdout).unwrap().starts_with(
            "Run or resume an Agent task; questions and approvals pause it durably\n\nUsage: pm-agent chat [OPTIONS] [PROMPT]\n"
        ));
    }
}

#[test]
fn every_application_message_has_a_caller() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut keys = BTreeSet::new();
    for (locale, prefix) in [("en", ""), ("zh-TW", "zh_tw.")] {
        for file in fs::read_dir(root.join("resources/locales").join(locale)).unwrap() {
            let path = file.unwrap().path();
            let domain = path.file_stem().unwrap().to_str().unwrap();
            let messages: std::collections::BTreeMap<String, String> =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            for key in messages.keys() {
                keys.insert(format!("{prefix}{domain}.{key}"));
            }
        }
    }
    assert_eq!(keys, catalog_references(root, "msg"));
}

fn catalog_references(root: &Path, name: &str) -> BTreeSet<String> {
    let pattern =
        regex::Regex::new(&format!(r"{name}!\(\s*(?:fmt\s+)?([a-z0-9_.\s]+)\s*\)")).unwrap();
    let mut references = BTreeSet::new();
    for file in walkdir::WalkDir::new(root.join("src")) {
        let file = file.unwrap();
        if file.path().extension().is_some_and(|ext| ext == "rs") {
            for found in pattern.captures_iter(&fs::read_to_string(file.path()).unwrap()) {
                references.insert(found[1].split_whitespace().collect::<String>());
            }
        }
    }
    references
}

fn checked_prompt_files(prompts: &Path, expected: &str) -> BTreeSet<String> {
    let mut files = BTreeSet::new();
    let mut sums = BTreeSet::new();
    let manifest = prompts.join("SHA256SUMS");
    for entry in walkdir::WalkDir::new(prompts) {
        let entry = entry.unwrap();
        if entry.file_type().is_dir() || entry.path() == manifest {
            continue;
        }
        let path = entry.path();
        assert!(entry.file_type().is_file());
        let name = path
            .strip_prefix(prompts)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        assert!(name.ends_with(".md"), "unexpected prompt file: {name}");
        let bytes = fs::read(path).unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(!text.trim().is_empty() && !text.contains('\r'), "{name}");
        if name == "task/discarded.md" {
            // Embedded inside a byte-stable JSON envelope via concat!.
            assert_eq!(serde_json::to_string(text).unwrap(), format!(r#""{text}""#));
        }
        sums.insert(format!("{}  {name}\n", pm_agent::workspace::hash(&bytes)));
        files.insert(name);
    }
    let mut rows = BTreeSet::new();
    for row in expected.split_inclusive('\n') {
        assert!(
            rows.insert(row.to_owned()),
            "duplicate prompt manifest row: {row}"
        );
    }
    assert_eq!(sums, rows);
    files
}

const MANIFEST: &str = include_str!("../resources/prompts/SHA256SUMS");

#[test]
#[should_panic(expected = "duplicate prompt manifest row")]
fn prompt_inventory_rejects_duplicate_rows() {
    let prompts = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/prompts");
    let first = MANIFEST.split_inclusive('\n').next().unwrap();
    checked_prompt_files(&prompts, &format!("{MANIFEST}{first}"));
}

#[test]
#[should_panic(expected = "unexpected prompt file: task/SHA256SUMS")]
fn prompt_inventory_rejects_nested_manifests() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("task")).unwrap();
    fs::write(temp.path().join("task/SHA256SUMS"), "").unwrap();
    checked_prompt_files(temp.path(), "");
}

#[test]
fn prompt_inventory_matches_embedded_files_and_exact_bytes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = checked_prompt_files(&root.join("resources/prompts"), MANIFEST);
    let include =
        regex::Regex::new(r#"include_str!\(\s*"(?:\.\./)+resources/prompts/([^"]+)""#).unwrap();
    let mut referenced = BTreeSet::new();
    for entry in walkdir::WalkDir::new(root.join("src")) {
        let entry = entry.unwrap();
        if entry.path().extension().is_some_and(|ext| ext == "rs") {
            for capture in include.captures_iter(&fs::read_to_string(entry.path()).unwrap()) {
                referenced.insert(capture[1].to_owned());
            }
        }
    }
    assert!(referenced.remove("SHA256SUMS"));
    assert_eq!(files, referenced);
}

#[path = "../build/messages.rs"]
mod messages;

#[test]
fn invalid_tool_catalogs_fail_generation() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    for dir in ["locales/en", "locales/zh-TW", "tools"] {
        fs::create_dir_all(root.join("resources").join(dir)).unwrap();
    }
    let file = root.join("resources/tools/example.json");
    for invalid in [
        r#"{"bad-key":"value"}"#,
        r#"{"text":"   "}"#,
        r#"{"text":"first","text":"second"}"#,
        r#"{"text":12}"#,
        r#"{"text":"value"} {}"#,
    ] {
        fs::write(&file, invalid).unwrap();
        assert!(std::panic::catch_unwind(|| messages::generate(root, root)).is_err());
    }
    fs::write(file, r#"{"text":"value"}"#).unwrap();
    messages::generate(root, root);
}

fn tool_inventory(tools: &Path) -> (String, BTreeSet<String>) {
    let mut sums = String::new();
    let mut keys = BTreeSet::new();
    let files: BTreeSet<_> = fs::read_dir(tools)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    for file in files {
        assert!(file.symlink_metadata().unwrap().is_file());
        if file == tools.join("SHA256SUMS") {
            continue;
        }
        let bytes = fs::read(&file).unwrap();
        let domain = file.file_stem().unwrap().to_str().unwrap();
        sums.push_str(&format!(
            "{}  {domain}.json\n",
            pm_agent::workspace::hash(&bytes)
        ));
        let entries: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&bytes).unwrap();
        assert!(!entries.is_empty());
        for key in entries.keys() {
            keys.insert(format!("{domain}.{key}"));
        }
    }
    (sums, keys)
}

#[test]
fn tool_descriptions_match_reviewed_files_and_callers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (sums, keys) = tool_inventory(&root.join("resources/tools"));
    assert_eq!(sums, include_str!("../resources/tools/SHA256SUMS"));
    assert_eq!(keys, catalog_references(root, "tool_text"));
}

#[test]
fn tool_inventory_detects_text_changes_and_key_drift() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("review.json");
    fs::write(&file, r#"{"suffix":" leading space"}"#).unwrap();
    let (sums, keys) = tool_inventory(temp.path());
    fs::write(&file, r#"{"suffix":"leading space"}"#).unwrap();
    let (changed, same_keys) = tool_inventory(temp.path());
    assert_ne!(sums, changed);
    assert_eq!(keys, same_keys);
    fs::write(file, r#"{"other":" leading space"}"#).unwrap();
    let (_, renamed) = tool_inventory(temp.path());
    assert!(!keys.is_subset(&renamed));
    assert!(!renamed.is_subset(&keys));
}
