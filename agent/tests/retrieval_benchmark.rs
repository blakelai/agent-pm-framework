//! Run explicitly with cargo test --locked --test retrieval_benchmark -- --ignored --nocapture.
use pm_agent::{retrieval, tools, workspace::Workspace};
use serde_json::{Value, json};
use std::{fs, time::Instant};

fn fixture(size: usize) -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    for folder in ["00_Governance", "04_Requirements", "90_Agent/Runs"] {
        fs::create_dir_all(dir.path().join(folder)).unwrap();
    }
    fs::write(
        dir.path().join("00_Governance/Project.md"),
        "---\ntype: project\ntitle: Benchmark\n---\n# Synthetic project\n",
    )
    .unwrap();
    for i in 1..size {
        let (folder, kind, status) = match i % 5 {
            0 => ("90_Agent/Runs", "agent_run", "draft"),
            1 => ("04_Requirements", "requirement", "retired"),
            _ => ("04_Requirements", "requirement", "draft"),
        };
        let body = match i % 3 {
            0 => "付款 duration_days must be seven.",
            1 => "付款 duration_days must be three.",
            _ => "付款 duration_days requires review.",
        };
        fs::write(dir.path().join(format!("{folder}/DOC-{i:05}.md")),
            format!("---\ntype: {kind}\nid: DOC-{i:05}\ntitle: Item {i:05}\ncontexts: [payments]\nversion: 1\ndoc_status: {status}\n---\n# Synthetic fixture\n{body}\n")).unwrap();
    }
    // Identical references at different paths keep their independent provenance.
    for i in [size - 2, size - 1] {
        fs::write(
            dir.path().join(format!("04_Requirements/DOC-{i:05}.md")),
            "---\ntype: reference\ntitle: Duplicate sample\n---\n# Identical sample\n",
        )
        .unwrap();
    }
    let pinned = dir
        .path()
        .join("00_Governance/Baselines/BASE-sample/files/DOC-00002.md");
    fs::create_dir_all(pinned.parent().unwrap()).unwrap();
    fs::copy(dir.path().join("04_Requirements/DOC-00002.md"), pinned).unwrap();
    let w = Workspace::open(dir.path()).unwrap();
    (dir, w)
}

// Frozen pre-13a search_documents algorithm. This uses the authoritative full walk
// so the control remains repeatable after the legacy tool adopts the catalog.
fn full_scan(w: &Workspace, query: &str) -> Value {
    let query = query.to_lowercase();
    Value::Array(
        w.documents()
            .unwrap()
            .iter()
            .filter(|d| {
                format!("{} {} {}", d.path, d.title, d.body)
                    .to_lowercase()
                    .contains(&query)
            })
            .take(60)
            .map(|d| json!({"path":d.path,"title":d.title,"sha256":d.hash}))
            .collect(),
    )
}

// Each task discovers one current source, then reads its exact bytes.
async fn measure(w: &Workspace, size: usize, tool: &str) -> (f64, f64) {
    let mut times = vec![];
    let mut bytes = vec![];
    for q in ["付款", "duration_days", "DOC-00002", "Item 00002"]
        .into_iter()
        .cycle()
        .take(20)
    {
        let start = Instant::now();
        let page = if tool == "full_scan" {
            full_scan(w, q)
        } else {
            tools::execute(w, tool, &json!({"query": q})).await.unwrap()
        };
        times.push(start.elapsed().as_secs_f64() * 1000.0);
        let rows = page
            .as_array()
            .or_else(|| page["documents"].as_array())
            .unwrap();
        let row = rows
            .iter()
            .find(|r| r["path"] == "04_Requirements/DOC-00002.md")
            .unwrap();
        let read = tools::execute(w, "read_document", &json!({"path":row["path"]}))
            .await
            .unwrap();
        assert_eq!(row["sha256"], read["sha256"]);
        bytes.push(
            [&page, &read]
                .into_iter()
                .map(|v: &Value| serde_json::to_vec(v).unwrap().len())
                .sum::<usize>(),
        );
    }
    times.sort_by(f64::total_cmp);
    bytes.sort();
    println!(
        "size={size} tool={tool} warm_p95_ms={:.2} median_task_bytes={:.1} calls_per_task=2",
        times[18],
        (bytes[9] + bytes[10]) as f64 / 2.0
    );
    (times[18], (bytes[9] + bytes[10]) as f64 / 2.0)
}

#[tokio::test]
#[ignore = "large synthetic retrieval benchmark"]
async fn measure_retrieval() {
    for size in [1000, 10000, 50000] {
        let (_dir, w) = fixture(size);
        let before = measure(&w, size, "full_scan").await;
        let start = Instant::now();
        let (snapshot, files_read) = retrieval::refresh(&w, false).unwrap();
        println!(
            "size={size} cold_ms={:.2} stats={}",
            start.elapsed().as_secs_f64() * 1000.,
            snapshot.stats(&w, files_read).unwrap()
        );
        assert_eq!(files_read, size);
        let after = measure(&w, size, "query_documents_v2").await;
        assert_eq!(retrieval::refresh(&w, false).unwrap().1, 0);
        let path = w.path("04_Requirements/DOC-00002.md").unwrap();
        let original = fs::read_to_string(&path).unwrap();
        let expected = pm_agent::workspace::hash(original.as_bytes());
        let updated = original + "changed";
        fs::write(path, updated).unwrap();
        let start = Instant::now();
        let (_, reads) = retrieval::refresh(&w, false).unwrap();
        println!(
            "size={size} incremental_ms={:.2} changed_files_read={reads}",
            start.elapsed().as_secs_f64() * 1000.
        );
        assert_eq!(reads, 1);
        let pinned = tools::execute(&w,"read_document",&json!({"path":"00_Governance/Baselines/BASE-sample/files/DOC-00002.md","expected_sha256":expected})).await.unwrap();
        assert_eq!(pinned["sha256"], expected);
        if size == 10000 {
            assert!(
                after.0 <= 0.5 * before.0 && after.1 <= 0.7 * before.1,
                "10k acceptance target missed"
            );
        }
    }
}

#[tokio::test]
#[ignore = "large synthetic consolidation benchmark"]
async fn measure_reviewed_consolidation() {
    use pm_agent::{
        consolidation::{self, Listing, Selection},
        workspace::WorkspaceLock,
    };
    for size in [1000, 10000, 50000] {
        let (_dir, w) = fixture(size - 1);
        fs::write(w.path("00_Governance/Settings.md").unwrap(),
            "---\ntype: settings\ntitle: Settings\nagent_language: en\ndocument_language: en\n---\n# Settings\n").unwrap();
        let (snapshot, count) = retrieval::refresh(&w, false).unwrap();
        assert_eq!(count, size);
        drop(snapshot);
        let start = Instant::now();
        let list = consolidation::list(&w, &Listing::default()).unwrap();
        let discovery = start.elapsed();
        let group = list["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["kind"] == "identical")
            .unwrap();
        let selection = Selection {
            candidate: group["candidate"].as_str().unwrap().into(),
            canonical: group["sample_paths"][0].as_str().unwrap().into(),
            reviewer: "Benchmark operator".into(),
            summary: None,
        };
        let start = Instant::now();
        let plan = consolidation::preview(&w, &selection).unwrap();
        let preview_time = start.elapsed();
        let lock = WorkspaceLock::acquire(&w).unwrap();
        consolidation::apply(&w, &lock, &selection, &plan.review_sha256).unwrap();
        let query = json!({"query":"Duplicate sample"});
        let current = tools::execute(&w, "query_documents_v2", &query)
            .await
            .unwrap();
        assert_eq!(current["total"], 1);
        assert_eq!(current["documents"][0]["review_state"], "current");
        assert_eq!(
            tools::execute(
                &w,
                "query_documents_v2",
                &json!({"query":"Duplicate sample","scope":"history"})
            )
            .await
            .unwrap()["total"],
            3
        );
        let pinned = "00_Governance/Baselines/BASE-sample/files/DOC-00002.md";
        let digest =
            pm_agent::workspace::hash(w.read("04_Requirements/DOC-00002.md").unwrap().as_bytes());
        tools::execute(
            &w,
            "read_document",
            &json!({"path":pinned,"expected_sha256":digest}),
        )
        .await
        .unwrap();
        fs::write(
            w.path(&selection.canonical).unwrap(),
            w.read(&selection.canonical).unwrap() + "changed",
        )
        .unwrap();
        assert_eq!(
            tools::execute(&w, "query_documents_v2", &query)
                .await
                .unwrap()["total"],
            2
        );
        println!(
            "size={size} candidate_discovery_ms={:.2} selected_preview_ms={:.2} current=1 history=3 after_edit=2",
            discovery.as_secs_f64() * 1000.,
            preview_time.as_secs_f64() * 1000.
        );
    }
}
