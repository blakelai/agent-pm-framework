use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, env, fs, path::PathBuf};

fn main() {
    let crate_root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let root = crate_root.parent().unwrap();
    let inventory = crate_root.join("framework/starter.tsv");
    println!("cargo:rerun-if-changed={}", inventory.display());
    let mut seen = BTreeSet::new();
    let mut assets = String::from("&[\n");
    for line in fs::read_to_string(inventory).unwrap().lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        let (path, seed_hash) = match fields.as_slice() {
            ["managed", path] => (*path, None),
            ["seed", path, hash] => (*path, Some(*hash)),
            _ => panic!("Invalid starter inventory row {line:?}"),
        };
        assert!(
            path.split('/').all(|component| {
                !matches!(component, "" | "." | "..")
                    && component
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
            }) && seen.insert(path.to_ascii_lowercase()),
            "Invalid or duplicate starter path {path:?}"
        );
        let mut source = root.to_path_buf();
        for component in path.split('/') {
            source.push(component);
            let metadata = fs::symlink_metadata(&source)
                .unwrap_or_else(|error| panic!("Cannot read starter path {source:?}: {error}"));
            assert!(!metadata.is_symlink(), "Linked starter path {source:?}");
        }
        println!("cargo:rerun-if-changed={}", source.display());
        let metadata = fs::metadata(&source).unwrap();
        assert!(
            metadata.is_file() && metadata.len() <= 2 * 1024 * 1024,
            "Expected a bounded regular starter file {path}"
        );
        if let Some(hash) = seed_hash {
            let content = fs::read(&source).unwrap();
            assert_eq!(
                hash,
                format!("{:x}", Sha256::digest(content)),
                "Starter seed {path} differs from its reviewed default"
            );
        }
        assets.push_str(&format!(
            "    Asset {{ path: {path:?}, bytes: include_bytes!({source:?}), managed: {} }},\n",
            seed_hash.is_none()
        ));
    }
    assets.push_str("]\n");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(output.join("vault_starter.rs"), assets).unwrap();
}
