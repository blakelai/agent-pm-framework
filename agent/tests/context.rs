use pm_agent::{
    baselines, evaluation,
    records::Records,
    tools,
    workspace::{Workspace, hash, note},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path, process::Command};

fn put(w: &Workspace, path: &str, meta: Value, body: &str) {
    let dest = w.path(path).unwrap();
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(dest, note(meta, body).unwrap()).unwrap();
}

fn inventory(w: &Workspace) -> BTreeMap<String, String> {
    walkdir::WalkDir::new(&w.root)
        .into_iter()
        .map(|e| {
            let e = e.unwrap();
            let relative = e
                .path()
                .strip_prefix(&w.root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let digest = if e.file_type().is_dir() {
                "/".into()
            } else {
                hash(&fs::read(e.path()).unwrap())
            };
            (relative, digest)
        })
        .collect()
}

fn cli(w: &Workspace, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .arg("context")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

async fn query(w: &Workspace, args: Value) -> Value {
    tools::execute(w, "query_context", &args).await.unwrap()
}

#[tokio::test]
async fn shared_requirement_passages_retain_each_relation_and_are_read_only() {
    let temp = tempfile::tempdir().unwrap();
    let w = Workspace::at(temp.path().into());
    put(
        &w,
        "00_Governance/Project.md",
        json!({"type":"project","id":"PROJECT-TEST"}),
        "# Synthetic",
    );
    let asset = "01_Sources/Assets/fixture.txt";
    let interview = "Synthetic interview\n保存整數新臺幣。\nOther terms.\n";
    fs::create_dir_all(w.path("01_Sources/Assets").unwrap()).unwrap();
    fs::write(w.path(asset).unwrap(), interview).unwrap();
    let sha = hash(interview.as_bytes());
    put(
        &w,
        "01_Sources/Notes/SRC-1.md",
        json!({"type":"source","id":"SRC-1","asset":asset,"sha256":sha,"extraction_status":"text_extracted"}),
        "# Interview",
    );
    for id in ["EVD-A", "EVD-B"] {
        put(
            &w,
            &format!("01_Sources/Evidence/{id}.md"),
            json!({"type":"evidence","id":id,"source_id":"SRC-1","source_sha256":sha,"locator":"L2","assertion_type":"reported_need"}),
            "# Interview evidence",
        );
    }
    let prd = "04_Requirements/PRD/PRD-A.md";
    let req = "04_Requirements/Items/REQ-A.md";
    put(
        &w,
        prd,
        json!({"type":"prd","id":"PRD-A","evidence":["EVD-B"]}),
        "# Intake PRD",
    );
    put(
        &w,
        req,
        json!({"type":"requirement","id":"REQ-A","parents":["PRD-A"],"evidence":["EVD-A","NO-SUCH-ID"],"contexts":["intake"]}),
        "# 設備請購\n金額欄位",
    );
    put(
        &w,
        "02_Domain/intake/CONTEXT.md",
        json!({"type":"glossary","id":"LANG-INTAKE","context":"intake"}),
        "# Intake terms",
    );
    let before = inventory(&w);
    let result = query(&w, json!({"query":"REQ-A","context":"intake"})).await;
    assert_eq!(result, cli(&w, &["REQ-A", "--context", "intake"]));
    assert_eq!(result["documents"][0]["match_basis"], "exact_id");
    let rows = result["documents"].as_array().unwrap();
    let a = rows.iter().find(|d| d["id"] == "EVD-A").unwrap();
    let b = rows.iter().find(|d| d["id"] == "EVD-B").unwrap();
    assert_eq!(a["source"]["excerpt"]["text"], "保存整數新臺幣。");
    assert_eq!(
        a["source"]["excerpt"]["passage_id"],
        b["source"]["excerpt"]["text_ref"]
    );
    assert!(b["source"]["excerpt"].get("text").is_none());
    assert!(
        result["relations"]
            .as_array()
            .unwrap()
            .contains(&json!({"from":req,"to":prd,"field":"parents"}))
    );
    assert!(rows.iter().any(|d| d["id"] == "LANG-INTAKE"));
    assert!(result["gaps"].to_string().contains("NO-SUCH-ID"));
    let raw = query(&w, json!({"query":"整數新臺幣"})).await;
    assert!(
        raw["documents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["type"] == "material_original" && r["sha256"] == sha)
    );
    let expanded = query(
        &w,
        json!({"query":asset,"expect_sha256":sha,"start_line":2}),
    )
    .await;
    assert_eq!(
        expanded,
        cli(&w, &[asset, "--expect-sha256", &sha, "--start-line", "2"])
    );
    assert_eq!(
        expanded["documents"][0]["excerpt"]["text"],
        "保存整數新臺幣。\nOther terms."
    );
    assert_eq!(before, inventory(&w));
    fs::write(w.path(asset).unwrap(), "Changed").unwrap();
    assert!(
        tools::execute(
            &w,
            "query_context",
            &json!({"query":asset,"expect_sha256":sha})
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn linked_root_document_reopens_at_its_returned_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let w = Workspace::at(tmp.path().into());
    let path = "README.md";
    let guide = json!({"type":"Reference","title":"Guide"});
    put(&w, path, guide.clone(), "# Guide\nShared policy.");
    put(
        &w,
        "04_Requirements/Items/REQ-GUIDE.md",
        json!({"type":"requirement","id":"REQ-GUIDE","sources":[{"resource":path}]}),
        "# Requirement",
    );
    let lookup = query(&w, json!({"query":"REQ-GUIDE"})).await;
    let linked = lookup["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["path"] == path)
        .unwrap();
    let args = json!({"query":path,"expect_sha256":linked["sha256"],"start_line":linked["excerpt"]["start"]});
    let reopened = query(&w, args.clone()).await;
    assert_eq!(reopened["documents"][0]["line_basis"], "body");
    assert_eq!(
        reopened["documents"][0]["excerpt"]["text"],
        linked["excerpt"]["text"]
    );
    put(&w, path, guide, "# Guide\nUpdated policy.");
    assert!(
        tools::execute(&w, "query_context", &args)
            .await
            .unwrap_err()
            .to_string()
            .contains("expected hash")
    );
}

#[tokio::test]
async fn code_search_uses_only_requested_captures_and_reopens_historical_bytes() {
    let fw = Workspace::open(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let root = evaluation::prepare(&fw, "wiki-code-conflict", tmp.path(), "en")
        .await
        .unwrap();
    let w = Workspace::open(&root.join("vault")).unwrap();
    fs::rename(root.join("repository"), root.join("offline")).unwrap();
    let before = inventory(&w);
    let q = "allowed_duration";
    let docs = query(&w, json!({"query":q})).await;
    assert!(
        docs["documents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["type"] != "captured_code")
    );
    let result = query(&w, json!({"query":q,"include_code":true,"repo":"EVAL"})).await;
    assert_eq!(result, cli(&w, &[q, "--include-code", "--repo", "EVAL"]));
    let code = result["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["type"] == "captured_code")
        .unwrap();
    assert!(code["excerpt"]["text"].as_str().unwrap().contains(q));
    assert_eq!(code["excerpt"]["start"], 2);
    assert_eq!(code["match_basis"], "literal_text");
    let reopened = query(
        &w,
        json!({"query":code["path"],"expect_sha256":code["sha256"],"start_line":2}),
    )
    .await;
    assert_eq!(reopened["documents"][0]["snapshot_id"], code["snapshot_id"]);
    let exact = query(&w, json!({"query":"REPO-EVAL"})).await;
    assert!(exact["repositories"][0]["searched_document_snapshot"].is_null());
    let scoped = query(&w, json!({"query":"REPO-EVAL","repo":"EVAL"})).await;
    assert_eq!(
        scoped["repositories"][0]["searched_document_snapshot"],
        code["snapshot_id"]
    );
    assert!(result["repositories"][0]["searched_document_snapshot"].is_null());
    assert_eq!(before, inventory(&w));
}

#[tokio::test]
async fn pinned_execution_reference_survives_an_active_requirement_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let w = Workspace::at(tmp.path().into());
    let path = "04_Requirements/Items/REQ-PIN.md";
    let meta =
        json!({"type":"requirement","id":"REQ-PIN","title":"Request","version":1,"language":"en"});
    put(&w, path, meta.clone(), "# Original amount rule");
    baselines::capture(&Records::load(&w).unwrap(), "BASE-1", &["REQ-PIN".into()]).unwrap();
    put(&w, path, meta, "# Changed amount rule");
    put(
        &w,
        "05_Backlog/PBI-1.md",
        json!({"type":"pbi","id":"PBI-1","satisfies":["REQ-PIN"],"baseline_id":"BASE-1"}),
        "# Work",
    );
    let result = query(&w, json!({"query":"PBI-1"})).await;
    let pinned = result["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "REQ-PIN")
        .unwrap();
    assert_eq!(pinned["baseline_id"], "BASE-1");
    assert_eq!(pinned["excerpt"]["text"], "# Original amount rule");
    let expanded = query(
        &w,
        json!({"query":pinned["path"],"expect_sha256":pinned["sha256"]}),
    )
    .await;
    assert_eq!(
        expanded["documents"][0]["excerpt"]["text"],
        pinned["excerpt"]["text"]
    );
}

#[tokio::test]
async fn long_unicode_passages_resume_at_the_next_character() {
    let tmp = tempfile::tempdir().unwrap();
    let w = Workspace::at(tmp.path().into());
    let path = "04_Requirements/Items/REQ-LONG.md";
    let line = format!("{}symbol_here{}", "資".repeat(2000), "料".repeat(2400));
    put(
        &w,
        path,
        json!({"type":"requirement","id":"REQ-LONG"}),
        &format!("# Title\n{line}\nEnd"),
    );
    let result = query(&w, json!({"query":"symbol_here"})).await;
    let row = &result["documents"][0];
    let excerpt = &row["excerpt"];
    assert!(excerpt["text"].as_str().unwrap().contains("symbol_here"));
    let mut args = excerpt["next"].clone();
    args["query"] = json!(path);
    args["expect_sha256"] = row["sha256"].clone();
    let expanded = query(&w, args).await;
    let suffix = format!(
        "{}{}",
        excerpt["text"].as_str().unwrap(),
        expanded["documents"][0]["excerpt"]["text"]
            .as_str()
            .unwrap()
    );
    let original: String = line
        .chars()
        .skip(excerpt["column"].as_u64().unwrap() as usize - 1)
        .collect();
    assert_eq!(suffix, format!("{original}\nEnd"));
}

#[tokio::test]
async fn page_locators_keep_review_status_and_separate_original_and_extraction_pins() {
    let tmp = tempfile::tempdir().unwrap();
    let w = Workspace::at(tmp.path().into());
    let original = b"%PDF synthetic placeholder";
    let asset = "01_Sources/Assets/synthetic.pdf";
    let path = "01_Sources/Extracted/SRC-PDF.md";
    for dir in ["01_Sources/Assets", "01_Sources/Extracted"] {
        fs::create_dir_all(w.path(dir).unwrap()).unwrap();
    }
    fs::write(w.path(asset).unwrap(), original).unwrap();
    let extraction = "# Extraction\n\n## page-1\n\nfirst page\n\n## page-2\n\nsecond page\n";
    fs::write(w.path(path).unwrap(), extraction).unwrap();
    put(
        &w,
        "01_Sources/Notes/SRC-PDF.md",
        json!({"id":"SRC-PDF","type":"source","asset":asset,"sha256":hash(original),"review_status":"pending","extraction_status":"visual_review_required"}),
        "# Source",
    );
    put(
        &w,
        "01_Sources/Evidence/EVD-PAGE.md",
        json!({"id":"EVD-PAGE","type":"evidence","source_id":"SRC-PDF","source_sha256":hash(original),"locator":"page-2"}),
        "# Passage",
    );
    let result = query(&w, json!({"query":"EVD-PAGE"})).await;
    let src = &result["documents"][0]["source"];
    assert_eq!(src["state"], "located_in_extraction");
    assert_eq!(src["path"], path);
    assert_eq!(src["excerpt"]["start"], 9);
    assert_eq!(src["excerpt"]["text"], "second page");
    assert_eq!(src["original_sha256"], hash(original));
    let text = query(
        &w,
        json!({"query":path,"expect_sha256":src["sha256"],"start_line":9}),
    )
    .await;
    assert_eq!(text["documents"][0]["excerpt"]["text"], "second page");
    assert_eq!(src["extraction_status"], "visual_review_required");
    assert_eq!(src["review_status"], "pending");
    assert_eq!(text["documents"][0]["review_status"], "pending");
}

#[tokio::test]
async fn a_direct_raw_citation_can_be_expanded_only_at_its_recorded_version() {
    let tmp = tempfile::tempdir().unwrap();
    let w = Workspace::at(tmp.path().into());
    let path = "01_Sources/Assets/legacy.txt";
    fs::create_dir_all(w.path("01_Sources/Assets").unwrap()).unwrap();
    fs::write(w.path(path).unwrap(), "Original passage").unwrap();
    let args = json!({"query":path,"expect_sha256":hash(b"Original passage")});
    assert!(tools::execute(&w, "query_context", &args).await.is_err());
    put(
        &w,
        "04_Requirements/Items/REQ-LEGACY.md",
        json!({"type":"requirement","id":"REQ-LEGACY",
        "sources":[{"resource":path,"sha256":hash(b"Original passage")}]}),
        "# Legacy requirement",
    );
    let result = query(&w, json!({"query":"REQ-LEGACY"})).await;
    assert_eq!(
        result["documents"][0]["sources"][0]["excerpt"]["text"],
        "Original passage"
    );
    assert_eq!(
        query(&w, args.clone()).await["documents"][0]["excerpt"]["text"],
        "Original passage"
    );
    fs::write(w.path(path).unwrap(), "New passage").unwrap();
    assert!(tools::execute(&w, "query_context", &args).await.is_err());
}
