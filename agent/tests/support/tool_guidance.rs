//! Check instructions owned by the application. Never interpret a transcript,
//! candidate, user quotation or provider-supplied field as a tool directive.
use super::*;
use std::collections::BTreeSet;

fn unavailable<'a>(text: &'a str, offered: &BTreeSet<&str>) -> Option<&'a str> {
    // Explicit tool directives can also introduce names never registered here.
    static CALL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(?:call|invoke|run tool|use tool|retry with|via tool)\s+[`']?([a-z][a-z0-9_]*)\b").unwrap()
    });
    // Plain "use X" can name a field. Match explicit tool syntax and invocations.
    static USE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(?i)\b(?:use|run|try)\s+(?:the\s+)?[`']?([a-z][a-z0-9_]*)[`']?(?:\s*\(|\s+tool\b)",
        )
        .unwrap()
    });
    static FUNCTIONS: std::sync::LazyLock<BTreeSet<String>> = std::sync::LazyLock::new(|| {
        tools::specs()
            .into_iter()
            .map(|s| s.name)
            .chain(
                [
                    "resolve_clarification",
                    "create_task",
                    "update_task",
                    "delegate_research",
                    "submit_grounding_review",
                    "propose_decision",
                    "update_plan",
                    "ask_clarification",
                ]
                .map(String::from),
            )
            .collect()
    });
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| w.contains('_') && FUNCTIONS.contains(*w))
        .chain(
            [&*CALL, &*USE]
                .into_iter()
                .flat_map(|re| re.captures_iter(text))
                .map(|c| c.get(1).unwrap().as_str()),
        )
        .find(|w| !offered.contains(w))
}
fn specs(req: &Value) -> impl Iterator<Item = &Value> {
    req["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.get("function").unwrap_or(s))
}

pub(super) fn check(req: &Value) {
    let names = specs(req)
        .map(|s| s["name"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    let verify = |s: &str| {
        assert_eq!(unavailable(s, &names), None, "tool guidance for {names:?}");
        if names.contains("read") && !names.contains("read_document") {
            assert!(
                !s.contains("expected_sha256"),
                "legacy argument in Chat guidance"
            );
        }
    };
    verify(instructions(req));
    for t in specs(req) {
        verify(&t.to_string());
    }
    for m in req
        .get("input")
        .unwrap_or(&req["messages"])
        .as_array()
        .unwrap()
    {
        if matches!(m["role"].as_str(), Some("developer" | "system")) {
            verify(m["content"].as_str().unwrap_or_default());
        }
        if m["role"] == "tool" || m["type"] == "function_call_output" {
            let Some(output) = m.get("output").unwrap_or(&m["content"]).as_str() else {
                continue;
            };
            if let Ok(result) = serde_json::from_str::<Value>(output)
                && matches!(result["status"].as_str(), Some("rejected" | "failed"))
            {
                // Semantic findings repeat reviewer prose and candidate claims.
                let diagnostics = result["findings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|_| result.get("review").is_none());
                for f in std::iter::once(&result).chain(diagnostics) {
                    for key in ["error", "reason", "repair"] {
                        if let Some(s) = f[key].as_str() {
                            verify(s)
                        }
                    }
                }
            }
        }
    }
}
#[test]
fn instructions_are_scoped_to_the_recipient() {
    let reviewer = BTreeSet::from(["submit_grounding_review"]);
    assert_eq!(
        unavailable("Call read for the original", &reviewer),
        Some("read")
    );
    let author = BTreeSet::from(["read", "write_draft"]);
    for (text, name) in [
        ("Use read_document on the path", "read_document"),
        (
            "Inspect it with resolve_clarification.",
            "resolve_clarification",
        ),
        ("Call phantom_tool now", "phantom_tool"),
        ("Use the `future_lookup` tool", "future_lookup"),
        ("Try missing_lookup(path)", "missing_lookup"),
        ("Invoke submit_grounding_review", "submit_grounding_review"),
    ] {
        assert_eq!(unavailable(text, &author), Some(name));
    }
    assert_eq!(unavailable("Call submit_grounding_review", &reviewer), None);
    assert_eq!(
        unavailable(
            "Use read_document on the path",
            &BTreeSet::from(["read_document"])
        ),
        None
    );
    assert_eq!(
        unavailable("Read the source_ref with read. Run pm validate.", &author),
        None
    );
}
#[test]
#[should_panic(expected = "tool guidance")]
fn dangling_tool_in_rendered_recovery_is_detected() {
    let error =
        json!({"status":"rejected","findings":[{"repair":"Call future_lookup on the original"}]});
    check(
        &json!({"tools":[{"name":"read"}],"instructions":"Inspect the source.",
        "input":[{"type":"function_call_output","output":error.to_string()}]}),
    );
}

#[test]
#[should_panic(expected = "tool guidance")]
fn failed_top_level_reason_is_checked() {
    let error = json!({"status":"failed","reason":"Use the future_lookup tool"});
    check(&json!({"tools":[{"function":{"name":"read"}}],"messages":[
        {"role":"system","content":"Inspect the source."},
        {"role":"tool","content":error.to_string()}]}));
}

#[test]
fn reviewer_quotations_are_not_recovery_instructions() {
    let verdict = json!({"status":"rejected","review":"revise_draft",
        "findings":[{"reason":"The claim 'Call read_document' is unsupported."}]});
    check(
        &json!({"tools":[{"name":"read"}],"instructions":"Inspect the source.",
        "input":[{"type":"function_call_output","output":verdict.to_string()}]}),
    );
}

#[tokio::test]
async fn recovery_uses_the_advertised_read_schema() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let src = "01_Sources/Assets/request.md";
        atomic_write(&w.path(src).unwrap(), b"Print receipts.").unwrap();
        register_fixture_source(&w, src);
        let flags = [
            "--id",
            "EVD-ENTRY",
            "--claim",
            "Print",
            "--source",
            "SRC-REG",
            "--locator",
            "line 1",
        ]
        .map(String::from);
        assert_eq!(
            tools::run_pm(&w, "evidence", &flags).await.unwrap()["exit_code"],
            0
        );
        let target = "04_Requirements/BRD-TEST.md";
        let content=note(json!({"id":"BRD-TEST","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Print","evidence":["EVD-ENTRY"]}),"# Print").unwrap();
        let reply = |id, name, args| fixture_reply(&protocol, "", vec![call(0, id, name, args)]);
        let write = |citations: Value| json!({"target":target,"base_ref":null,"content":content,"citations":citations});
        let done = || fixture_reply(&protocol, "Done", vec![]);
        let (url, q, wire, server) = server(vec![
            reply("select", "read", json!({"target":"EVD-ENTRY"})),
            done(),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w)
            .arg("Check the evidence")
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let id = store.sessions().unwrap()[0].0.clone();
        let selected = chat_receipts(&store.load::<Session>(&id).unwrap())[0]["source_ref"].clone();
        let original_write = write;
        let write = |refs: Value| {
            let mut v = original_write(refs);
            v["content"] = json!(content.replace("EVD-ENTRY", selected.as_str().unwrap()));
            v
        };
        q.lock()
            .unwrap()
            .extend([reply("missing", "write_draft", write(json!([]))), done()]);
        let out = json_chat(&w)
            .args(["--session", &id, "Use the selected evidence"])
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        let load = || chat_receipts(&store.load::<Session>(&id).unwrap())[1..].to_vec();
        let request = wire.lock().unwrap()[3].clone();
        check(&request);
        let names = specs(&request)
            .map(|s| s["name"].as_str().unwrap())
            .collect::<BTreeSet<_>>();
        let catalog = pm_agent::skills::Catalog::discover(&w).unwrap();
        assert!(catalog.skills.contains_key("pm-workflow"));
        for file in catalog.skills.values().flat_map(|s| &s.stamp.files) {
            let body = w.read(&file.path).unwrap();
            assert_eq!(unavailable(&body, &names), None, "{}", file.path);
        }

        let result = request
            .get("input")
            .unwrap_or(&request["messages"])
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m["role"] == "tool" || m["type"] == "function_call_output")
            .unwrap();
        let receipt: Value = serde_json::from_str(
            result
                .get("output")
                .unwrap_or(&result["content"])
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let finding = &receipt["findings"][0];
        assert_eq!(finding, &load()[0]["findings"][0]);
        assert!(
            finding["error"].as_str().unwrap().contains("target"),
            "{finding}"
        );
        let pins = finding["missing_citations"].as_array().unwrap();
        assert_eq!(pins.len(), 2);
        q.lock().unwrap().extend([
            reply("old", "read_document", json!({"path":src})),
            reply("removed", "resolve_clarification", json!({})),
            reply(
                "wrong",
                "write_draft",
                write(json!([{"evidence_ref":"EVD-ENTRY"}])),
            ),
            reply("a", "read", json!({"target":pins[0]})),
            reply("b", "read", json!({"target":pins[1]})),
            done(),
        ]);
        let out = json_chat(&w)
            .args(["--session", &id, "Check the references"])
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let r = load();
        for e in &r[1..3] {
            assert_eq!(e["status"], "rejected");
            assert!(
                e["findings"][0]["reason"]
                    .as_str()
                    .unwrap()
                    .contains("read"),
                "{e}"
            );
        }
        assert!(
            r[3].to_string().contains("evidence_ref") && r[3].to_string().contains("source_ref"),
            "{:?}",
            r[3]
        );
        for (result, pin) in r[4..].iter().zip(pins) {
            assert_eq!(result["document"]["path"], pin["path"], "{result}");
            assert!(result["source_ref"].is_string());
        }
        assert_eq!(r.len(), 6);
        assert!(w.read(target).is_err());
        let citations=r[4..].iter().map(|v|json!({"source_ref":v["source_ref"],"start_line":v["range"]["start_line"],"end_line":v["range"]["end_line"]})).collect::<Vec<_>>();
        let mut bad = pins[0].clone();
        bad["sha256"] = json!("0".repeat(64));
        let mut outside = citations.clone();
        outside[0]["end_line"] = json!(outside[0]["end_line"].as_u64().unwrap() + 1);
        let review = json!({"checked_sources":pins.iter().map(|p|&p["path"]).collect::<Vec<_>>(),"assessments":assessment_values(&content,src,"Print receipts."),"findings":[]});
        q.lock().unwrap().extend([
            reply("hash", "read", json!({"target":bad})),
            reply("bounds", "write_draft", write(json!(outside))),
            reply("fixed", "write_draft", write(json!(citations))),
            reply("review", "submit_grounding_review", review),
            done(),
        ]);
        let out = json_chat(&w)
            .args([
                "--preview-drafts",
                "--session",
                &id,
                "Submit the corrected citations",
            ])
            .output()
            .await
            .unwrap();
        let r = load();
        assert_eq!(r[6]["status"], "rejected", "{:?}", r[6]);
        assert!(
            r[7].to_string().contains("Citation outside read range"),
            "{:?}",
            r[7]
        );
        assert!(
            store.load::<Session>(&id).unwrap().draft_preview.is_some(),
            "{out:?} {:?}",
            r.last()
        );
        assert!(w.read(target).is_err());
        let _ = respond(&w, &id, json!({"action":"approve"}))
            .output()
            .await
            .unwrap();
        assert_eq!(load().last().unwrap()["status"], "saved");
        assert!(w.read(target).is_ok());
        let req = wire.lock().unwrap();
        assert_eq!(req.len(), 15);
        for request in req.iter() {
            check(request);
        }
        server.abort();
    }
}
#[tokio::test]
async fn archive_repair_points_to_readable_extraction() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let (binary, _, text) = import_docx(&w, "EVD-DOC").await;
        let target = "04_Requirements/BRD-ARCHIVE.md";
        let content=note(json!({"id":"BRD-ARCHIVE","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Archive","evidence":["EVD-DOC"]}),"# Archive\nKeep the booking number.").unwrap();
        let reply = |id, name, args| fixture_reply(&protocol, "", vec![call(0, id, name, args)]);
        let done = || fixture_reply(&protocol, "Done", vec![]);
        let write = |citations: Value| json!({"target":target,"base_ref":null,"content":content,"citations":citations});
        let (url, q, wire, server) = server(vec![
            reply("select", "read", json!({"target":"EVD-DOC"})),
            done(),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w)
            .arg("Inspect a document")
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let id = store.sessions().unwrap()[0].0.clone();
        let selected = chat_receipts(&store.load::<Session>(&id).unwrap())[0]["source_ref"].clone();
        let original_write = write;
        let write = |refs: Value| {
            let mut v = original_write(refs);
            v["content"] = json!(content.replace("EVD-DOC", selected.as_str().unwrap()));
            v
        };
        q.lock().unwrap().extend([
            reply("wrong","write_draft",write(json!([{"evidence_ref":"EVD-DOC"}]))),
            reply("record","read",json!({"target":"EVD-DOC"})),
            reply("source","search",json!({"query":"","scope":"source","filters":{"source_id":text.rsplit('/').next().unwrap().trim_end_matches(".md")}})),
            reply("missing","write_draft",write(json!([]))),done()
]);
        let out = json_chat(&w)
            .args(["--session", &id, "Use the selected evidence"])
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        let load = || chat_receipts(&store.load::<Session>(&id).unwrap())[1..].to_vec();
        let r = load();
        assert_eq!(r[2]["status"], "ok");
        assert!(r[2].get("next_step").is_none());
        let error = r[0]["findings"][0]["reason"].as_str().unwrap();
        assert!(error.contains("evidence_ref"));
        assert!(r[1]["source_ref"].is_string());

        let f = &r[3]["findings"][0];
        assert_eq!(f["archive_evidence"][0]["original"]["path"], binary);
        let extraction = &f["archive_evidence"][0]["extraction"];
        assert_eq!(extraction["path"], text);
        let shared = f["error"].as_str().unwrap();
        assert!(shared.contains("extraction"));
        assert!(error.ends_with(shared));
        assert!(
            error.contains("binary pin") && !error.contains("both the record and its original")
        );
        assert!(
            !f.to_string()
                .contains("cite the verified binary pin directly")
        );
        q.lock()
            .unwrap()
            .extend([reply("text", "read", json!({"target":extraction})), done()]);
        let _ = json_chat(&w)
            .args(["--session", &id, "Inspect the extraction"])
            .output()
            .await
            .unwrap();
        let r = load();
        assert_eq!(r[4]["document"]["path"], text, "{:?}", r[4]);
        let citations=[&r[1],&r[4]].map(|v| json!({"source_ref":v["source_ref"],"start_line":v["range"]["start_line"],"end_line":v["range"]["end_line"]}));
        let reviewed = w.read(&text).unwrap();
        let original = std::fs::read(w.path(&binary).unwrap()).unwrap();
        let submission = |op: Value| {
            let mut cmd = json_chat(&w);
            cmd.args(["--session", &id, "--submit", &op.to_string()]);
            cmd
        };
        let copied = "01_Sources/Extracted/SRC-COPY.md";
        atomic_write(&w.path(copied).unwrap(), reviewed.as_bytes()).unwrap();
        for (path, bytes) in [
            (&binary, b"changed".as_slice()),
            (&text, b"not the original".as_slice()),
            (&text, b"".as_slice()),
            (&copied.to_owned(), reviewed.as_bytes()),
        ] {
            if bytes.is_empty() {
                std::fs::remove_file(w.path(path).unwrap()).unwrap()
            } else {
                atomic_write(&w.path(path).unwrap(), bytes).unwrap()
            }
            let mut refs = json!(citations);
            if path == copied {
                let out = submission(json!({"name":"read","arguments":{"target":path}}))
                    .output()
                    .await
                    .unwrap();
                let resp: Value = serde_json::from_slice(
                    out.stdout
                        .trim_ascii()
                        .rsplit(|b| *b == b'\n')
                        .next()
                        .unwrap(),
                )
                .unwrap();
                refs[1]["source_ref"] = resp["submission"]["source_ref"].clone();
                assert!(refs[1]["source_ref"].is_string());
            }
            let count = wire.lock().unwrap().len();
            let out = submission(json!({"name":"write_draft","arguments":original_write(refs)}))
                .output()
                .await
                .unwrap();
            assert!(
                String::from_utf8_lossy(&out.stdout).contains("rejected"),
                "{out:?}"
            );
            assert!(w.read(target).is_err());
            assert_eq!(wire.lock().unwrap().len(), count);
            atomic_write(&w.path(&binary).unwrap(), &original).unwrap();
            atomic_write(&w.path(&text).unwrap(), reviewed.as_bytes()).unwrap();
        }
        for line in [1, 3, 5] {
            let mut refs = json!(citations);
            refs[1]["start_line"] = json!(line);
            refs[1]["end_line"] = json!(line);
            let out = submission(json!({"name":"write_draft","arguments":original_write(refs)}))
                .output()
                .await
                .unwrap();
            assert!(
                String::from_utf8_lossy(&out.stdout).contains("rejected"),
                "{out:?}"
            );
            assert!(w.read(target).is_err());
        }
        let mut rows = assessment_values(&content, &text, &reviewed);
        rows[1]["evidence"][0]["start_line"] = json!(7);
        let review = json!({"checked_sources":[&r[1]["document"]["path"],&text],"assessments":rows,"findings":[]});
        q.lock().unwrap().extend([
            reply("cited", "write_draft", write(json!(citations))),
            reply("review", "submit_grounding_review", review),
            done(),
        ]);
        let out = json_chat(&w)
            .args(["--session", &id, "Check the readable citations"])
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let r = load();
        assert_eq!(r.last().unwrap()["status"], "saved", "{:?}", r.last());
        assert!(w.read(target).unwrap().contains(&binary));
        for request in wire.lock().unwrap().iter() {
            check(request);
        }
        server.abort();
    }
}

#[tokio::test]
async fn direct_original_is_independent_of_optional_synthesis() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for matching in [false, true] {
            let (_dir, w) = fixture();
            let src = "01_Sources/Assets/request.md";
            let fact = "Print receipts.";
            atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
            register_fixture_source(&w, src);
            if matching {
                let flags = [
                    "--id",
                    "EVD-ENTRY",
                    "--claim",
                    "Print",
                    "--source",
                    "SRC-REG",
                    "--locator",
                    "line 1",
                ]
                .map(String::from);
                assert_eq!(
                    tools::run_pm(&w, "evidence", &flags).await.unwrap()["exit_code"],
                    0
                );
            }
            let reply =
                |id, name, args| fixture_reply(&protocol, "", vec![call(0, id, name, args)]);
            let done = || fixture_reply(&protocol, "Done", vec![]);
            let (url, q, _, server) =
                server(vec![reply("src", "read", json!({"target":src})), done()]).await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            json_chat(&w).arg("Inspect").output().await.unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || chat_receipts(&store.load::<Session>(&id).unwrap());
            let mut pin = load()[0].clone();
            for (kind, key) in [("brd", "BRD-RAW"), ("prd", "PRD-RAW")] {
                let target = format!("04_Requirements/{key}.md");
                let mut m = json!({"id":key,"type":kind,"doc_status":"draft","language":w.language().unwrap(),"title":"Print"});
                if matching {
                    m["evidence"] = json!([]);
                }
                if kind == "prd" {
                    m["parents"] = json!([pin["source_ref"]]);
                }
                let content = note(m, "# Print\nPrint receipts.").unwrap();
                let line = if kind == "prd" {
                    pin["claim_store"]["claims"][1]["line"].as_u64().unwrap()
                } else {
                    1
                };
                let path = &pin["document"]["path"];
                let mut rows = assessment_values(&content, src, fact);
                rows[1]["evidence"] = json!([{"path":path,"line":line}]);
                q.lock().unwrap().extend([reply(key,"write_draft",json!({"target":target,"content":content,"base_ref":null,"citations":[{"source_ref":pin["source_ref"],"start_line":line,"end_line":line}]})),reply("review","submit_grounding_review",json!({"checked_sources":if kind=="prd"{json!([src,path])}else{json!([path])},"assessments":rows,"findings":[]})),reply("check","read",json!({"target":target})),done()]);
                let out = json_chat(&w)
                    .args(["--session", &id, key])
                    .output()
                    .await
                    .unwrap();
                let r = load();
                assert!(
                    w.read(&target).is_ok(),
                    "{key} {matching} {out:?} {:?}",
                    r.get(r.len() - 2)
                );
                pin = r.last().unwrap().clone();
                assert!(!w.read(&target).unwrap().contains("EVD-ENTRY"));
                assert!(
                    !pm_agent::validation::inspect(&w)
                        .unwrap()
                        .iter()
                        .any(|f| f.file == target && f.code == "EVIDENCE_REQUIRED")
                );
                assert!(
                    pm_agent::traceability::trace(
                        &pm_agent::records::Records::load(&w).unwrap(),
                        key
                    )
                    .unwrap()["claim_store"]["claims"][1]["support"]
                        .to_string()
                        .contains(src)
                );
                assert!(
                    pin["claim_store"]["claims"][1]["evidence_ref"].is_string(),
                    "{pin}"
                );
            }
            server.abort();
        }
    }
}
