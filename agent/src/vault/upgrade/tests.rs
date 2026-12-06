use super::*;

#[test]
fn plans_only_replace_known_bytes_and_preserve_an_unchanged_upstream_override() {
    assert_eq!(
        classify(Some("old"), None, Some(Some("old")), &[]).0,
        Action::Remove
    );
    assert_eq!(
        classify(Some("custom"), None, Some(Some("old")), &[]).0,
        Action::Conflict
    );
    assert_eq!(
        classify(Some("custom"), Some("old"), Some(Some("old")), &[]).0,
        Action::Preserve
    );
    assert_eq!(classify(None, Some("new"), None, &[None]).0, Action::Add);
    assert_eq!(
        classify(None, Some("new"), None, &[Some("old")]).0,
        Action::Conflict
    );
}

fn interrupted() -> (
    tempfile::TempDir,
    Workspace,
    Journal,
    &'static starter::Asset,
) {
    let scratch = tempfile::tempdir().unwrap();
    let vault = starter::init(&scratch.path().join("vault")).unwrap();
    let workspace = Workspace::open(&vault).unwrap();
    fs::remove_file(workspace.path(MARKER).unwrap()).unwrap();
    let asset = ASSETS
        .iter()
        .find(|asset| asset.path == "80_Templates/PBI.md")
        .unwrap();
    let journal = Journal {
        format: 1,
        id: Uuid::new_v4(),
        plan_sha256: "review-fixture".into(),
        target_version: starter::version(),
        old_marker: None,
        files: vec![SavedFile {
            path: asset.path.into(),
            bytes: Some(b"old template bytes".to_vec()),
            target_sha256: Some(hash(asset.bytes)),
        }],
        new_directories: BTreeSet::new(),
    };
    let lock = WorkspaceLock::acquire(&workspace).unwrap();
    journal.save(&workspace).unwrap();
    save_backup(&workspace, &journal).unwrap();
    drop(lock);
    (scratch, workspace, journal, asset)
}

#[test]
fn pending_upgrade_blocks_writers_and_recovers_without_overwriting_external_edits() {
    let (_temp, workspace, _journal, asset) = interrupted();
    assert_eq!(status(&workspace).unwrap()["status"], "recovery_required");
    assert!(WorkspaceLock::acquire(&workspace).is_err());
    assert!(WorkspaceLock::retention(&workspace).is_err());
    let changed = workspace.path(asset.path).unwrap();
    fs::write(&changed, b"edited outside pm-agent").unwrap();
    let error = recover(&workspace).unwrap_err();
    assert!(format!("{error:#}").contains("edited during the upgrade"));
    assert_eq!(fs::read(&changed).unwrap(), b"edited outside pm-agent");
    assert!(workspace.path(PENDING).unwrap().exists());

    fs::write(&changed, asset.bytes).unwrap();
    assert_eq!(recover(&workspace).unwrap()["status"], "rolled_back");
    assert_eq!(fs::read(changed).unwrap(), b"old template bytes");
    assert!(!workspace.path(MARKER).unwrap().exists());
    assert_eq!(recover(&workspace).unwrap()["status"], "no_pending_upgrade");
    assert!(WorkspaceLock::acquire(&workspace).is_ok());
}

#[test]
fn recovery_after_the_last_marker_write_keeps_the_committed_upgrade() {
    let (_temp, workspace, _journal, asset) = interrupted();
    let (_, marker) = starter::marker().unwrap();
    atomic_create(&workspace.path(MARKER).unwrap(), &marker).unwrap();
    let report = recover(&workspace).unwrap();
    assert_eq!(report["status"], "committed");
    assert!(
        workspace
            .path(report["backup"].as_str().unwrap())
            .unwrap()
            .is_file()
    );
    assert_eq!(
        fs::read(workspace.path(asset.path).unwrap()).unwrap(),
        asset.bytes
    );
    assert!(!workspace.path(PENDING).unwrap().exists());
}
