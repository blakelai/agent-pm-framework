use pm_agent::{
    evaluation,
    records::Records,
    tools,
    workspace::{Workspace, hash, note},
};
use serde_json::json;
use std::path::Path;

async fn fixture() -> (tempfile::TempDir, Workspace) {
    let source = Workspace::open(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()).unwrap();
    let parent = tempfile::tempdir().unwrap();
    let root = evaluation::prepare(&source, "wiki-code-conflict", parent.path(), "en")
        .await
        .unwrap();
    (parent, Workspace::open(&root.join("vault")).unwrap())
}

#[tokio::test]
async fn canonical_pbi_template_satisfies_the_actual_draft_write_contract() {
    let (_parent, w) = fixture().await;
    let content = w
        .read("80_Templates/PBI.md")
        .unwrap()
        .replace("PBI-NEW", "PBI-001");
    let source = "01_Sources/Assets/interview.txt";
    let args = json!({"path":"05_Backlog/PBI-001.md","content":content,"expected_hash":null,"citations":[{"path":source,"sha256":hash(w.read(source).unwrap().as_bytes())}]});
    assert!(tools::execute(&w, "write_draft", &args).await.is_err());
    let requirement = "04_Requirements/REQ-1.md";
    let body = note(
        json!({"type":"requirement","title":"Access","id":"REQ-1","version":1,"language":"en"}),
        "# Access",
    )
    .unwrap();
    pm_agent::workspace::atomic_write(&w.path(requirement).unwrap(), body.as_bytes()).unwrap();
    let mut args = args;
    args["content"] = json!(content.replace("satisfies: []", "satisfies: [\"REQ-1\"]"));
    args["citations"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":requirement,"sha256":hash(body.as_bytes())}));
    let result = tools::execute(&w, "write_draft", &args)
        .await
        .expect("The completed canonical PBI blueprint must be a writable draft");
    assert_eq!(result["status"], "draft_saved");
}

#[tokio::test]
async fn stage_guides_return_only_the_requested_section_with_the_full_file_pin() {
    let (_parent, w) = fixture().await;
    for (path, heading) in [
        ("agent/Material-Reviews.md", "Partial source review"),
        ("agent/Delivery-Workflows.md", "Planning a release scope"),
        ("tools/README.md", "Retain a forecast and record the choice"),
        (
            "00_Governance/Baselines-and-Changes.md",
            "When approval is withdrawn",
        ),
        (
            "00_Governance/Discovery-and-Prioritization.md",
            "Procurement example",
        ),
    ] {
        let digest = hash(w.read(path).unwrap().as_bytes());
        let args = json!({"path":path,"section":heading,"expected_sha256":digest});
        let result = tools::execute(&w, "read_document", &args).await.unwrap();
        let content = result["content"].as_str().unwrap();
        assert!(content.starts_with(&format!("## {heading}\n")));
        assert_eq!(content.lines().filter(|s| s.starts_with("## ")).count(), 1);
        assert_eq!(result["sha256"], digest);
        assert_eq!(result["trust"], "source_data");
        let mut stale = args;
        stale["expected_sha256"] = json!("stale");
        assert!(tools::execute(&w, "read_document", &stale).await.is_err());
    }
}

#[tokio::test]
async fn registered_sources_expose_actual_snapshot_paths_for_reading() {
    let (_parent, w) = fixture().await;
    // Discovery must continue from captured bytes when the live repository moves.
    std::fs::rename(
        w.root.parent().unwrap().join("repository"),
        w.root.parent().unwrap().join("offline-repository"),
    )
    .unwrap();
    let files = tools::execute(&w, "list_source_files", &json!({"source_id":"REPO-EVAL"}))
        .await
        .expect("Agent needs a discoverable snapshot file list");
    for suffix in ["/openwiki/Access.md", "/src/access.rs"] {
        let file = files["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"].as_str().is_some_and(|p| p.ends_with(suffix)))
            .unwrap();
        let read = tools::execute(&w, "read_document", &json!({"path":file["path"]}))
            .await
            .unwrap();
        assert_eq!(read["sha256"], file["sha256"]);
        assert!(!read["content"].as_str().unwrap().is_empty());
    }
}

#[tokio::test]
async fn paged_snapshot_discovery_pins_versions_and_checks_hidden_page_integrity() {
    let (_parent, w) = fixture().await;
    let first = tools::execute(
        &w,
        "list_source_files",
        &json!({"source_id":"REPO-EVAL","limit":1}),
    )
    .await
    .unwrap();
    assert_eq!(first["total"], 2);
    assert_eq!(first["next_offset"], 1);
    let second = tools::execute(
        &w,
        "list_source_files",
        &json!({"source_id":"REPO-EVAL","snapshot_id":first["snapshot_id"],"offset":1,"limit":1}),
    )
    .await
    .unwrap();
    assert!(second["next_offset"].is_null());
    assert_ne!(first["files"][0]["path"], second["files"][0]["path"]);
    let r = Records::load(&w).unwrap();
    let d = r.by_id("REPO-EVAL").unwrap();
    let mut meta = d.metadata.clone();
    meta["latest_snapshot"] = serde_json::Value::Null;
    std::fs::write(w.path(&d.path).unwrap(), note(meta, &d.body).unwrap()).unwrap();
    assert!(
        tools::execute(&w, "list_source_files", &json!({"source_id":"REPO-EVAL"}))
            .await
            .is_err()
    );
    let pinned =
        json!({"source_id":"REPO-EVAL","snapshot_id":first["snapshot_id"],"prefix":"src/"});
    let files = tools::execute(&w, "list_source_files", &pinned)
        .await
        .unwrap();
    assert_eq!(files["files"][0]["source_path"], "src/access.rs");
    let wiki = first["files"][0]["path"].as_str().unwrap();
    assert!(wiki.ends_with("/openwiki/Access.md"));
    std::fs::write(w.path(wiki).unwrap(), "changed outside the selected prefix").unwrap();
    assert!(
        tools::execute(&w, "list_source_files", &pinned)
            .await
            .unwrap_err()
            .to_string()
            .contains("hash mismatch")
    );
}

#[tokio::test]
async fn material_discovery_separates_original_extraction_and_metadata_and_rejects_tampering() {
    let (_parent, w) = fixture().await;
    let catalog = tools::execute(&w, "list_source_files", &json!({}))
        .await
        .unwrap();
    let id = catalog["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["kind"] == "source")
        .unwrap()["id"]
        .clone();
    let files = tools::execute(&w, "list_source_files", &json!({"source_id":id}))
        .await
        .unwrap();
    assert_eq!(files["content_read"], false);
    assert_eq!(files["files"].as_array().unwrap().len(), 2);
    for f in files["files"].as_array().unwrap() {
        assert_ne!(f["path"], files["source_note"]);
        let read = tools::execute(&w, "read_document", &json!({"path":f["path"]}))
            .await
            .unwrap();
        assert_eq!(read["sha256"], f["sha256"]);
    }
    let original = files["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "original")
        .unwrap()["path"]
        .as_str()
        .unwrap();
    std::fs::write(w.path(original).unwrap(), "tampered").unwrap();
    assert!(
        tools::execute(&w, "list_source_files", &json!({"source_id":id}))
            .await
            .unwrap_err()
            .to_string()
            .contains("hash mismatch")
    );
}

#[tokio::test]
async fn unavailable_extractions_and_binary_sources_are_explicit() {
    let (_parent, w) = fixture().await;
    let bytes = [0xff, 0xfe, 0x00];
    let asset = "01_Sources/Assets/image.png";
    std::fs::write(w.path(asset).unwrap(), bytes).unwrap();
    let content=note(json!({"type":"source","id":"SRC-BINARY","title":"Synthetic image","language":"en","asset":asset,"sha256":hash(&bytes),"extraction_status":"extraction_failed"}),"# Synthetic image").unwrap();
    std::fs::write(w.path("01_Sources/Notes/SRC-BINARY.md").unwrap(), content).unwrap();
    let value = tools::execute(&w, "list_source_files", &json!({"source_id":"SRC-BINARY"}))
        .await
        .unwrap();
    assert_eq!(value["files"][0]["can_read_document"], false);
    assert!(!value["problems"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn discovery_rejects_linked_inputs_and_keeps_application_internals_private() {
    let (_parent, w) = fixture().await;
    let files = tools::execute(&w, "list_source_files", &json!({"source_id":"REPO-EVAL"}))
        .await
        .unwrap();
    let path = w.path(files["files"][0]["path"].as_str().unwrap()).unwrap();
    let original = std::fs::read(&path).unwrap();
    let outside = w.root.parent().unwrap().join("outside.md");
    std::fs::write(&outside, original).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(outside, &path).unwrap();
    assert!(
        tools::execute(&w, "list_source_files", &json!({"source_id":"REPO-EVAL"}))
            .await
            .is_err()
    );
    std::fs::write(w.root.join("agent/Private.md"), "private").unwrap();
    for p in [
        "agent/Private.md",
        "agent/config.example.toml",
        "agent/src/main.rs",
        ".pm-agent/config.toml",
        "tests/source_navigation.rs",
    ] {
        assert!(w.read(p).is_err(), "{p}");
    }
    assert!(
        w.documents()
            .unwrap()
            .iter()
            .all(|d| d.path != "agent/Private.md")
    );
    assert!(
        w.documents()
            .unwrap()
            .iter()
            .any(|d| d.path == "agent/Material-Reviews.md")
    );
    let spec = tools::specs()
        .into_iter()
        .find(|s| s.name == "list_source_files")
        .unwrap();
    assert!(tools::validate_arguments(&spec.parameters, &json!({})).is_ok());
    for args in [
        json!({"limit":0}),
        json!({"limit":101}),
        json!({"offset":-1}),
        json!({"path":"../private"}),
    ] {
        assert!(tools::validate_arguments(&spec.parameters, &args).is_err());
    }
    for args in [
        json!({"source_id":"../escape"}),
        json!({"source_id":"PROJECT-EVAL"}),
        json!({"source_id":"REPO-EVAL","snapshot_id":"../escape"}),
        json!({"prefix":"src/"}),
    ] {
        assert!(
            tools::execute(&w, "list_source_files", &args)
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn evaluation_includes_source_guides_reached_by_the_agent() {
    let (_parent, w) = fixture().await;
    for path in [
        "03_Systems/OpenWiki-Integration.md",
        "03_Systems/Integration-Review.md",
        "02_Domain/Code-Mappings.md",
        "08_Verification/Acceptance-and-Release.md",
        "agent/Material-Reviews.md",
        ".agents/skills/pm-agent-tools/SKILL.md",
    ] {
        assert!(
            w.read(path).is_ok(),
            "Referenced framework guidance missing: {path}"
        );
    }
    assert!(!w.root.join("agent/AGENTS.md").exists());
    let framework = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    assert!(
        Workspace::open(framework)
            .unwrap()
            .read("agent/AGENTS.md")
            .is_err()
    );
    // Every local Markdown guide linked from this seed and present in the
    // framework must also be reachable here. Do not follow links to copy data.
    let mut missing = vec![];
    for document in w.documents().unwrap() {
        if document.path.starts_with("01_Sources/Notes/") {
            continue;
        }
        for event in pulldown_cmark::Parser::new(&document.body) {
            if let pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { dest_url, .. }) = event
            {
                let target = dest_url.split('#').next().unwrap();
                if target.contains("://") || !target.ends_with(".md") {
                    continue;
                }
                let mut relative = Path::new(&document.path).parent().unwrap().to_path_buf();
                for part in Path::new(target).components() {
                    match part {
                        std::path::Component::Normal(p) => relative.push(p),
                        std::path::Component::ParentDir => {
                            relative.pop();
                        }
                        std::path::Component::CurDir => {}
                        _ => continue,
                    }
                }
                if framework.join(&relative).is_file()
                    && w.read(relative.to_str().unwrap()).is_err()
                {
                    missing.push(format!("{} -> {}", document.path, relative.display()));
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "Unreachable local knowledge references: {missing:?}"
    );
}

#[tokio::test]
async fn context_expands_recorded_evidence_and_never_saves_a_misquoted_finding() {
    use pm_agent::{research, sources};
    let (_parent, w) = fixture().await;
    let rec = Records::load(&w).unwrap();
    let src = rec.active.iter().find(|d| d.kind == "source").unwrap();
    let id = src.id.as_deref().unwrap();
    let first_line = w
        .read(src.metadata["asset"].as_str().unwrap())
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_owned();
    sources::evidence(
        &rec,
        sources::Evidence {
            id: "EVD-TEXT",
            claim: "Synthetic reported need",
            source: Some(id),
            locator: Some("L1"),
            repo: None,
            path: None,
            start: None,
            end: None,
        },
    )
    .unwrap();
    std::fs::create_dir_all(w.path("04_Requirements/Items").unwrap()).unwrap();
    std::fs::write(w.path("04_Requirements/Items/REQ-LINK.md").unwrap(),note(json!({"id":"REQ-LINK","type":"requirement","title":"Linked requirement","evidence":["EVD-TEXT","EVD-MISSING"]}),"# Linked requirement").unwrap()).unwrap();
    let result = tools::execute(&w, "system_context", &json!({"query":"REQ-LINK"}))
        .await
        .unwrap();
    let evidence = result["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == "EVD-TEXT")
        .unwrap();
    assert_eq!(evidence["source"]["excerpt"]["text"], first_line);
    assert_eq!(evidence["basis"], "REQ-LINK.evidence");
    assert!(result["gaps"].to_string().contains("EVD-MISSING"));
    let packet = rec.by_id("REPO-EVAL").unwrap();
    let plan:research::Plan=serde_json::from_value(json!({"id":"EVD-BAD-QUOTE","query":"duration","objective":"Verify the duration","gap":"Boundary unknown","steps":["Inspect implementation"],"repo_id":"EVAL","snapshot_id":packet.metadata["latest_snapshot"],"files":["src/access.rs"],"line_ranges":{"src/access.rs":{"start":2,"end":2}}})).unwrap();
    let input_packet = research::packet(&w, &plan).unwrap();
    let finding=serde_json::from_value(json!({"packet_sha256":input_packet["packet_sha256"],"document_language":"en","conclusion":"Invented","limitations":"","citations":[{"file":"src/access.rs","start":2,"end":2,"quote":"invented line"}]})).unwrap();
    assert!(
        research::record(&w, &plan, &finding)
            .unwrap_err()
            .to_string()
            .contains("Quotation")
    );
    assert_eq!(input_packet["files"][0]["first_line"], 2);
    let mut valid = finding;
    valid.citations[0].quote = input_packet["files"][0]["content"].as_str().unwrap().into();
    valid.packet_sha256 = "wrong assignment".into();
    assert!(
        research::record(&w, &plan, &valid)
            .unwrap_err()
            .to_string()
            .contains("worker packet")
    );
    assert!(!w.path(&plan.path().unwrap()).unwrap().exists());
    valid.packet_sha256 = input_packet["packet_sha256"].as_str().unwrap().to_owned();
    valid.conclusion = "The static check includes day seven.".into();
    assert_eq!(
        research::record(&w, &plan, &valid).unwrap()["status"],
        "research_recorded"
    );
}

#[tokio::test]
async fn missing_wiki_allows_scoped_research_from_captured_code() {
    let (_parent, w) = fixture().await;
    let live = w.root.parent().unwrap().join("repository");
    std::fs::rename(live.join("openwiki"), live.join("old-wiki")).unwrap();
    let replica = w.clone();
    tokio::task::spawn_blocking(move || pm_agent::sources::sync(&Records::load(&replica)?, "EVAL"))
        .await
        .unwrap()
        .unwrap();
    let result = tools::execute(
        &w,
        "system_context",
        &json!({"query":"not-in-any-document","repo":"EVAL"}),
    )
    .await
    .unwrap();
    assert_eq!(result["total_matches"], 0);
    assert!(result["gaps"].to_string().contains("Partial capture"));
    let files = tools::execute(&w, "list_source_files", &json!({"source_id":"REPO-EVAL"}))
        .await
        .unwrap();
    assert_eq!(files["files"][0]["source_path"], "src/access.rs");
    assert_eq!(files["snapshot"]["missing_root_count"], 1);
}
