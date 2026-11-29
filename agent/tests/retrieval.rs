use pm_agent::{
    retrieval, tools,
    workspace::{Workspace, hash, note},
};
use serde_json::{Value, json};
use std::fs;

fn put(w: &Workspace, path: &str, meta: Value, body: &str) -> String {
    let text = note(meta, body).unwrap();
    let path = w.path(path).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, &text).unwrap();
    hash(text.as_bytes())
}

async fn page(w: &Workspace, args: Value) -> Value {
    tools::execute(w, "query_documents_v2", &args)
        .await
        .unwrap()
}

#[tokio::test]
async fn scoped_pages_rank_exact_ids_and_titles_and_keep_legacy_results() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().into());
    for (path, meta) in [
        (
            "04_Requirements/A.md",
            json!({"type":"requirement","id":"REQ-A","title":"Other","context":"billing"}),
        ),
        (
            "04_Requirements/B.md",
            json!({"type":"requirement","id":"REQ-B","title":"付款","contexts":["billing","service"]}),
        ),
        (
            "04_Requirements/C.md",
            json!({"type":"requirement","id":"付款","title":"ID match","contexts":["billing"]}),
        ),
        (
            "04_Requirements/old.md",
            json!({"type":"requirement","id":"REQ-OLD","doc_status":"retired","version":2}),
        ),
        (
            "04_Requirements/deprecated.md",
            json!({"type":"reference","status":"deprecated"}),
        ),
        (
            "02_Domain/summary.md",
            json!({"type":"topic_summary","reviewed_by":"Fixture","reviewed_at":"2026-11-01T12:00:00Z"}),
        ),
        (
            "02_Domain/unreviewed.md",
            json!({"type":"topic_summary","doc_status":"draft"}),
        ),
        (
            "90_Agent/Runs/RUN-1.md",
            json!({"type":"agent_run","id":"RUN-1"}),
        ),
    ] {
        put(&w, path, meta, "# 付款 due in duration_days");
    }
    let first = page(
        &w,
        json!({"query":"付款","context":"billing","type":"requirement","limit":2}),
    )
    .await;
    assert_eq!(first["total"], 3);
    assert_eq!(first["documents"][0]["id"], "付款");
    assert_eq!(first["documents"][1]["id"], "REQ-B");
    assert_eq!(first["next_offset"], 2);
    let last = page(
        &w,
        json!({"query":"付款","context":"billing","type":"requirement","offset":2}),
    )
    .await;
    assert_eq!(last["documents"][0]["id"], "REQ-A");
    assert!(last["next_offset"].is_null());
    assert_eq!(page(&w, json!({"query":"duration_days"})).await["total"], 4);
    assert_eq!(
        page(&w, json!({"query":"duration_days","scope":"history"})).await["total"],
        8
    );
    assert_eq!(
        page(&w, json!({"scope":"runs"})).await["documents"][0]["id"],
        "RUN-1"
    );
    assert_eq!(
        page(&w, json!({"query":"REQ-OLD"})).await["documents"][0]["version"],
        2
    );
    assert_eq!(page(&w, json!({"query":"run-1"})).await["total"], 1);
    assert!(
        tools::execute(&w, "query_documents_v2", &json!({"limit":101}))
            .await
            .is_err()
    );
    let old = tools::execute(&w, "search_documents", &json!({"query":"duration_days"}))
        .await
        .unwrap();
    assert_eq!(old.as_array().unwrap().len(), 8);
    assert!(old[0].get("id").is_none());
    let list = tools::execute(&w, "list_documents", &json!({}))
        .await
        .unwrap();
    assert_eq!(list.as_array().unwrap().len(), 8);
    assert!(list[0].get("sha256").is_none());
}

#[tokio::test]
async fn updates_are_atomic_across_workspace_clones_and_pinned_bytes_survive() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::at(dir.path().into());
    let reader = w.clone();
    let path = "04_Requirements/A.md";
    let snapshot_path = "00_Governance/Baselines/BASE-1/files/REQ-A.md";
    let m = json!({"id":"REQ-A","type":"requirement","title":"Fixture"});
    let original = put(&w, path, m.clone(), "# Old");
    put(&w, snapshot_path, m.clone(), "# Old");
    let (prior, reads) = retrieval::refresh(&w, false).unwrap();
    assert_eq!(reads, 1);
    #[cfg(unix)]
    assert_eq!(retrieval::refresh(&reader, false).unwrap().1, 0);
    let edited = put(&w, path, m.clone(), "# New");
    assert_eq!(retrieval::refresh(&reader, false).unwrap().1, 1);
    assert_eq!(prior.iter().next().unwrap().hash, original);
    assert_eq!(
        page(&w, json!({"query":"New"})).await["documents"][0]["sha256"],
        edited
    );
    for (source, success) in [(path, false), (snapshot_path, true)] {
        let pinned = tools::execute(
            &reader,
            "read_document",
            &json!({"path":source,"expected_sha256":original}),
        )
        .await;
        assert_eq!(pinned.is_ok(), success);
    }
    let bad = w.path("04_Requirements/bad.md").unwrap();
    fs::write(&bad, "invalid").unwrap();
    put(&w, path, m, "# Latest");
    assert!(
        tools::execute(&reader, "query_documents_v2", &json!({}))
            .await
            .is_err()
    );
    fs::remove_file(bad).unwrap();
    fs::rename(
        w.path(path).unwrap(),
        w.path("04_Requirements/B.md").unwrap(),
    )
    .unwrap();
    let found = page(&reader, json!({"query":"Latest"})).await;
    assert_eq!(found["documents"][0]["path"], "04_Requirements/B.md");
    let (rebuilt, count) = retrieval::refresh(&w, true).unwrap();
    assert_eq!(count, 1);
    assert_eq!(rebuilt.stats(&w, count).unwrap()["document_count"], 1);
    fs::remove_file(w.path("04_Requirements/B.md").unwrap()).unwrap();
    assert_eq!(page(&reader, json!({})).await["total"], 0);
}
