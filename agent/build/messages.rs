//! Compile trusted application text to string literals for Clap, consts and Rust formatting.
//! This input is independent of the starter inventory and the project document renderer.
use serde::de::{Deserializer, MapAccess, Visitor};
use std::{
    collections::BTreeMap,
    fmt::{self, Write},
    fs,
    path::Path,
};

struct Catalog;

impl<'de> Visitor<'de> for Catalog {
    type Value = BTreeMap<String, String>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object of message strings")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut messages = BTreeMap::new();
        while let Some((key, value)) = map.next_entry::<String, String>()? {
            if !valid_name(&key)
                || value.trim().is_empty()
                || messages.insert(key.clone(), value).is_some()
            {
                return Err(serde::de::Error::custom(format!(
                    "invalid or duplicate message {key:?}"
                )));
            }
        }
        Ok(messages)
    }
}

fn valid_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub fn generate(root: &Path, output: &Path) {
    let locales = root.join("resources/locales");
    let mut messages = String::from("macro_rules! msg {\n");
    append(&mut messages, &locales.join("en"), "");
    append(&mut messages, &locales.join("zh-TW"), "zh_tw.");
    messages.push_str("}\n");
    fs::write(output.join("messages.rs"), messages).unwrap();

    let mut tools = String::from("macro_rules! tool_text {\n");
    let directory = root.join("resources/tools");
    append(&mut tools, &directory, "");
    tools.push_str("}\n");
    fs::write(output.join("tool_text.rs"), tools).unwrap();
}

fn append(code: &mut String, directory: &Path, prefix: &str) {
    println!("cargo:rerun-if-changed={}", directory.display());
    let mut files = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    files.sort();
    for path in files {
        if path.file_name().unwrap() == "SHA256SUMS" && directory.ends_with("resources/tools") {
            continue;
        }
        let domain = path.file_stem().unwrap().to_str().unwrap();
        assert!(
            valid_name(domain) && path.extension().is_some_and(|ext| ext == "json"),
            "invalid message catalog {path:?}"
        );
        let bytes = fs::read(&path).unwrap();
        let mut json = serde_json::Deserializer::from_slice(&bytes);
        let messages = json
            .deserialize_map(Catalog)
            .and_then(|m| json.end().map(|_| m))
            .unwrap_or_else(|e| panic!("{path:?}: {e}"));
        for (key, value) in messages {
            // A template cannot silently become static text or vice versa. Rust checks
            // format arguments at each call, including repeated fields and precision.
            let kind = if value.contains(['{', '}']) {
                "fmt "
            } else {
                ""
            };
            writeln!(
                code,
                "    ({kind}{prefix}{domain}.{key}) => {{ {value:?} }};"
            )
            .unwrap();
        }
    }
}
