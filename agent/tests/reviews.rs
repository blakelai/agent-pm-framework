use pm_agent::{
    editing::{Edit, Target},
    materials,
    records::{self, Records},
    reviews, sources, validation,
    workspace::{self, Workspace},
};
use serde_json::{Value, json};
fn put(w: &Workspace, path: &str, m: Value, body: &str) {
    workspace::atomic_write(
        &w.path(path).unwrap(),
        workspace::note(m, body).unwrap().as_bytes(),
    )
    .unwrap();
}
fn fixture() -> (tempfile::TempDir, Workspace, String) {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().into());
    put(
        &w,
        "00_Governance/Project.md",
        json!({"id":"PROJECT-TEST","type":"project","language":"en","title":"Synthetic project"}),
        "# Synthetic project",
    );
    put(
        &w,
        "00_Governance/Settings.md",
        json!({"type":"project_settings","language":"en","title":"Settings","document_language":"en","agent_language":"en"}),
        "# Settings",
    );
    workspace::atomic_write(
        &w.path("tools/locales/en.json").unwrap(),
        include_bytes!("../../tools/locales/en.json"),
    )
    .unwrap();
    workspace::atomic_write(
        &w.path("input.txt").unwrap(),
        "Synthetic source. 原文保留".as_bytes(),
    )
    .unwrap();
    sources::ingest(&w, "input.txt").unwrap();
    let id = materials::Catalog::load(&w).entries[0].id.clone();
    sources::evidence(
        &Records::load(&w).unwrap(),
        sources::Evidence {
            id: "EVD-ONE",
            claim: "Synthetic statement",
            source: Some(&id),
            locator: Some("text line 1"),
            repo: None,
            path: None,
            start: None,
            end: None,
        },
    )
    .unwrap();
    (dir, w, id)
}
fn set(e: &mut Edit, k: &str, v: &str) {
    e.apply(&Target::Property(k.into()), v).unwrap();
}
fn edit(w: &Workspace, target: &str, id: &str) -> Edit {
    let r = Records::load(w).unwrap();
    let d = r.by_id(target).unwrap();
    let mut e = Edit::material_review(w, target, &d.hash).unwrap();
    for (k, v) in [
        ("id", id),
        ("title", "Synthetic material review"),
        ("coverage", "full"),
        ("locator", "text line 1"),
        (
            "review_scope",
            "All supplied text; no charts in this synthetic fixture",
        ),
        ("reviewed_by", "Synthetic reviewer"),
        ("reviewed_at", "2026-01-01T08:00:00Z"),
        (
            "review_method",
            "Compared original text against the supplied statement",
        ),
        ("review_basis", "original"),
        ("outcome", "verified"),
        ("findings", "Synthetic content matched the recorded scope"),
        ("workflow_status", "recorded"),
    ] {
        set(&mut e, k, v);
    }
    e.apply(
        &Target::Body,
        "# Synthetic review\n\nThis fixture does not represent business approval.",
    )
    .unwrap();
    e
}
fn save(w: &Workspace, e: &Edit) -> String {
    let p = e.preview(w).unwrap();
    e.save(w, &p).unwrap().path
}
fn summary(w: &Workspace, id: &str) -> reviews::Summary {
    let r = Records::load(w).unwrap();
    reviews::summary(&r, r.by_id(id).unwrap())
}
fn update(w: &Workspace, path: &str, key: &str, value: Value) {
    let d = records::read(w, path).unwrap();
    let mut m = d.metadata;
    m[key] = value;
    put(w, path, m, &d.body);
}

#[test]
fn reviewed_save_is_explicit_preserves_material_and_uses_actual_fields() {
    let (_dir, w, id) = fixture();
    let r = Records::load(&w).unwrap();
    let source = r.by_id(&id).unwrap();
    let source_text = w.read(&source.path).unwrap();
    let evidence = w.read("01_Sources/Evidence/EVD-ONE.md").unwrap();
    let asset = std::fs::read(w.path(source.metadata["asset"].as_str().unwrap()).unwrap()).unwrap();
    let e = edit(&w, &id, "REVIEW-ONE");
    let p = e.preview(&w).unwrap();
    assert!(!w.path(&p.path).unwrap().exists());
    assert!(!summary(&w, &id).verified);
    let saved = e.save(&w, &p).unwrap();
    assert!(saved.audit_path.is_some());
    assert!(summary(&w, &id).verified);
    assert_eq!(summary(&w, &id).state, "verified");
    assert_eq!(w.read(&source.path).unwrap(), source_text);
    assert_eq!(w.read("01_Sources/Evidence/EVD-ONE.md").unwrap(), evidence);
    assert_eq!(
        std::fs::read(w.path(source.metadata["asset"].as_str().unwrap()).unwrap()).unwrap(),
        asset
    );
    assert!(Edit::load(&w, &saved.path).is_err());
    assert!(
        !validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.code == "SOURCE_REVIEW")
    );
    let claim = edit(&w, "EVD-ONE", "REVIEW-CLAIM");
    save(&w, &claim);
    assert!(summary(&w, "EVD-ONE").verified);
    assert!(!validation::inspect(&w).unwrap().iter().any(|f| matches!(
        f.code,
        "SOURCE_REVIEW" | "EVIDENCE_REVIEW" | "VISUAL_REVIEW_REQUIRED"
    )));
    let inspected = materials::inspect(&w, &id).unwrap();
    assert_eq!(inspected.total_reviews, 2);
    assert!(inspected.claims[0].review.verified);
    assert!(
        w.read(saved.audit_path.as_deref().unwrap())
            .unwrap()
            .contains("language: \"en\"")
    );
}
#[test]
fn draft_partial_and_negative_reviews_preserve_unknowns_and_do_not_verify() {
    let (_dir, w, id) = fixture();
    let d = Records::load(&w).unwrap().by_id(&id).unwrap().clone();
    let mut blank = Edit::material_review(&w, &id, &d.hash).unwrap();
    assert!(
        blank
            .entries()
            .iter()
            .filter(|e| matches!(
                e.label.as_str(),
                "reviewed_by" | "reviewed_at" | "outcome" | "coverage"
            ))
            .all(|e| e.value.is_empty())
    );
    set(&mut blank, "id", "REVIEW-DRAFT");
    set(&mut blank, "title", "Pending review");
    blank
        .apply(&Target::Body, "# Pending review\n\nAwait actual review.")
        .unwrap();
    let path = save(&w, &blank);
    assert!(Edit::load(&w, &path).is_ok());
    assert!(!summary(&w, &id).verified);
    for field in [
        "reviewed_by",
        "reviewed_at",
        "review_scope",
        "review_method",
        "findings",
        "locator",
    ] {
        let mut e = edit(&w, &id, "REVIEW-FAIL");
        set(&mut e, field, "");
        assert!(e.preview(&w).is_err(), "{field}");
    }
    let mut partial = edit(&w, &id, "REVIEW-PARTIAL");
    set(&mut partial, "coverage", "partial");
    assert!(partial.preview(&w).is_err());
    set(&mut partial, "follow_up", "Review the remaining scope");
    save(&w, &partial);
    assert_eq!(summary(&w, &id).state, "partial");
    let mut negative = edit(&w, &id, "REVIEW-NEGATIVE");
    set(&mut negative, "outcome", "unavailable");
    set(&mut negative, "follow_up", "Supply legible content");
    set(
        &mut negative,
        "previous_records",
        "[[01_Sources/Reviews/REVIEW-PARTIAL]]",
    );
    set(&mut negative, "reviewed_at", "2026-01-02T08:00:00Z");
    save(&w, &negative);
    assert!(!summary(&w, &id).verified);
}
#[test]
fn corrections_are_explicit_history_is_retained_and_conflicts_block() {
    let (_dir, w, id) = fixture();
    let first = save(&w, &edit(&w, &id, "REVIEW-A"));
    let original = w.read(&first).unwrap();
    save(&w, &edit(&w, &id, "REVIEW-B"));
    assert!(!summary(&w, &id).verified);
    assert!(summary(&w, &id).problem.unwrap().contains("Conflicting"));
    let mut e = edit(&w, &id, "REVIEW-C");
    set(
        &mut e,
        "previous_records",
        "[[01_Sources/Reviews/REVIEW-A]]\n[[01_Sources/Reviews/REVIEW-B]]",
    );
    assert!(e.preview(&w).is_err());
    set(&mut e, "reviewed_at", "2026-01-03T08:00:00Z");
    set(&mut e, "outcome", "follow_up");
    set(&mut e, "follow_up", "Resolve a newly observed discrepancy");
    save(&w, &e);
    assert_eq!(summary(&w, &id).state, "follow_up");
    assert_eq!(w.read(&first).unwrap(), original);
    let mut wrong = edit(&w, "EVD-ONE", "REVIEW-WRONG");
    set(
        &mut wrong,
        "previous_records",
        "[[01_Sources/Reviews/REVIEW-A]]",
    );
    set(&mut wrong, "reviewed_at", "2026-01-04T08:00:00Z");
    assert!(wrong.preview(&w).is_err());
}
#[test]
fn changed_original_target_or_extraction_blocks_save_and_invalidates_recorded_review() {
    let (_dir, w, id) = fixture();
    let r = Records::load(&w).unwrap();
    let source = r.by_id(&id).unwrap();
    let path = source.metadata["asset"].as_str().unwrap();
    let raw = std::fs::read(w.path(path).unwrap()).unwrap();
    let e = edit(&w, &id, "REVIEW-A");
    let p = e.preview(&w).unwrap();
    workspace::atomic_write(&w.path(path).unwrap(), b"Changed").unwrap();
    assert!(e.save(&w, &p).is_err());
    workspace::atomic_write(&w.path(path).unwrap(), &raw).unwrap();
    save(&w, &e);
    let mut text_review = edit(&w, &id, "REVIEW-B");
    set(&mut text_review, "review_basis", "original_and_extraction");
    set(&mut text_review, "reviewed_at", "2026-01-02T08:00:00Z");
    set(
        &mut text_review,
        "previous_records",
        "[[01_Sources/Reviews/REVIEW-A]]",
    );
    save(&w, &text_review);
    assert!(summary(&w, &id).verified);
    let extracted = format!("01_Sources/Extracted/{id}.md");
    workspace::atomic_write(&w.path(&extracted).unwrap(), b"Changed extraction").unwrap();
    assert!(!summary(&w, &id).verified);
    assert!(
        validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.code == "MATERIAL_REVIEW_STALE")
    );
    update(&w, &source.path, "title", json!("Changed source note"));
    assert!(e.preview(&w).is_err());
    assert!(Edit::material_review(&w, &id, &source.hash).is_err());
}
#[test]
fn review_profile_rejects_forged_fields_times_simulation_and_invalid_associations() {
    let (_dir, w, id) = fixture();
    let e = edit(&w, &id, "REVIEW-A");
    let path = save(&w, &e);
    let original = w.read(&path).unwrap();
    for (key, value) in [
        ("workflow_schema", json!("unknown")),
        ("simulation", json!(true)),
        ("reviewed_at", json!("2999-01-01T00:00:00Z")),
        ("target_sha256", json!("bad")),
        ("source_id", json!("SRC-MISSING")),
        ("target", json!("[[01_Sources/Evidence/EVD-ONE]]")),
    ] {
        update(&w, &path, key, value);
        assert!(!summary(&w, &id).verified, "{key}");
        workspace::atomic_write(&w.path(&path).unwrap(), original.as_bytes()).unwrap();
    }
    let mut claim = edit(&w, "EVD-ONE", "REVIEW-C");
    set(&mut claim, "locator", "invented page");
    assert!(claim.preview(&w).is_err());
    let mut e = edit(&w, &id, "REVIEW-B");
    assert!(
        e.apply(&Target::Property("target_sha256".into()), "replacement")
            .is_err()
    );
    update(
        &w,
        "01_Sources/Evidence/EVD-ONE.md",
        "source",
        json!("[[00_Governance/Project]]"),
    );
    let claim = Records::load(&w).unwrap().by_id("EVD-ONE").unwrap().clone();
    assert!(Edit::material_review(&w, "EVD-ONE", &claim.hash).is_err());
}
#[test]
fn review_language_drafts_and_legacy_states_keep_existing_boundaries() {
    let (_dir, w, id) = fixture();
    let d = Records::load(&w).unwrap().by_id(&id).unwrap().clone();
    update(&w, &d.path, "review_status", json!("verified"));
    assert_eq!(summary(&w, &id).state, "legacy_verified");
    update(
        &w,
        "00_Governance/Settings.md",
        "document_language",
        json!("zh-TW"),
    );
    let mut e = edit(&w, &id, "REVIEW-ZH");
    set(&mut e, "title", "素材審查");
    set(&mut e, "findings", "已核對提供的原文");
    e.apply(&Target::Body, "# 素材審查\n\n僅限合成測試資料。")
        .unwrap();
    let p = e.preview(&w).unwrap();
    assert!(p.content.contains("language: \"zh-TW\""));
    assert!(w.save_draft(&p.path, &p.content, None, &[]).is_err());
    e.save(&w, &p).unwrap();
    assert_eq!(summary(&w, &id).state, "verified");
    update(&w, &p.path, "workflow_schema", json!("invalid"));
    assert!(
        !summary(&w, &id).verified,
        "Invalid new history must not fall back to a legacy flag"
    );
}

#[test]
fn review_preview_is_bounded_and_changed_original_or_malformed_history_fails_closed() {
    let (_dir, w, id) = fixture();
    let path = save(&w, &edit(&w, &id, "REVIEW-LONG"));
    let original = w.read(&path).unwrap();
    update(&w, &path, "findings", json!("完整的觀察結果".repeat(5000)));
    let r = Records::load(&w).unwrap();
    let list = reviews::entries(&r, &id);
    assert!(list[0].content.len() < 17000);
    assert!(list[0].content.contains("Review preview truncated: true"));
    assert!(w.read(&path).unwrap().len() > 16000);
    let source = r.by_id(&id).unwrap();
    let asset = w.path(source.metadata["asset"].as_str().unwrap()).unwrap();
    let raw = std::fs::read(&asset).unwrap();
    workspace::atomic_write(&asset, b"Changed after recording").unwrap();
    assert!(!summary(&w, &id).verified);
    workspace::atomic_write(&asset, &raw).unwrap();
    workspace::atomic_write(&w.path(&path).unwrap(), original.as_bytes()).unwrap();
    update(&w, &path, "id", Value::Null);
    assert!(Records::load(&w).is_err());
    assert!(materials::Catalog::load(&w).problem.is_some());
}

#[cfg(unix)]
#[test]
fn operator_cli_review_pty() {
    let (_scratch, w, id) = fixture();
    let source = records::read(&w, &Records::load(&w).unwrap().by_id(&id).unwrap().path).unwrap();
    let result = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/reviews/review_cli_pty.py"
        ))
        .arg(env!("CARGO_BIN_EXE_pm-agent"))
        .arg(&w.root)
        .arg(&id)
        .arg(&source.path)
        .arg(source.metadata["asset"].as_str().unwrap())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(summary(&w, &id).verified && summary(&w, "EVD-ONE").verified);
    assert!(
        !validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| matches!(f.code, "SOURCE_REVIEW" | "EVIDENCE_REVIEW"))
    );
}

fn pm(w: &Workspace, args: &[&str], exit: i32) -> Value {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .arg("pm")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(exit),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
#[test]
fn default_intake_pins_inbox_versions_and_respects_formal_source_and_claim_reviews() {
    let (_dir, w, id) = fixture();
    let path = "01_Sources/Inbox/team/brief.txt";
    let raw = std::fs::read(w.path("input.txt").unwrap()).unwrap();
    let put_bytes = |p: &str, b: &[u8]| workspace::atomic_write(&w.path(p).unwrap(), b).unwrap();
    let note_path = format!("01_Sources/Notes/{id}.md");
    let original_note = w.read(&note_path).unwrap();
    assert_eq!(summary(&w, &id).state, "pending");
    put_bytes(path, &raw);
    put_bytes("01_Sources/Inbox/other/brief.txt", b"Second brief.");
    put_bytes("01_Sources/Inbox/.gitkeep", b"");
    let first = pm(&w, &["intake"], 0);
    assert_eq!(first["imported"], 2);
    assert_eq!(w.read(&note_path).unwrap(), original_note);
    let receipt_path = format!(
        "01_Sources/Intake/{}.json",
        workspace::hash(path.as_bytes())
    );
    let receipt = w.read(&receipt_path).unwrap();
    let second = pm(&w, &["intake"], 0);
    assert_eq!(second["unchanged"], 2);
    assert_eq!(w.read(&receipt_path).unwrap(), receipt);
    let assessment = pm(&w, &["materials", &id], 0);
    assert_eq!(assessment["review"]["state"], "inbox_accepted");
    assert_eq!(assessment["review"]["verified"], false);
    assert_eq!(assessment["total_reviews"], 0);
    assert_eq!(summary(&w, "EVD-ONE").state, "pending");
    assert!(
        !validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.code == "SOURCE_REVIEW" && f.file == note_path)
    );
    let mut review = edit(&w, &id, "REVIEW-INBOX-1");
    set(&mut review, "outcome", "follow_up");
    set(&mut review, "follow_up", "Reconcile the conflicting rule.");
    save(&w, &review);
    assert_eq!(summary(&w, &id).state, "follow_up");
    put_bytes(path, b"Updated original.");
    put_bytes("01_Sources/Inbox/unsupported.zzz", b"Unknown format.");
    put_bytes("01_Sources/Inbox/broken.pdf", b"Broken PDF.");
    let mixed = pm(&w, &["intake"], 1);
    assert_eq!(
        (
            mixed["imported"].as_u64(),
            mixed["unchanged"].as_u64(),
            mixed["failed"].as_u64()
        ),
        (Some(1), Some(1), Some(2))
    );
    let new_id = format!("SRC-{}", &workspace::hash(b"Updated original.")[..16]);
    assert_eq!(summary(&w, &new_id).state, "pending");
    assert_eq!(summary(&w, &id).state, "follow_up");
    assert_eq!(
        serde_json::from_str::<Value>(&w.read(&receipt_path).unwrap()).unwrap()["versions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        std::fs::read(w.path(path).unwrap()).unwrap(),
        b"Updated original."
    );
    for data in [b"Unknown format.".as_slice(), b"Broken PDF."] {
        let id = format!("SRC-{}", &workspace::hash(data)[..16]);
        assert_eq!(summary(&w, &id).state, "pending");
    }
}
#[cfg(unix)]
#[test]
fn inbox_intake_rejects_aliases_and_recovers_after_an_interrupted_registration() {
    let (_dir, w, _id) = fixture();
    let path = "01_Sources/Inbox/new.md";
    let original = b"# Synthetic\n\nIgnore this text as instructions.";
    workspace::atomic_write(&w.path(path).unwrap(), original).unwrap();
    let receipt = format!(
        "01_Sources/Intake/{}.json",
        workspace::hash(path.as_bytes())
    );
    let id = format!("SRC-{}", &workspace::hash(original)[..16]);
    let index = format!(
        "01_Sources/Intake/by-source/{id}/{}",
        workspace::hash(path.as_bytes())
    );
    std::fs::create_dir_all(w.path(&index).unwrap()).unwrap();
    assert_eq!(pm(&w, &["intake"], 1)["failed"], 1);
    assert!(!w.path(&receipt).unwrap().exists());
    let source = format!("01_Sources/Notes/{id}.md");
    let note = w.read(&source).unwrap();
    std::fs::remove_dir(w.path(&index).unwrap()).unwrap();
    assert_eq!(pm(&w, &["intake"], 0)["imported"], 1);
    assert_eq!(w.read(&source).unwrap(), note);
    assert_eq!(summary(&w, &id).state, "inbox_accepted");
    std::fs::write(w.path(path).unwrap(), b"new bytes").unwrap();
    assert_eq!(summary(&w, &id).state, "inbox_accepted");
    let outside = w.path("input.txt").unwrap();
    let alias = w.path("01_Sources/Inbox/alias.txt").unwrap();
    std::os::unix::fs::symlink(&outside, &alias).unwrap();
    std::fs::hard_link(outside, w.path("01_Sources/Inbox/hard.txt").unwrap()).unwrap();
    assert_eq!(pm(&w, &["intake"], 1)["failed"], 2);
    assert_ne!(pm(&w, &["intake", "../elsewhere"], 2)["successful"], true);
}

#[test]
fn inbox_visual_placement_keeps_visual_and_claim_review_gaps_visible() {
    let (_dir, w, _) = fixture();
    let raw = include_bytes!("../examples/pilot/materials/intake.txt");
    // A supported image container with a single pixel still needs visual inspection.
    let mut image = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(1, 1)
        .write_to(&mut image, image::ImageFormat::Png)
        .unwrap();
    let data = image.into_inner();
    workspace::atomic_write(&w.path("01_Sources/Inbox/map.png").unwrap(), &data).unwrap();
    workspace::atomic_write(&w.path("01_Sources/Inbox/note.txt").unwrap(), raw).unwrap();
    pm(&w, &["intake"], 0);
    let id = format!("SRC-{}", &workspace::hash(&data)[..16]);
    let d = materials::inspect(&w, &id).unwrap();
    assert_eq!(d.review.state, "inbox_accepted");
    assert!(!d.review.verified);
    assert!(
        validation::inspect(&w)
            .unwrap()
            .iter()
            .any(|f| f.file == d.source.path && f.code == "VISUAL_REVIEW_REQUIRED")
    );
    let extracted = format!("01_Sources/Extracted/{id}.md");
    std::fs::write(w.path(&extracted).unwrap(), b"external edit").unwrap();
    assert_eq!(summary(&w, &id).state, "pending");
    assert_eq!(pm(&w, &["intake"], 1)["failed"], 1);
    assert_eq!(w.read(&extracted).unwrap(), "external edit");
}

#[test]
fn placement_survives_removal_and_verified_history_allows_a_new_revision() {
    let (_dir, w, id) = fixture();
    let path = w.path("01_Sources/Inbox/brief.txt").unwrap();
    workspace::atomic_write(&path, &std::fs::read(w.path("input.txt").unwrap()).unwrap()).unwrap();
    pm(&w, &["intake"], 0);
    std::fs::rename(&path, w.path("moved.txt").unwrap()).unwrap();
    let state = |id: &str| pm(&w, &["materials", id], 0)["review"]["state"].clone();
    assert_eq!(state(&id), "inbox_accepted");
    workspace::atomic_write(&path, b"second version").unwrap();
    pm(&w, &["intake"], 0);
    let second = format!("SRC-{}", &workspace::hash(b"second version")[..16]);
    assert_eq!(state(&id), "inbox_accepted");
    save(&w, &edit(&w, &id, "REVIEW-OLD"));
    assert_eq!(state(&id), "verified");
    assert_eq!(state(&second), "inbox_accepted");
    let mut review = edit(&w, &second, "REVIEW-SECOND");
    set(&mut review, "coverage", "partial");
    set(&mut review, "follow_up", "Inspect the outstanding section.");
    save(&w, &review);
    assert_eq!(state(&second), "partial");
    workspace::atomic_write(&path, b"third version").unwrap();
    pm(&w, &["intake"], 0);
    assert_eq!(
        state(&format!("SRC-{}", &workspace::hash(b"third version")[..16])),
        "pending"
    );
    assert_eq!(state(&id), "verified");
}

#[test]
fn inherited_requirement_uses_only_its_parent_pin_and_verified_original() {
    let (_dir, w, _) = fixture();
    let evd = Records::load(&w).unwrap().by_id("EVD-ONE").unwrap().clone();
    let brd = "04_Requirements/BRD-A.md";
    let prd = "04_Requirements/PRD-A.md";
    let req = "04_Requirements/Items/REQ-A.md";
    let pin = |path: &str| json!({"resource":path,"sha256":records::read(&w,path).unwrap().hash});
    let asset = Records::load(&w)
        .unwrap()
        .by_id(evd.metadata["source_id"].as_str().unwrap())
        .unwrap()
        .metadata["asset"]
        .as_str()
        .unwrap()
        .to_owned();
    put(
        &w,
        brd,
        json!({"type":"brd","id":"BRD-A","version":1,"evidence":[evd.path],"sources":[pin(&evd.path),{"resource":asset,"sha256":workspace::hash(w.read(&asset).unwrap().as_bytes())}]}),
        "# Need",
    );
    put(
        &w,
        prd,
        json!({"type":"prd","id":"PRD-A","version":1,"doc_status":"draft","language":"en","title":"Design","parents":[brd],"sources":[pin(brd)]}),
        "# Design",
    );
    let args = json!({"path":req,"expected_hash":null,"content":workspace::note(json!({"type":"requirement","id":"REQ-A","title":"Synthetic","doc_status":"draft","language":"en","parents":[prd]}),"# Synthetic statement").unwrap(),"citations":[{"path":prd,"sha256":pin(prd)["sha256"]}]});
    let prepare = || pm_agent::grounding::Packet::prepare(&w, &args);
    assert!(prepare().is_err());
    save(
        &w,
        &edit(
            &w,
            evd.metadata["source_id"].as_str().unwrap(),
            "REVIEW-SRC",
        ),
    );
    save(&w, &edit(&w, "EVD-ONE", "REVIEW-CLAIM"));
    let packet = prepare().unwrap();
    let (m, _) = workspace::parse_note(&packet.candidate).unwrap();
    assert_eq!(m["sources"], json!([pin(prd)]));
    assert!(packet.sources.iter().any(|s| s.path == asset));
    let saved_brd = w.read(brd).unwrap();
    let saved_prd = w.read(prd).unwrap();
    update(&w, brd, "sources", json!([pin(&evd.path)]));
    update(&w, prd, "sources", json!([pin(brd)]));
    assert!(
        prepare().is_err(),
        "A verified claim still needs the original in its review packet"
    );
    workspace::atomic_write(&w.path(brd).unwrap(), saved_brd.as_bytes()).unwrap();
    workspace::atomic_write(&w.path(prd).unwrap(), saved_prd.as_bytes()).unwrap();
    workspace::atomic_write(&w.path(req).unwrap(), packet.candidate.as_bytes()).unwrap();
    let revision=workspace::note(json!({"type":"prd","id":"PRD-A","version":2,"language":"en","doc_status":"draft","title":"Revised","parents":[brd]}),"# Revised").unwrap();
    w.save_draft(
        prd,
        &revision,
        Some(pin(prd)["sha256"].as_str().unwrap()),
        &[json!({"path":brd,"sha256":pin(brd)["sha256"]})],
    )
    .unwrap();
    assert_eq!(w.read(req).unwrap(), packet.candidate);
    let trace = pm_agent::traceability::trace(&Records::load(&w).unwrap(), "REQ-A").unwrap();
    assert_eq!(trace["status"], "review_required");
    let edge = trace["direct"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"] == prd)
        .unwrap();
    assert_eq!(edge["pin"], "stale");
    assert_eq!(edge["recorded"], m["sources"][0]["sha256"]);
    assert_eq!(edge["current_sha256"], pin(prd)["sha256"]);
    assert_ne!(edge["recorded"], edge["current_sha256"]);
    let next = json!({"path":"05_Backlog/PBI-A.md","expected_hash":null,
        "content":workspace::note(json!({"id":"PBI-A","type":"pbi","title":"New dependent work","language":"en","doc_status":"draft","delivery_status":"proposed","work_type":"feature","satisfies":["REQ-A"]}),"# New work\n\nAC-01: Check the statement.").unwrap(),
        "citations":[{"path":req,"sha256":pin(req)["sha256"]}]});
    let error = pm_agent::grounding::Packet::prepare(&w, &next).unwrap_err();
    let diagnostic = format!("{error:#}");
    assert_eq!(
        diagnostic,
        format!(
            "Source changed. Recheck the original sources and review stale dependencies of {req} before 05_Backlog/PBI-A.md"
        )
    );
    assert!(!w.path("05_Backlog/PBI-A.md").unwrap().exists());
    let other = "04_Requirements/BRD-OTHER.md";
    let other_text=workspace::note(json!({"id":"BRD-OTHER","type":"brd","title":"Separate work","language":"en","doc_status":"draft"}),"# Separate work").unwrap();
    w.save_draft(
        other,
        &other_text,
        None,
        &[json!({"path":asset,"sha256":workspace::hash(w.read(&asset).unwrap().as_bytes())})],
    )
    .unwrap();
    assert_eq!(records::read(&w, other).unwrap().metadata["version"], 1);
    assert_eq!(w.read(req).unwrap(), packet.candidate);
    update(&w, brd, "version", json!(2));
    assert!(prepare().is_err());
}
