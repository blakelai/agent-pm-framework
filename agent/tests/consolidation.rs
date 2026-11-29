use pm_agent::{
    consolidation::{self, Listing, Selection},
    retrieval, tools,
    workspace::{Workspace, WorkspaceLock, hash, note},
};
use serde_json::{Value, json};
use std::fs;

const A: &str = "04_Requirements/A.md";
const B: &str = "04_Requirements/B.md";
const C: &str = "04_Requirements/C.md";

fn put(w: &Workspace, p: &str, m: Value, text: &str) -> String {
    let bytes = note(m, text).unwrap();
    let path = w.path(p).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, &bytes).unwrap();
    hash(bytes.as_bytes())
}
fn fixture() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().to_owned());
    put(
        &w,
        "00_Governance/Project.md",
        json!({"type":"project","title":"Pilot"}),
        "# Pilot",
    );
    put(
        &w,
        "00_Governance/Settings.md",
        json!({"type":"settings","title":"Settings","document_language":"zh-TW","agent_language":"en"}),
        "# Settings",
    );
    (dir, w)
}
fn meta(title: &str) -> Value {
    json!({"type":"reference","title":title,"contexts":["payments"],"version":1})
}
fn candidate(w: &Workspace, kind: &str, canonical: &str) -> Selection {
    let report = consolidation::list(w, &Listing::default()).unwrap();
    let c = report["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == kind)
        .unwrap();
    Selection {
        candidate: c["candidate"].as_str().unwrap().into(),
        canonical: canonical.into(),
        reviewer: "Fixture reviewer".into(),
        summary: None,
    }
}
fn page(w: &Workspace, args: Value) -> Value {
    retrieval::search(w, &serde_json::from_value(args).unwrap()).unwrap()
}

#[test]
fn reviewed_duplicates_keep_links_hashes_and_history_then_reopen_after_an_edit() {
    let (_dir, w) = fixture();
    let sha = put(
        &w,
        A,
        meta("付款"),
        "# 付款\n\nThe 付款 rule requires a receipt.",
    );
    put(
        &w,
        B,
        meta("付款"),
        "# 付款\n\nThe 付款 rule requires a receipt.",
    );
    let pinned = "00_Governance/Baselines/BASE/files/A.md";
    put(
        &w,
        pinned,
        meta("付款"),
        "# 付款\n\nThe 付款 rule requires a receipt.",
    );
    let selection = candidate(&w, "identical", A);
    let old = consolidation::preview(&w, &selection).unwrap();
    assert!(!w.root.join(".pm-agent").exists());
    let p = "05_Backlog/PBI.md";
    put(
        &w,
        p,
        json!({"type":"pbi","title":"Card","sources":[{"resource":B,"sha256":sha}]}),
        "# Card\n\n[First](../04_Requirements/A.md) and [[B|second]].",
    );
    let lock = WorkspaceLock::acquire(&w).unwrap();
    assert!(consolidation::apply(&w, &lock, &selection, &old.review_sha256).is_err());
    let review = consolidation::preview(&w, &selection).unwrap();
    assert_eq!(review.plan["inbound_links"][0]["targets"], json!([A, B]));
    assert!(review.plan["draft"].as_str().unwrap().contains("來源"));
    let applied = consolidation::apply(&w, &lock, &selection, &review.review_sha256).unwrap();
    let path = applied["path"].as_str().unwrap();
    assert_eq!(
        consolidation::apply(&w, &lock, &selection, &review.review_sha256).unwrap()["status"],
        "already_applied"
    );
    let broad = page(&w, json!({"query":"付款"}));
    assert_eq!(broad["total"], 1);
    assert_eq!(broad["documents"][0]["path"], path);
    assert_eq!(broad["documents"][0]["review_state"], "current");
    assert_eq!(page(&w, json!({"query":B}))["documents"][0]["path"], B);
    assert_eq!(
        page(&w, json!({"query":"付款","type":"reference"}))["total"],
        2
    );
    assert_eq!(
        page(&w, json!({"query":"付款","scope":"history"}))["total"],
        3
    );
    for p in [A, B, pinned] {
        assert_eq!(hash(w.read(p).unwrap().as_bytes()), sha);
    }
    put(&w, B, meta("付款"), "# 付款\n\nA different rule.");
    assert_eq!(page(&w, json!({"query":"付款"}))["total"], 2);
    assert_eq!(
        page(&w, json!({"query":path}))["documents"][0]["review_state"],
        "stale"
    );
    assert_eq!(hash(w.read(pinned).unwrap().as_bytes()), sha);
}

#[tokio::test]
async fn overlaps_are_scoped_and_disagreement_survives_review() {
    let (_dir, w) = fixture();
    put(
        &w,
        A,
        meta("付款覆核"),
        "# 付款覆核\n\nThe first payment requires review within 3 days.",
    );
    put(
        &w,
        B,
        meta("付款覆核"),
        "# 付款覆核\n\nThe first payment requires review within 7 days.",
    );
    put(
        &w,
        C,
        json!({"type":"reference","title":"付款覆核","context":"delivery"}),
        "# 付款覆核\n\nReview in 9 days.",
    );
    let report = tools::execute(
        &w,
        "list_consolidation_candidates",
        &json!({"context":"payments","limit":1}),
    )
    .await
    .unwrap();
    assert_eq!(report["total"], 1);
    assert_eq!(report["candidates"][0]["source_count"], 2);
    let mut selection = candidate(&w, "overlap", A);
    let preview = consolidation::preview(&w, &selection).unwrap();
    let text = preview.plan["draft"].as_str().unwrap();
    assert!(text.contains("3 days") && text.contains("7 days") && text.contains("待釐清"));
    let lock = WorkspaceLock::acquire(&w).unwrap();
    selection.summary = Some("Reviewed excerpts with an unresolved interval.".into());
    assert!(consolidation::apply(&w, &lock, &selection, &preview.review_sha256).is_err());
    let preview = consolidation::preview(&w, &selection).unwrap();
    consolidation::apply(&w, &lock, &selection, &preview.review_sha256).unwrap();
    assert_eq!(
        page(&w, json!({"context":"payments","query":"付款覆核"}))["total"],
        3
    );
    assert_eq!(
        page(&w, json!({"context":"delivery","query":"付款覆核"}))["total"],
        1
    );
}

#[test]
fn only_an_unambiguous_successor_can_represent_history() {
    let (_dir, w) = fixture();
    put(
        &w,
        A,
        json!({"type":"requirement","id":"REQ-V1","title":"Threshold","doc_status":"retired","version":1}),
        "# Threshold\nPrior rule.",
    );
    let successor = json!({"type":"requirement","id":"REQ-V2","title":"Threshold","version":2,"supersedes":"REQ-V1"});
    put(&w, B, successor.clone(), "# Threshold\nCurrent rule.");
    let lock = WorkspaceLock::acquire(&w).unwrap();
    let wrong = candidate(&w, "supersession", A);
    let basis = consolidation::preview(&w, &wrong).unwrap();
    assert!(consolidation::apply(&w, &lock, &wrong, &basis.review_sha256).is_err());
    let choice = candidate(&w, "supersession", B);
    let basis = consolidation::preview(&w, &choice).unwrap();
    let path = consolidation::apply(&w, &lock, &choice, &basis.review_sha256).unwrap()["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(page(&w, json!({"query":"Threshold"}))["total"], 1);
    put(
        &w,
        C,
        json!({"type":"requirement","id":"REQ-V3","supersedes":"REQ-V1","title":"Threshold"}),
        "# Threshold\nDifferent successor.",
    );
    assert_eq!(
        page(&w, json!({"query":path}))["documents"][0]["review_state"],
        "stale"
    );
    let conflicted = candidate(&w, "supersession", C);
    let review = consolidation::preview(&w, &conflicted).unwrap();
    assert!(
        review.blocked.is_some()
            && consolidation::apply(&w, &lock, &conflicted, &review.review_sha256).is_err()
    );
    fs::remove_file(w.path(C).unwrap()).unwrap();
    fs::write(
        w.path(&path).unwrap(),
        w.read(&path)
            .unwrap()
            .replace("Current rule.", "Edited rule."),
    )
    .unwrap();
    assert_eq!(
        page(&w, json!({"query":path}))["documents"][0]["review_state"],
        "stale"
    );
    assert_eq!(
        page(&w, json!({"query":"Threshold"}))["documents"][0]["path"],
        B
    );
}

#[test]
fn a_larger_duplicate_group_can_replace_its_prior_review_without_moving_notes() {
    let (_dir, w) = fixture();
    let lock = WorkspaceLock::acquire(&w).unwrap();
    for p in [A, B] {
        put(&w, p, meta("Receipt"), "# Receipt");
    }
    let first = candidate(&w, "identical", A);
    let old = consolidation::preview(&w, &first).unwrap();
    let old_path =
        consolidation::apply(&w, &lock, &first, &old.review_sha256).unwrap()["path"].clone();
    put(&w, C, meta("Receipt"), "# Receipt");
    let second = candidate(&w, "identical", C);
    let new = consolidation::preview(&w, &second).unwrap();
    assert_eq!(new.plan["replaces"], json!([old_path]));
    consolidation::apply(&w, &lock, &second, &new.review_sha256).unwrap();
    assert_eq!(page(&w, json!({"query":"Receipt"}))["total"], 1);
    assert_eq!(
        page(&w, json!({"query":old_path}))["documents"][0]["review_state"],
        "replaced"
    );
    assert_eq!(
        consolidation::apply(&w, &lock, &second, &new.review_sha256).unwrap()["status"],
        "already_applied"
    );
}

#[tokio::test]
async fn explicit_many_to_one_replacement_and_baseline_pins_survive_a_review() {
    let (_dir, w) = fixture();
    for (path, id) in [(A, "REQ-A"), (B, "REQ-B")] {
        put(
            &w,
            path,
            json!({"type":"requirement","id":id,"doc_status":"retired","version":1}),
            "# Legacy\nSuperseded concept",
        );
    }
    put(
        &w,
        C,
        json!({"type":"requirement","id":"REQ-C","version":2,"supersedes":["REQ-A","REQ-B"]}),
        "# Current\nNew rule",
    );
    let pinned = "00_Governance/Baselines/BASE/files/REQ-A.md";
    let orig = w.read(A).unwrap();
    let path = w.path(pinned).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, &orig).unwrap();
    let manifest = "00_Governance/Baselines/BASE/manifest.json";
    let mut entry = json!({"id":"BASE","schema_version":2,"documents":{"REQ-A":{"path":A,"version":1,"file_sha256":hash(orig.as_bytes()),"snapshot":"files/REQ-A.md"}}});
    fs::write(w.path(manifest).unwrap(), entry.to_string()).unwrap();
    let select = candidate(&w, "supersession", C);
    let old = consolidation::preview(&w, &select).unwrap();
    assert_eq!(old.plan["sources"].as_array().unwrap().len(), 3);
    assert_eq!(
        old.plan["baseline_references"][0]["entries"][0]["entry"]["version"],
        1
    );
    entry["created_at"] = json!("2026-11-28");
    fs::write(w.path(manifest).unwrap(), entry.to_string()).unwrap();
    let lock = WorkspaceLock::acquire(&w).unwrap();
    assert!(consolidation::apply(&w, &lock, &select, &old.review_sha256).is_err());
    let review = consolidation::preview(&w, &select).unwrap();
    let result = consolidation::apply(&w, &lock, &select, &review.review_sha256).unwrap();
    assert_eq!(
        page(&w, json!({"query":"Superseded concept"}))["documents"][0]["path"],
        result["path"]
    );
    fs::remove_file(w.path(A).unwrap()).unwrap();
    let read = tools::execute(&w, "read_document", &json!({"path":result["path"]}))
        .await
        .unwrap();
    assert_eq!(read["review_state"], "stale");
    assert_eq!(w.read(pinned).unwrap(), orig);
}

#[test]
fn age_does_not_select_a_successor_and_numeric_conflicts_are_visible() {
    let (_dir, w) = fixture();
    put(
        &w,
        A,
        json!({"type":"reference","context":"x","title":"First","duration_days":3}),
        "# First\n設備採購流程的審查時間需要 3 個工作天。",
    );
    put(
        &w,
        B,
        json!({"type":"reference","context":"x","title":"Second","duration_days":7}),
        "# Second\n設備採購流程的審查時間需要 7 個工作天。",
    );
    put(
        &w,
        C,
        json!({"type":"reference","doc_status":"retired","date":"2001-01-01"}),
        "# Old",
    );
    let overlap = candidate(&w, "overlap", A);
    let rev = consolidation::preview(&w, &overlap).unwrap();
    assert!(
        rev.plan["draft"]
            .as_str()
            .unwrap()
            .contains("duration_days")
    );
    let retired = candidate(&w, "retired", C);
    let review = consolidation::preview(&w, &retired).unwrap();
    assert!(review.blocked.is_some());
    let lock = WorkspaceLock::acquire(&w).unwrap();
    assert!(consolidation::apply(&w, &lock, &retired, &review.review_sha256).is_err());
}

#[test]
fn preview_distinguishes_ambiguous_wiki_names_from_relative_links_and_examples() {
    let (_dir, w) = fixture();
    for p in [A, B] {
        put(
            &w,
            p,
            meta("Receipt"),
            "# Receipt\n\nSee [routing guide](./Guide.md) for details.",
        );
    }
    put(&w, "02_Domain/A.md", meta("Domain notes"), "# Other A");
    put(
        &w,
        "05_Backlog/Reader.md",
        meta("Reader"),
        "# Reader\n\n[[A]] and [B](../04_Requirements/B.md)",
    );
    put(
        &w,
        "05_Backlog/Example.md",
        meta("Example"),
        "# Example\n\n```md\n[[A]]\n```",
    );
    let selection = candidate(&w, "identical", A);
    let review = consolidation::preview(&w, &selection).unwrap();
    let incoming = review.plan["inbound_links"].as_array().unwrap();
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0]["ambiguous_references"], json!(["A"]));
    assert_eq!(incoming[0]["targets"], json!([A, B]));
    let draft = review.plan["draft"].as_str().unwrap();
    assert!(draft.contains("routing guide") && !draft.contains("./Guide.md"));
}
