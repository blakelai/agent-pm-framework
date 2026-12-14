use super::*;
use crate::workspace::atomic_create;

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};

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

#[test]
fn terminal_review_collects_overwrite_restore_and_keep_decisions() {
    let scratch = tempfile::tempdir().unwrap();
    let vault = starter::init(&scratch.path().join("vault")).unwrap();
    let workspace = Workspace::open(&vault).unwrap();
    fs::remove_file(vault.join(MARKER)).unwrap();
    let overwrite = vault.join("80_Templates/PBI.md");
    let restore = vault.join("00_Governance/Schema.md");
    let keep = vault.join("90_Agent/Skills-Index.md");
    fs::write(&overwrite, b"custom template").unwrap();
    fs::remove_file(&restore).unwrap();
    fs::write(&keep, b"custom guide").unwrap();

    let before = preview(&workspace, &[]).unwrap();
    let conflict_paths: Vec<_> = before
        .plan
        .files
        .iter()
        .filter(|entry| entry.action == Action::Conflict)
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(
        conflict_paths,
        [
            "00_Governance/Schema.md",
            "80_Templates/PBI.md",
            "90_Agent/Skills-Index.md"
        ]
    );
    let mut plan = before.plan;
    let mut prompts = Vec::new();
    ask_file_decisions(&mut plan, &mut &b"yes\ninvalid\ny\n\n"[..], &mut prompts).unwrap();
    let text = String::from_utf8(prompts).unwrap();
    assert!(text.contains("Add the reviewed candidate?"));
    assert_eq!(text.matches("80_Templates/PBI.md").count(), 2);
    let resolved = preview_plan(&workspace, plan).unwrap();
    assert!(resolved.can_apply);
    for (path, expected) in [
        ("00_Governance/Schema.md", Action::Add),
        ("80_Templates/PBI.md", Action::Update),
        ("90_Agent/Skills-Index.md", Action::Preserve),
    ] {
        assert_eq!(
            resolved
                .plan
                .files
                .iter()
                .find(|entry| entry.path == path)
                .unwrap()
                .action,
            expected
        );
    }
    assert_eq!(fs::read(overwrite).unwrap(), b"custom template");
    assert!(!restore.exists());
    assert_eq!(fs::read(keep).unwrap(), b"custom guide");
    assert!(!vault.join(".pm-agent").exists());
}

#[test]
fn terminal_review_cancels_on_quit_or_end_of_input() {
    let scratch = tempfile::tempdir().unwrap();
    let vault = starter::init(&scratch.path().join("vault")).unwrap();
    let workspace = Workspace::open(&vault).unwrap();
    fs::remove_file(vault.join(MARKER)).unwrap();
    fs::write(vault.join("80_Templates/PBI.md"), b"custom template").unwrap();
    for mut input in [&b"q\n"[..], &b""[..]] {
        let mut plan = preview(&workspace, &[]).unwrap().plan;
        let error = ask_file_decisions(&mut plan, &mut input, &mut Vec::new()).unwrap_err();
        assert!(error.to_string().contains("Vault upgrade cancelled"));
    }
    assert!(!vault.join(".pm-agent").exists());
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
    let path = workspace.path(asset.path).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
    let journal = Journal {
        format: JOURNAL_FORMAT,
        id: Uuid::new_v4(),
        plan_sha256: "review-fixture".into(),
        target_version: starter::version(),
        target_content_sha256: Release::bundled().content_sha256,
        old_marker: None,
        files: vec![SavedFile {
            staged: None,
            path: asset.path.into(),
            original: Some(Snapshot {
                bytes: b"old template bytes".to_vec(),
                access: Access::capture(&fs::metadata(path).unwrap()),
            }),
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
    let (_temp, workspace, journal, asset) = interrupted();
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
    #[cfg(unix)]
    {
        fs::set_permissions(&changed, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(recover(&workspace).is_err());
        assert_eq!(fs::metadata(&changed).unwrap().mode() & 0o7777, 0o640);
        fs::set_permissions(&changed, fs::Permissions::from_mode(0o664)).unwrap();
    }
    assert_eq!(recover(&workspace).unwrap()["status"], "rolled_back");
    assert!(read(&workspace, asset.path, MAX_ASSET).unwrap() == journal.files[0].original);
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

#[cfg(unix)]
#[test]
fn rollback_recreates_a_removed_framework_file_with_its_original_access() {
    let (_temp, workspace, mut journal, asset) = interrupted();
    let path = workspace.path(asset.path).unwrap();
    journal.files[0].target_sha256 = None;
    fs::remove_file(&path).unwrap();

    // A retired file is absent from the target by the time rollback runs.
    rollback(&workspace, &journal).unwrap();

    assert_eq!(fs::read(&path).unwrap(), b"old template bytes");
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o664);
    assert!(read(&workspace, asset.path, MAX_ASSET).unwrap() == journal.files[0].original);
}

#[test]
fn successive_verified_bases_merge_only_each_releases_delta() {
    const PATH: &str = "80_Templates/PBI.md";
    let scratch = tempfile::tempdir().unwrap();
    let vault = starter::init(&scratch.path().join("classroom")).unwrap();
    let w = Workspace::open(&vault).unwrap();
    let versions: [&[u8]; 3] = [
        b"heading\nA1\n\nB1\n\nlocal\n",
        b"heading\nA2\n\nB1\n\nlocal\n",
        b"heading\nA2\n\nB3\n\nlocal\n",
    ];
    let blobs = versions.iter().map(|bytes| (hash(bytes), *bytes)).collect();
    let release = |index: usize| {
        let managed = BTreeMap::from([(PATH.to_owned(), hash(versions[index]))]);
        Release {
            format: 2,
            version: format!("1.0.{index}"),
            content_sha256: Some(Release::digest(&managed)),
            managed,
        }
    };
    fs::write(vault.join(PATH), b"heading\nA1\n\nB1\n\nclassroom\n").unwrap();
    for (i, expected) in [
        b"heading\nA2\n\nB1\n\nclassroom\n",
        b"heading\nA2\n\nB3\n\nclassroom\n",
    ]
    .into_iter()
    .enumerate()
    {
        let loaded = Loaded {
            base: Some(release(i)),
            target: release(i + 1),
            legacy: vec![],
            marker: None,
            reset_managed: false,
        };
        let p = review_with_blobs(&w, &loaded, &[], &blobs).unwrap();
        let e = &p.plan.files[0];
        assert!(p.can_apply);
        assert_eq!(e.reason.as_deref(), Some("three_way_merge"));
        assert_eq!(e.staged.as_deref(), Some(expected.as_slice()));
        assert_eq!(e.target_sha256, Some(hash(expected)));
        fs::write(vault.join(PATH), expected).unwrap();
    }
    fs::write(vault.join(PATH), b"heading\nA2\n\nB-local\n\nlocal\n").unwrap();
    let loaded = Loaded {
        base: Some(release(1)),
        target: release(2),
        legacy: vec![],
        marker: None,
        reset_managed: false,
    };
    let blocked = review_with_blobs(&w, &loaded, &[], &blobs).unwrap();
    assert!(!blocked.can_apply);
    assert_eq!(blocked.plan.files[0].action, Action::Conflict);
    let kept = review_with_blobs(&w, &loaded, &[PATH.into()], &blobs).unwrap();
    assert!(kept.can_apply);
    assert_eq!(kept.plan.files[0].action, Action::Preserve);
}

#[test]
fn recovery_recognizes_only_the_reviewed_edited_bytes() {
    let (_temp, workspace, mut journal, asset) = interrupted();
    let edited = b"reviewed classroom fixture".to_vec();
    let file = &mut journal.files[0];
    file.staged = Some(edited.clone());
    file.target_sha256 = Some(hash(&edited));
    journal.check(&workspace, &Release::bundled()).unwrap();
    fs::write(workspace.path(asset.path).unwrap(), b"external edit").unwrap();
    assert!(rollback(&workspace, &journal).is_err());
    fs::write(workspace.path(asset.path).unwrap(), edited).unwrap();
    rollback(&workspace, &journal).unwrap();
    assert!(read(&workspace, asset.path, MAX_ASSET).unwrap() == journal.files[0].original);
}
