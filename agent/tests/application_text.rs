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
    let pattern = regex::Regex::new(r"msg!\(\s*(?:fmt\s+)?([a-z0-9_.\s]+)\s*\)").unwrap();
    let mut references = BTreeSet::new();
    for file in walkdir::WalkDir::new(root.join("src")) {
        let file = file.unwrap();
        if file.path().extension().is_some_and(|ext| ext == "rs") {
            for found in pattern.captures_iter(&fs::read_to_string(file.path()).unwrap()) {
                references.insert(found[1].split_whitespace().collect::<String>());
            }
        }
    }
    assert_eq!(
        keys.difference(&references).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "unused messages"
    );
    assert!(references.is_subset(&keys));
}
