#[path = "tool_guidance.rs"]
mod tool_guidance;
use super::author_guidance::{configure_chat, instructions};
use super::*;
fn call(index: usize, id: &str, name: &str, mut args: Value) -> Value {
    // Fixture notes also feed the review oracle. Encode only the author wire.
    if name == "write_draft"
        && let Some(content) = args["content"].as_str()
        && let Ok((mut m, body)) = workspace::parse_note(content)
    {
        for key in ["id", "language", "doc_status"] {
            m.as_object_mut().unwrap().remove(key);
        }
        args["metadata"] = m;
        args["content"] = json!(body);
    }
    // Current document fixtures express outcomes in the durable review vocabulary.
    // Raw numeric packets, including negative controls, go to the wire as given.
    if name == "submit_grounding_review" && args["checked_sources"][0].is_string() {
        args = super::review_wire(args);
        let findings = args.as_object_mut().unwrap().remove("findings").unwrap();
        let mut units = args.as_object_mut().unwrap().remove("assessments").unwrap();
        for row in units.as_array_mut().unwrap() {
            let o = row.as_object_mut().unwrap();
            let mut status = o.remove("classification").unwrap();
            let mut reason = o.remove("rationale").unwrap();
            if status == "unsupported" {
                let issue = findings
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|f| f["unit_id"] == o["unit_id"])
                    .unwrap();
                status = issue["action"].clone();
                reason = json!({"rule":"scope","rationale":issue["reason"],"correction":"Leave the choice open."});
            }
            o.insert("status".into(), status);
            o.insert("reason".into(), reason);
        }
        assert_eq!(
            findings.as_array().unwrap().len(),
            units
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| matches!(
                    r["status"].as_str(),
                    Some("revision_required" | "decision_required")
                ))
                .count()
        );
        args["units"] = units;
    }
    super::call(index, id, name, args)
}
fn respond(w: &Workspace, id: &str, response: Value) -> tokio::process::Command {
    let session: Session = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap())
        .unwrap()
        .load(id)
        .unwrap();
    let mut cmd = json_chat(w);
    cmd.args([
        "--session",
        id,
        "--respond",
        &json!({"id":session.interaction().map(|i|i.id).unwrap_or_default(),"response":response})
            .to_string(),
    ]);
    cmd
}
#[tokio::test]
async fn ordinary_chat_contract_survives_reopen() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let (url, _, requests, server) = server(vec![
            fixture_reply(&protocol, "plain", vec![]),
            fixture_reply(
                &protocol,
                "",
                vec![call(
                    0,
                    "p",
                    "update_plan",
                    json!({"steps":[{"id":"s","description":"inspect now","status":"completed","outputs":["04_Requirements/PRD-GROUND.md","05_Backlog/PBI-A.md"]}]}),
                )],
            ),
            fixture_reply(&protocol, "planned", vec![]),
            fixture_reply(&protocol,"",vec![call(0,"replan","update_plan",json!({"steps":[{"id":"replacement","description":"analysis only","status":"completed"}]}))]),
            fixture_reply(&protocol, "replanned", vec![]),
            fixture_reply(&protocol, "done", vec![]),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w)
            .arg("Deliverables: BRD. What does that mean?")
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let id = store.sessions().unwrap()[0].0.clone();
        assert!(
            store
                .load::<Session>(&id)
                .unwrap()
                .task_status(&w)
                .unwrap()
                .is_none()
        );
        for text in [
            "plan",
            "what next?",
            "I withdraw the PBI request. Keep the PRD.",
        ] {
            if text == "what next?" {
                let mut saved: Session = store.load(&id).unwrap();
                for _ in 0..12 {
                    saved
                        .history
                        .push(json!({"role":"assistant","content":"x".repeat(62000)}));
                }
                store.save(&id, &saved).unwrap();
            }
            let out = json_chat(&w)
                .args(["--session", &id, text])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        }
        server.abort();
        let requests = requests.lock().unwrap();
        assert!(store.load::<Value>(&id).unwrap()["context_checkpoint"].is_object());
        assert_eq!(requests.len(), 6);
        for r in requests.iter() {
            let write = r["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.get("function").unwrap_or(t))
                .find(|t| t["name"] == "write_draft")
                .unwrap();
            let fields = &write["parameters"]["properties"]["metadata"];
            assert_eq!(fields["additionalProperties"], false);
            assert!(fields["properties"]["calculations"].is_object());
            let mut names = r["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    t["name"]
                        .as_str()
                        .or_else(|| t["function"]["name"].as_str())
                        .unwrap()
                })
                .collect::<Vec<_>>();
            names.sort();
            assert_eq!(
                names,
                [
                    "ask_clarification",
                    "pm",
                    "propose_decision",
                    "read",
                    "search",
                    "update_plan",
                    "write_draft"
                ]
            );
        }
        let final_context = instructions(&requests[3]);
        for marker in [
            "inspect now",
            "Deliverables: BRD. What does that mean?",
            "what next?",
            "missing_outputs",
            "not_assessed",
        ] {
            assert!(final_context.contains(marker), "{marker}");
        }
        let session: Session = store.load(&id).unwrap();
        let handoff = session.handoff(&w).unwrap();
        assert_eq!(handoff["check"], "no_document_receipts");
        assert!(handoff["missing_outputs"].is_null());
        assert_eq!(handoff["output_inventory"], "not_enumerated");
        assert!(instructions(&requests[2]).contains("05_Backlog/PBI-A.md"));
        for idx in [4, 5] {
            let wire = instructions(&requests[idx]);
            assert!(wire.contains("analysis only"));
            assert!(!wire.contains("05_Backlog/PBI-A.md"));
        }
        assert!(instructions(&requests[5]).contains("I withdraw the PBI request. Keep the PRD."));
        assert_eq!(handoff["user_instruction_count"], 4);
    }
}

fn chat_receipts(session: &Session) -> Vec<Value> {
    session
        .history
        .iter()
        .filter_map(|v| {
            if v["role"] == "tool" || v["type"] == "function_call_output" {
                serde_json::from_str(v.get("output").unwrap_or(&v["content"]).as_str()?).ok()
            } else {
                None
            }
        })
        .collect()
}
#[tokio::test]
async fn ordinary_chat_ranges_review_and_unchanged() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let old = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
        let path = old["path"].as_str().unwrap();
        let src = old["citations"][0]["path"].as_str().unwrap();
        let text = format!("{}\nRetain this additional context.", w.read(src).unwrap());
        atomic_write(&w.path(src).unwrap(), text.as_bytes()).unwrap();
        let reply = |calls| fixture_reply(&protocol, "", calls);
        let done = || fixture_reply(&protocol, "Done", vec![]);
        let (url, q, requests, server) = server(vec![
            reply(vec![call(0, "read", "read", json!({"target":src}))]),
            done(),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let guide = w.path("90_Agent/Playbooks/04-BRD.md").unwrap();
        let original = format!(
            "{}\nAUTHOR_METHOD_ONLY",
            std::fs::read_to_string(&guide).unwrap()
        );
        atomic_write(&guide, original.as_bytes()).unwrap();
        let out = json_chat(&w).arg("$pm-brd read").output().await.unwrap();
        assert!(out.status.success(), "{out:?}");
        let id = store.sessions().unwrap()[0].0.clone();
        let receipts = || chat_receipts(&store.load::<Session>(&id).unwrap());
        let r = receipts()[0]["source_ref"].clone();
        q.lock().unwrap().extend([
            reply(vec![call(
                0,
                "private",
                "ask_clarification",
                json!({"questions":[{"id":"q","header":"Pilot","question":"Which group?"}]}),
            )]),
            done(),
        ]);
        assert!(
            json_chat(&w)
                .args(["--session", &id, "Ask about a separate pilot"])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let question = store.load::<Session>(&id).unwrap().questions[0]
            .path
            .clone();
        assert!(
            respond(
                &w,
                &id,
                json!({"action":"text","question":question,"text":"PRIVATE_PILOT"})
            )
            .output()
            .await
            .unwrap()
            .status
            .success()
        );
        let mut proposal = json!({"target":path,"content":old["content"],"base_ref":null,"citations":[{"source_ref":r,"start_line":1,"end_line":1}]});
        let mut saved = String::new();
        for mode in [
            "outside",
            "review_outside",
            "deny",
            "save",
            "unchanged",
            "status",
            "forbidden",
            "repair",
            "basis",
            "revise",
            "stale",
        ] {
            proposal["citations"][0]["end_line"] = json!(match mode {
                "outside" => 3,
                "basis" | "revise" | "stale" => 2,
                _ => 1,
            });
            if mode == "status" {
                proposal["content"] = json!(old["content"].as_str().unwrap().replacen(
                    "doc_status:",
                    "workflow_status: draft\ndoc_status:",
                    1
                ));
            }
            if mode == "forbidden" {
                proposal["content"] = json!(
                    proposal["content"]
                        .as_str()
                        .unwrap()
                        .replace("workflow_status: draft", "workflow_status: open")
                );
            }
            if mode == "repair" {
                atomic_write(
                    &w.path(path).unwrap(),
                    saved
                        .replacen("doc_status:", "workflow_status: draft\ndoc_status:", 1)
                        .as_bytes(),
                )
                .unwrap();
                q.lock().unwrap().extend([
                    reply(vec![call(
                        0,
                        "audit",
                        "pm",
                        json!({"command":"validate","args":{}}),
                    )]),
                    reply(vec![call(0, "read", "read", json!({"target":path}))]),
                    done(),
                ]);
                let _ = json_chat(&w)
                    .args(["--session", &id, "inspect legacy"])
                    .output()
                    .await
                    .unwrap();
                let prior = receipts();
                assert!(prior[prior.len() - 2].to_string().contains("LEGACY_STATUS"));
                proposal["base_ref"] = prior.last().unwrap()["source_ref"].clone();
                proposal["content"] = old["content"].clone();
            }
            if mode == "revise" {
                proposal["content"] = json!(
                    old["content"]
                        .as_str()
                        .unwrap()
                        .replace("Grounding fixture", "Duration reference")
                );
            }
            if mode == "stale" {
                atomic_write(&w.path(path).unwrap(), format!("{saved}\n").as_bytes()).unwrap();
            }
            let wire = if mode == "unchanged" {
                let (_, body) =
                    workspace::parse_note(proposal["content"].as_str().unwrap()).unwrap();
                json!({"target":path,"base_ref":proposal["base_ref"],"metadata":{},"content":body})
            } else {
                proposal.clone()
            };
            q.lock()
                .unwrap()
                .push_back(reply(vec![call(0, "write", "write_draft", wire)]));
            if matches!(
                mode,
                "review_outside" | "save" | "deny" | "basis" | "revise"
            ) {
                q.lock().unwrap().push_back(reply(vec![call(0,"review","submit_grounding_review",json!({"checked_sources":[src],"assessments":assessment_values(proposal["content"].as_str().unwrap(),src,if matches!(mode,"save"|"deny"){text.lines().next().unwrap()}else{&text}),"findings":[]}))]));
            }
            if mode != "deny" {
                q.lock().unwrap().push_back(done());
            }
            let out = json_chat(&w)
                .args([
                    "--session",
                    &id,
                    if matches!(mode, "deny" | "save" | "repair") {
                        "[preview-drafts] save"
                    } else {
                        "save"
                    },
                ])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{mode} {:?} {out:?}", receipts());
            if mode == "repair" {
                let s: Session = store.load(&id).unwrap();
                s.draft_preview.expect("Explicit repair preview");
                assert!(w.read(path).unwrap().contains("workflow_status"));
                let apply = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
                assert!(apply.status.success(), "{apply:?}");
            }
            if matches!(mode, "deny" | "save") {
                let s: Session = store.load(&id).unwrap();
                assert_eq!(s.status, Status::WaitingDraftReview, "{:?}", receipts());
                let preview = s.draft_preview.unwrap();
                assert!(preview.text.contains("Grounding fixture"));
                assert!(!w.path(path).unwrap().exists());
                if mode == "deny" {
                    assert!(
                        respond(&w, &id, json!({"action":"deny"}))
                            .output()
                            .await
                            .unwrap()
                            .status
                            .success()
                    );
                    assert!(!w.path(path).unwrap().exists());
                    continue;
                }
                // An interruption before dispatch must not persist the user's grant.
                let mut stopped: Session = store.load(&id).unwrap();
                let mut preview_json = json!(stopped.draft_preview);
                preview_json["confirmed_at"] = json!("interrupted");
                stopped.draft_preview = serde_json::from_value(preview_json).unwrap();
                stopped.status = Status::Ready;
                store.save(&id, &stopped).unwrap();
                let _ = json_chat(&w)
                    .args(["--session", &id])
                    .output()
                    .await
                    .unwrap();
                let restored: Session = store.load(&id).unwrap();
                assert_eq!(restored.status, Status::WaitingDraftReview);
                assert!(json!(restored.draft_preview)["confirmed_at"].is_null());
                assert!(!w.path(path).unwrap().exists());
                let apply = || respond(&w, &id, json!({"action":"approve"}));
                atomic_write(&guide, b"Changed method").unwrap();
                let count = requests.lock().unwrap().len();
                assert!(!apply().output().await.unwrap().status.success());
                assert_eq!(requests.lock().unwrap().len(), count);
                assert!(!w.path(path).unwrap().exists());
                atomic_write(&guide, original.as_bytes()).unwrap();
                let out = apply().output().await.unwrap();
                assert!(out.status.success(), "{out:?}");
                assert!(!apply().output().await.unwrap().status.success());
            }
            let result = receipts().pop().unwrap();
            assert_eq!(
                result["status"],
                match mode {
                    "save" | "basis" | "revise" | "repair" => "saved",
                    "unchanged" => "unchanged",
                    _ => "rejected",
                },
                "{result}"
            );
            if mode == "save" {
                let proof = &result["claim_proof"];
                let file = proof["path"].as_str().expect("portable claim proof");
                assert!(file.starts_with("01_Sources/Claims/"));
                assert!(w.read(file).is_err());
                let raw = std::fs::read_to_string(w.path(file).unwrap()).unwrap();
                assert!(!raw.contains("PRIVATE_PILOT"));
                let page: Value = serde_json::from_str(&raw).unwrap();
                assert_eq!(page["markdown_sha256"], result["sha256"]);
                assert!(
                    page["claims"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|c| c["classification"] == "supported")
                );
                assert_eq!(proof["sha256"], workspace::hash(raw.as_bytes()));
            }
            if mode == "unchanged" {
                assert_eq!(result["review"], "supported", "{result}");
            }
            if mode == "status" {
                assert_eq!(saved, w.read(path).unwrap());
            }
            if mode == "repair" {
                assert_eq!(result["review"], "not_required");
                assert!(result["grounding_review"].is_null());
                assert_eq!(w.read(path).unwrap(), saved);
                proposal["base_ref"] = result["document"]["ref"].clone();
                q.lock().unwrap().extend([
                    reply(vec![call(
                        0,
                        "audit",
                        "pm",
                        json!({"command":"validate","args":{}}),
                    )]),
                    done(),
                ]);
                let _ = json_chat(&w)
                    .args(["--session", &id, "verify repair"])
                    .output()
                    .await
                    .unwrap();
                let audit = receipts().pop().unwrap();
                assert_eq!(audit["status"], "completed");
                assert!(!audit.to_string().contains("LEGACY_STATUS"));
            }
            if matches!(mode, "save" | "basis" | "revise") {
                saved = w.read(path).unwrap();
                proposal["base_ref"] = result["document"]["ref"].clone();
                let m = workspace::parse_note(&saved).unwrap().0;
                assert_eq!(
                    m["version"],
                    match mode {
                        "save" => 1,
                        "basis" => 2,
                        _ => 3,
                    }
                );
                assert_eq!(m["evidence_ranges"][0]["start_line"], 1);
            }
        }
        let mut reviews = 0;
        for req in requests.lock().unwrap().iter() {
            tool_guidance::check(req);
            if req["tools"].to_string().contains("submit_grounding_review") {
                reviews += 1;
                let input = req
                    .get("input")
                    .unwrap_or(&req["messages"])
                    .as_array()
                    .unwrap();
                let data = input.iter().find(|m| m["role"] == "user").unwrap();
                let packet: Value =
                    serde_json::from_str(data["content"].as_str().unwrap()).unwrap();
                let pin = &workspace::parse_note(packet["candidate"].as_str().unwrap())
                    .unwrap()
                    .0["evidence_ranges"][0];
                assert_eq!(
                    packet["sources"][0]["eligible_ranges"],
                    json!([[pin["start_line"], pin["end_line"]]])
                );
                assert_eq!(packet["contract"], "document_v3");
                let tool = &req["tools"][0];
                let params = &tool.get("function").unwrap_or(tool)["parameters"];
                let properties = &params["properties"];
                assert_eq!(properties.as_object().unwrap().len(), 2);
                assert_eq!(
                    properties["units"]["items"]["properties"]["status"]["enum"],
                    json!([
                        "supported",
                        "structural",
                        "unknown",
                        "revision_required",
                        "decision_required"
                    ])
                );
                assert!(properties.get("checked_sources").is_some());
                assert!(req["tools"].to_string().contains("decision_required"));
                assert!(!req["tools"].to_string().contains("\"decision\""));
                let wire = req.to_string();
                assert!(!wire.contains("AUTHOR_METHOD_ONLY") && !wire.contains("PRIVATE_PILOT"));
                assert!(
                    wire.contains(src)
                        && wire.contains("Integer durations")
                        && wire.contains("supported")
                );
            } else {
                assert!(instructions(req).contains("AUTHOR_METHOD_ONLY"));
            }
        }
        assert!(reviews > 0);
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_capture_review_publish() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let mut ask = json!({"questions":[{"id":"print","question":"Allow missing numbers on reprint?","header":"Reprint and first print","options":[{"label":"No","description":"Require number"},{"label":"Yes","description":"Allow gaps"}],"affected":["04_Requirements/PRD-GROUND.md"]}]});
        ask["questions"].as_array_mut().unwrap().push(json!({"id":"log","header":"Audit","question":"Record reprint events?","affected":["04_Requirements/PRD-GROUND.md"]}));
        let (url, q, requests, server) = server(vec![reply("ask_clarification", ask)]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w)
            .arg("Resolve printing")
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let s = load();
        assert_eq!(s.status, Status::WaitingClarification, "{:?}", s.history);
        let question = s.questions[0].path.clone();
        let stale = respond(
            &w,
            &id,
            json!({"action":"text","question":question,"text":"wrong"}),
        );
        assert!(respond(&w,&id,json!({"action":"text","question":s.questions[1].path,"text":"Yes, keep audit entries"})).output().await.unwrap().status.success());
        assert!(!{
            let mut stale = stale;
            stale.output().await.unwrap().status.success()
        });
        assert_eq!(requests.lock().unwrap().len(), 1);
        q.lock()
            .unwrap()
            .push_back(fixture_reply(&protocol, "Captured", vec![]));
        let out = respond(
            &w,
            &id,
            json!({"action":"text","question":&question,"text":"No, only for reprint"}),
        )
        .output()
        .await
        .unwrap();
        assert!(out.status.success(), "{out:?}");
        let answers = chat_receipts(&load());
        let answer = &answers[0]["answers"]["print"];
        assert_eq!(answer["answer"], "No, only for reprint");
        assert_eq!(answer["scope"], "Allow missing numbers on reprint?");
        let check_capture = |request: &Value| {
            tool_guidance::check(request);
            let wire = request.to_string();
            assert!(!wire.contains("resolve_clarification"));
            assert_eq!(wire.matches("No, only for reprint").count(), 1);
            let context = instructions(request);
            assert!(context.contains("captured_unpublished"));
            assert!(context.contains(answer["answer_ref"].as_str().unwrap()));
            assert!(context.contains(answer["question_ref"].as_str().unwrap()));
            assert!(context.contains("04_Requirements/PRD-GROUND.md"));
        };
        check_capture(requests.lock().unwrap().last().unwrap());
        q.lock().unwrap().extend([
            reply("pm", json!({"command":"questions","args":{}})),
            fixture_reply(&protocol, "Still captured", vec![]),
        ]);
        let _ = json_chat(&w)
            .args(["--session", &id, "Check project questions"])
            .output()
            .await
            .unwrap();
        check_capture(requests.lock().unwrap().last().unwrap());
        for (refs, targets) in [
            (json!(["unknown"]), json!(["04_Requirements/PRD-GROUND.md"])),
            (
                json!([answer["answer_ref"]]),
                json!(["04_Requirements/PRD-OTHER.md"]),
            ),
        ] {
            let proposal = json!({"title":"Printing","decisions":[{"kind":"decision","scope":"Reprint","conclusion":"Log reprints","answer_refs":refs,"affected":targets}],"unresolved":[]});
            q.lock().unwrap().extend([
                reply("propose_decision", proposal),
                fixture_reply(&protocol, "Revise", vec![]),
            ]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Review"])
                .output()
                .await
                .unwrap();
            assert_eq!(chat_receipts(&load()).last().unwrap()["status"], "rejected");
            check_capture(requests.lock().unwrap().last().unwrap());
        }
        let mut stale = None;
        for deny in [true, false] {
            let proposal = json!({"title":"Printing","decisions":[{"kind":"decision","scope":"Print controls","conclusion":if deny{"Expand to first print"}else{"Require a number and audit each reprint"},"answer_refs":[answer["answer_ref"],answers[0]["answers"]["log"]["answer_ref"]],"affected":["04_Requirements/PRD-GROUND.md"]}],"unresolved":[]});
            q.lock()
                .unwrap()
                .push_back(reply("propose_decision", proposal));
            let out = json_chat(&w)
                .args(["--session", &id, "Review"])
                .output()
                .await
                .unwrap();
            assert_eq!(
                load().status,
                Status::WaitingApproval,
                "{out:?} {:?}",
                chat_receipts(&load())
            );
            let inspected = json_chat(&w)
                .args(["--session", &id])
                .output()
                .await
                .unwrap();
            let last: Value = serde_json::from_str(
                std::str::from_utf8(&inspected.stdout)
                    .unwrap()
                    .lines()
                    .last()
                    .unwrap(),
            )
            .unwrap();
            let request = &last["interaction"];
            assert_eq!(request["id"], load().interaction().unwrap().id);
            assert!(request.to_string().contains("Yes, keep audit entries"));
            let count = requests.lock().unwrap().len();
            let mut foreign = load();
            foreign.id = uuid::Uuid::new_v4().to_string();
            store.save(&foreign.id, &foreign).unwrap();
            for (session, token) in [(&id, json!("forged")), (&foreign.id, request["id"].clone())] {
                assert!(
                    !json_chat(&w)
                        .args([
                            "--session",
                            session,
                            "--respond",
                            &json!({"id":token,"response":{"action":"approve"}}).to_string()
                        ])
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
            }
            assert_eq!(requests.lock().unwrap().len(), count);
            for flag in ["--approve", "--deny", "--discard-pending"] {
                assert!(
                    !json_chat(&w)
                        .args(["--session", &id, flag])
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
            }
            if deny {
                stale = Some(respond(&w, &id, json!({"action":"approve"})));
            } else {
                assert!(
                    !stale
                        .take()
                        .unwrap()
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
                assert_eq!(requests.lock().unwrap().len(), count);
                assert_eq!(load().interaction().unwrap().id, request["id"]);
                q.lock()
                    .unwrap()
                    .push_back(fixture_reply(&protocol, "Published", vec![]));
            }
            let out = respond(&w, &id, json!({"action":if deny{"deny"}else{"approve"}}))
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            if deny {
                check_capture(requests.lock().unwrap().last().unwrap());
            } else {
                let context = instructions(requests.lock().unwrap().last().unwrap()).to_owned();
                assert!(context.contains("published_pending_adoption"));
                assert!(context.contains("Require a number and audit each reprint"));
            }
            assert_eq!(
                workspace::parse_note(&w.read(&question).unwrap())
                    .unwrap()
                    .0["workflow_status"],
                if deny { "open" } else { "resolved" },
                "{:?}",
                chat_receipts(&load())
            );
        }
        assert_eq!(
            chat_receipts(&load()).last().unwrap()["status"],
            "published"
        );
        let r = chat_receipts(&load()).pop().unwrap();
        let asset = w.read(r["document"]["path"].as_str().unwrap()).unwrap();
        assert_eq!(
            asset
                .matches("Require a number and audit each reprint")
                .count(),
            1
        );
        assert!(!asset.contains("Yes, keep audit entries"));
        let count = requests.lock().unwrap().len();
        let inspect = json_chat(&w)
            .args(["--session", &id, "--inspect"])
            .output()
            .await
            .unwrap();
        let reopened: Value = serde_json::from_str(
            std::str::from_utf8(&inspect.stdout)
                .unwrap()
                .lines()
                .last()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(reopened["receipt"]["result"]["status"], "published");
        assert_eq!(requests.lock().unwrap().len(), count);
        for q in &load().questions {
            assert_eq!(
                pm_agent::clarification::answer(&w, &pm_agent::records::read(&w, &q.path).unwrap())
                    .unwrap(),
                "Print controls — Require a number and audit each reprint"
            );
        }
        assert_eq!(r["answer_refs"].as_array().unwrap().len(), 2);
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_audit_search_and_typed_settings() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "reused", name, args)]);
        let (url, _, requests, server) = server(vec![
            reply("search", json!({"scope":"current","query":"absent987654"})),
            reply("pm", json!({"command":"validate","args":{"strict":true}})),
            reply(
                "pm",
                json!({"command":"settings","args":["--document-language","en"]}),
            ),
            reply(
                "pm",
                json!({"command":"settings","args":{"document_language":"zh-TW"}}),
            ),
            fixture_reply(&protocol, "Stopped", vec![]),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        atomic_write(
            &w.path("04_Requirements/BROKEN.md").unwrap(),
            note(
                json!({"type":"Reference","title":"Broken","language":"en"}),
                "# Broken\n\n[Missing](NOT-THERE.md)",
            )
            .unwrap()
            .as_bytes(),
        )
        .unwrap();
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w)
            .arg("Audit and propose a language change.")
            .output()
            .await
            .unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let s: Session = store.load(&id).unwrap();
        let results = chat_receipts(&s);
        assert_eq!(s.status, Status::Completed, "{:?} {results:?}", out.status);
        assert_eq!(results[0]["items"], json!([]), "{:?}", results[0]);
        assert_eq!(results[1]["status"], "completed");
        assert_eq!(results[1]["result"]["valid"], false, "{:?}", results[1]);
        assert_eq!(results[2]["status"], "rejected");
        assert_eq!(results[3]["status"], "rejected");
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 5);
        let tools = requests[0]["tools"].to_string();
        for name in [
            "settings",
            "prepare",
            "repo-add",
            "okf-export",
            "baseline",
            "ingest",
        ] {
            assert!(!tools.contains(&format!("\"const\":\"{name}\"")));
        }

        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_stops_repeated_rejections_and_uncertain_operations() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let reply = || {
            fixture_reply(
                &protocol,
                "",
                vec![call(
                    0,
                    "same",
                    "write_draft",
                    json!({"target":"04_Requirements/NO.md","base_ref":"invented","content":"unchecked","citations":[]}),
                )],
            )
        };
        let (url, _, requests, server) = server(vec![
            reply(),
            fixture_reply(
                &protocol,
                "",
                vec![call(
                    0,
                    "audit",
                    "pm",
                    json!({"command":"validate","args":{}}),
                )],
            ),
            reply(),
            fixture_reply(&protocol, "Should stop", vec![]),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w).arg("Revise").output().await.unwrap();
        assert_eq!(out.status.code(), Some(2));
        let id = store.sessions().unwrap()[0].0.clone();
        let mut s = store.load::<Session>(&id).unwrap();
        assert_eq!(chat_receipts(&s).len(), 3);
        let call = Call {
            id: "interrupted".into(),
            name: "pm".into(),
            arguments: json!({"command":"settings","args":{"document_language":"zh-TW"}})
                .to_string(),
            execution_id: Some("op1".into()),
        };
        store
            .begin_call(&id, "op1", &call.name, &call.arguments)
            .unwrap();
        s.pending.push(call);
        store.save(&id, &s).unwrap();
        let out = json_chat(&w)
            .args(["--session", &id])
            .output()
            .await
            .unwrap();
        assert_eq!(
            store.load::<Session>(&id).unwrap().status,
            Status::NeedsReconciliation,
            "{out:?}"
        );
        assert_eq!(requests.lock().unwrap().len(), 3);
        assert_eq!(store.calls(&id).unwrap().len(), 4);
        assert!(
            !respond(&w, &id, json!({"action":"discard"}))
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        assert_eq!(
            store.load::<Session>(&id).unwrap().status,
            Status::NeedsReconciliation
        );
        assert_eq!(requests.lock().unwrap().len(), 3);
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_private_decisions_survive_compaction_and_expire_on_drift() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let target = "04_Requirements/BRD-NEW.md";
        let ask = json!({"questions":[
            {"id":"access","header":"Pilot","question":"Who may enrol?","affected":[target]},
            {"id":"queue","header":"Waitlist","question":"Allow automation?"},
            {"id":"audit","header":"Logs","question":"Keep event logs?"}
        ]});
        let done = || fixture_reply(&protocol, "Recorded", vec![]);
        let (url, _, requests, server) = server(vec![
            fixture_reply(
                &protocol,
                "",
                vec![call(0, "input", "ask_clarification", ask)],
            ),
            done(),
            done(),
            done(),
            done(),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        assert!(
            json_chat(&w)
                .arg("Check pilot access")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let id = store.sessions().unwrap()[0].0.clone();
        let paths = store.load::<Session>(&id).unwrap().clarification_round;
        let secret = "Only enrolled residents (private-4206)";
        for action in [
            json!({"action":"text","question":paths[0],"text":secret}),
            json!({"action":"defer","question":paths[1]}),
            json!({"action":"decline","question":paths[2]}),
        ] {
            let out = respond(&w, &id, action).output().await.unwrap();
            assert!(out.status.success(), "{out:?}");
        }
        let mut saved = store.load::<Session>(&id).unwrap();
        let answer = chat_receipts(&saved)[0]["answers"]["access"]["answer_ref"]
            .as_str()
            .unwrap()
            .to_owned();
        for path in paths.iter().chain([&saved.run_path()]) {
            assert!(!w.read(path).unwrap().contains(secret));
        }
        for _ in 0..12 {
            saved
                .history
                .push(json!({"role":"assistant","content":"x".repeat(62000)}));
        }
        store.save(&id, &saved).unwrap();
        assert!(
            json_chat(&w)
                .args(["--session", &id, "Continue"])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        assert!(store.load::<Value>(&id).unwrap()["context_checkpoint"].is_object());
        atomic_write(
            &w.path(target).unwrap(),
            note(
                json!({"type":"brd","id":"BRD-NEW","title":"Changed","doc_status":"draft"}),
                "# Changed",
            )
            .unwrap()
            .as_bytes(),
        )
        .unwrap();
        assert!(
            json_chat(&w)
                .args(["--session", &id, "Recheck"])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        assert!(
            json_chat(&w)
                .arg("Another conversation")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let seen = requests.lock().unwrap();
        assert_eq!(seen.len(), 5);
        for req in &seen[1..=2] {
            let context = instructions(req);
            assert!(
                context.contains("deferred")
                    && context.contains("declined")
                    && context.contains(&answer)
            );
            assert_eq!(req.to_string().matches(secret).count(), 1);
        }
        assert!(instructions(&seen[3]).contains("stale_or_changed"));
        for req in &seen[3..] {
            assert!(!instructions(req).contains(&answer));
            assert!(!req.to_string().contains(secret));
        }
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_answers_only_outstanding_questions() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let ask = json!({"questions":[{"id":"first","header":"Printing","question":"Which format?"},{"id":"second","header":"Reprinting","question":"Which number?"}]});
        let (url, _, requests, server) = server(vec![
            fixture_reply(
                &protocol,
                "",
                vec![call(0, "ask", "ask_clarification", ask)],
            ),
            fixture_reply(&protocol, "Captured", vec![]),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        assert!(
            json_chat(&w)
                .arg("Ask about printing")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let paths = load().clarification_round;
        assert_eq!(paths.len(), 2);
        let answer = |index: usize, value: &str| {
            respond(
                &w,
                &id,
                if value == "/defer" {
                    json!({"action":"defer","question":paths[index]})
                } else {
                    json!({"action":"text","question":paths[index],"text":value})
                },
            )
        };
        let out = answer(1, "/defer").output().await.unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(load().clarification_round, paths[..1]);
        assert!(!answer(1, "now").output().await.unwrap().status.success());
        assert_eq!(requests.lock().unwrap().len(), 1);
        let out = answer(0, "A4").output().await.unwrap();
        assert!(out.status.success(), "{out:?}");
        let results = chat_receipts(&load());
        assert_eq!(results.len(), 1);
        let answers = &results[0]["answers"];
        assert_eq!(answers["first"]["answer"], "A4");
        let reference = answers["second"]["question_ref"].as_str().unwrap();
        assert!(reference.starts_with("Q-"));
        assert_eq!(
            answers["second"],
            json!({"status":"deferred","question_ref":reference})
        );
        assert_eq!(requests.lock().unwrap().len(), 2);
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_binds_only_generated_question_ids() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let ask = |key: &str| {
            fixture_reply(
                &protocol,
                "",
                vec![call(
                    0,
                    "ask",
                    "ask_clarification",
                    json!({"questions":[{"id":key,"header":"Policy","question":"Which rule?"}]}),
                )],
            )
        };
        let (url, q, requests, server) = server(vec![ask("same")]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let _ = json_chat(&w).arg("Ask").output().await.unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let path = || store.load::<Session>(&id).unwrap().clarification_round[0].clone();
        let first = path();
        for key in ["same", &first] {
            let current = path();
            q.lock().unwrap().push_back(ask(key));
            assert!(
                respond(
                    &w,
                    &id,
                    json!({"action":"text","question":&current,"text":"A"})
                )
                .output()
                .await
                .unwrap()
                .status
                .success()
            );
            let next = path();
            assert_ne!(next, current);
            let count = requests.lock().unwrap().len();
            assert!(
                !respond(&w, &id, json!({"action":"text","question":key,"text":"B"}))
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            assert_eq!(path(), next);
            assert_eq!(requests.lock().unwrap().len(), count);
        }
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_bounds_plan_and_recovers_old_snapshot() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let huge = (0..128)
            .map(|i| json!({"id":i.to_string(),"description":"x".repeat(1450),"status":"pending"}))
            .collect::<Vec<_>>();
        let small = json!([{"id":"prior","description":"keep me","status":"pending"}]);
        let plan = |steps: Value| {
            fixture_reply(
                &protocol,
                "",
                vec![call(0, "plan", "update_plan", json!({"steps":steps}))],
            )
        };
        let (url, _, requests, server) = server(vec![
            plan(small.clone()),
            plan(json!(huge)),
            fixture_reply(&protocol, "shorten", vec![]),
            plan(json!([])),
            fixture_reply(&protocol, "clear", vec![]),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w).arg("plan").output().await.unwrap();
        assert!(out.status.success());
        let id = store.sessions().unwrap()[0].0.clone();
        let mut s = store.load::<Value>(&id).unwrap();
        assert_eq!(s["chat"]["plan"].as_array().unwrap().len(), 1);
        assert_eq!(s["chat"]["plan"], small);
        assert_eq!(
            chat_receipts(&store.load::<Session>(&id).unwrap())[1]["status"],
            "rejected"
        );
        s["chat"]["plan"] = json!(huge);
        store.save(&id, &s).unwrap();
        let out = json_chat(&w)
            .args(["--session", &id, "clear plan"])
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        assert_eq!(store.load::<Value>(&id).unwrap()["chat"]["plan"], json!([]));
        assert_eq!(requests.lock().unwrap().len(), 5);
        server.abort()
    }
}

#[tokio::test]
async fn ordinary_chat_expected_only_is_bound_to_one_pbi() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for partial in [false, true] {
            let (_dir, w) = fixture();
            let pbi = "05_Backlog/PBI-PRINT.md";
            let initial=note(json!({"type":"pbi","id":"PBI-PRINT","title":"Print","doc_status":"draft","version":1,"language":w.language().unwrap(),"delivery_status":"proposed","work_type":"feature"}),"# Print\n\nAC-01: Print.").unwrap();
            atomic_write(&w.path(pbi).unwrap(), initial.as_bytes()).unwrap();
            let reply =
                |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
            let done = || fixture_reply(&protocol, "done", vec![]);
            let (url,q,_,server)=server(vec![reply("ask_clarification",json!({"questions":[{"id":"days","header":"Effort","question":"Expected effort for documentation only, excluding implementation and QA?","affected":[pbi]}]})),done()]).await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let _ = json_chat(&w).arg("Estimate").output().await.unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let question = load().questions[0].path.clone();
            let _ = respond(&w,&id,json!({"action":"text","question":&question,"text":"3 expected days, QA and range unknown"}))
            .output()
            .await
            .unwrap();
            let key = chat_receipts(&load())[0]["answers"]["days"]["answer_ref"].clone();
            let reference = chat_receipts(&load())[0]["answers"]["days"]["question_ref"].clone();
            let unresolved = if partial {
                json!([{"question_ref":reference,"scope":"QA and range unknown"}])
            } else {
                json!([])
            };
            if !partial {
                // The PBI digest alone cannot authenticate a stripped capture.
                let original = store.load::<Value>(&id).unwrap();
                let mut stripped = original.clone();
                let record = stripped["chat"]["answers"][key.as_str().unwrap()]
                    .as_object_mut()
                    .unwrap();
                record.remove("pins");
                record.remove("question_ref");
                store.save(&id, &stripped).unwrap();
                q.lock().unwrap().push_back(reply("propose_decision",json!({"title":"Sizing","decisions":[{"kind":"estimate","affected":[pbi],"answer_refs":[key],"scope":"Print","conclusion":"3 expected days only","expected_days":3}],"unresolved":[]})));
                q.lock().unwrap().push_back(done());
                let _ = json_chat(&w)
                    .args(["--session", &id, "Review estimate"])
                    .output()
                    .await
                    .unwrap();
                assert_eq!(chat_receipts(&load()).last().unwrap()["status"], "rejected");
                assert!(load().interaction().is_none());
                store.save(&id, &original).unwrap();
            }
            for (days, scope, text) in [
                (5, "PBI-PRINT", "5 expected days only"),
                (3, "another", "3 expected days only"),
                (3, "Print", "Also QA 2 days"),
                (3, "Print", "3 expected days only"),
            ] {
                let valid = days == 3 && scope == "Print" && text == "3 expected days only";
                q.lock().unwrap().push_back(reply("propose_decision",json!({"title":"Sizing","decisions":[{"kind":"estimate","affected":[pbi],"answer_refs":[key],"scope":scope,"conclusion":text,"expected_days":days}],"unresolved":unresolved})));
                if !valid {
                    q.lock().unwrap().push_back(done())
                }
                let _ = json_chat(&w)
                    .args(["--session", &id, "Review estimate"])
                    .output()
                    .await
                    .unwrap();
                if !valid {
                    assert_eq!(chat_receipts(&load()).last().unwrap()["status"], "rejected");
                    continue;
                }
                assert_eq!(
                    load().status,
                    Status::WaitingApproval,
                    "{:?}",
                    chat_receipts(&load())
                );
            }
            q.lock().unwrap().push_back(done());
            let _ = respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap();
            let results = chat_receipts(&load());
            let publication = results.last().unwrap();
            assert_eq!(publication["status"], "published", "{publication}");
            let text = w
                .read(publication["document"]["path"].as_str().unwrap())
                .unwrap();
            assert!(
                text.contains("PBI-PRINT")
                    && text.contains("3 expected days only")
                    && text.contains("QA and range unknown")
                    && !text.contains("3 expected days, QA and range unknown")
            );
            assert!(text.contains(
                "Expected effort for documentation only, excluding implementation and QA?"
            ));
            assert!(!text.contains("whole current package"));
            assert_eq!(w.read(pbi).unwrap(), initial);
            assert!(
                !respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            let status = workspace::parse_note(&w.read(&question).unwrap())
                .unwrap()
                .0["workflow_status"]
                .clone();
            assert_eq!(status, if partial { "open" } else { "resolved" });
            assert_eq!(publication["unresolved_questions"], unresolved);
            assert_eq!(
                text.contains("**Still open**") || text.contains("**仍待釐清**"),
                partial
            );
            server.abort();
        }
    }
}

#[tokio::test]
async fn ordinary_chat_brd_requires_current_scoped_deferral() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for mode in ["none", "unrelated", "text", "changed", "stale"] {
            let (_dir, w) = fixture();
            let brd = "04_Requirements/BRD-CLASS.md";
            let src = "01_Sources/Assets/rehearsal.md";
            let fact = "Use synthetic data for rehearsal.";
            atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
            let reply =
                |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
            let done = || fixture_reply(&protocol, "done", vec![]);
            let affected = if mode == "unrelated" {
                "04_Requirements/BRD-OTHER.md"
            } else {
                brd
            };
            let (url, q, _, server) = server(vec![]).await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            if mode != "none" {
                q.lock().unwrap().push_back(reply("ask_clarification",json!({"questions":[{"id":"q","header":"Access","question":"Allow access?","affected":[affected]}]})));
            }
            q.lock().unwrap().push_back(done());
            let _ = json_chat(&w)
                .arg("Prepare a discussion draft")
                .output()
                .await
                .unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let mut sources = vec![src.to_owned()];
            let mut body = format!("# Discussion\n\n{fact}");
            if mode != "none" {
                let path = load().questions[0].path.clone();
                let input = if mode == "text" {
                    json!({"action":"text","question":path,"text":"/defer"})
                } else {
                    json!({"action":"defer","question":path})
                };
                assert!(
                    respond(&w, &id, input)
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
                if mode == "changed" {
                    atomic_write(
                        &w.path(&path).unwrap(),
                        format!("{}\n", w.read(&path).unwrap()).as_bytes(),
                    )
                    .unwrap();
                }
                if mode != "unrelated" {
                    body.push_str(&format!("\n\nAllow access? Pending. [[{path}]]"));
                    sources.push(path);
                }
            }
            for path in &sources {
                q.lock()
                    .unwrap()
                    .push_back(reply("read", json!({"target":path})));
            }
            q.lock().unwrap().push_back(done());
            let _ = json_chat(&w)
                .args(["--session", &id, "Read current sources"])
                .output()
                .await
                .unwrap();
            let pins=chat_receipts(&load()).iter().filter(|v|v["source_ref"].is_string()).map(|v|json!({"source_ref":v["source_ref"],"start_line":1,"end_line":v["range"]["end_line"]})).collect::<Vec<_>>();
            assert_eq!(pins.len(), sources.len());
            if mode == "stale" {
                atomic_write(
                    &w.path(&sources[1]).unwrap(),
                    format!("{}\n", w.read(&sources[1]).unwrap()).as_bytes(),
                )
                .unwrap();
            }
            let content=note(json!({"id":"BRD-CLASS","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Discussion"}),&body).unwrap();
            q.lock().unwrap().push_back(reply(
                "write_draft",
                json!({"target":brd,"base_ref":null,"content":content,"citations":pins}),
            ));
            let independent = matches!(mode, "none" | "unrelated");
            if independent {
                q.lock().unwrap().push_back(reply("submit_grounding_review",json!({"checked_sources":sources,"assessments":assessment_values(&content,src,fact),"findings":[]})));
            }
            q.lock().unwrap().push_back(done());
            let _ = json_chat(&w)
                .args(["--session", &id, "Save the discussion draft"])
                .output()
                .await
                .unwrap();
            if load().draft_preview.is_some() {
                assert!(independent);
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
            }
            let result = chat_receipts(&load()).pop().unwrap();
            assert_eq!(
                result["status"],
                if independent { "saved" } else { "rejected" },
                "{mode} {result}"
            );
            assert_eq!(w.path(brd).unwrap().exists(), independent);
            if independent {
                assert!(
                    workspace::parse_note(&w.read(brd).unwrap())
                        .unwrap()
                        .0
                        .get("pending_decisions")
                        .is_none()
                );
            } else {
                let reason = result["findings"][0]["reason"].as_str().unwrap();
                assert!(
                    reason.contains(if mode == "stale" {
                        "Stale reference"
                    } else {
                        "explicit deferral"
                    }),
                    "{mode} {reason}"
                );
            }
            if mode == "unrelated" {
                // A direct context citation still has to affect this BRD.
                let (mut m, body) = workspace::parse_note(&w.read(brd).unwrap()).unwrap();
                let path = load().questions[0].path.clone();
                m["sources"].as_array_mut().unwrap().push(
                    json!({"resource":path,"sha256":hash(w.read(&path).unwrap().as_bytes())}),
                );
                atomic_write(&w.path(brd).unwrap(), note(m, &body).unwrap().as_bytes()).unwrap();
                assert!(
                    !pm_agent::validation::inspect(&w)
                        .unwrap()
                        .iter()
                        .any(|f| f.file == brd && f.code == "PENDING_DECISIONS")
                );
            }
            server.abort()
        }
    }
}

#[tokio::test]
async fn ordinary_chat_open_scope_survives_consecutive_publications() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let brd = "04_Requirements/BRD-CLASS.md";
        for target in [brd, "04_Requirements/BRD-OTHER.md"] {
            let (_dir, w) = fixture();
            let reply =
                |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
            let done = || fixture_reply(&protocol, "done", vec![]);
            let (url, q, _, server) = server(vec![done()]).await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let _ = json_chat(&w)
                .arg("Plan registration")
                .output()
                .await
                .unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let mut pending = vec![];
            let mut confirmed = Vec::new();
            let mut paths = vec![];
            for (title, path, answer, remainder) in [
                ("Delivery order?", brd, "", "Delivery order?"),
                (
                    "Waitlist?",
                    brd,
                    "Manual only now",
                    "Later automation unresolved.",
                ),
                (
                    "Notification?",
                    target,
                    "Phone now",
                    "Email timing unknown.",
                ),
                ("Export?", target, "CSV", ""),
                ("Encoding?", target, "UTF-8", ""),
            ] {
                let affected = if title == "Waitlist?" {
                    json!([
                        brd,
                        "04_Requirements/PRD-CLASS.md",
                        "05_Backlog/PBI-CLASS.md",
                        "05_Backlog/PBI-QA.md",
                        "08_Verification/Cases/TC-CLASS.md",
                        "09_Operations/PLAN-CLASS.md"
                    ])
                } else {
                    json!([path])
                };
                q.lock().unwrap().extend([reply("ask_clarification",json!({"questions":[{"id":"q","header":"Registration","question":title,"affected":affected}]})),done()]);
                let _ = json_chat(&w)
                    .args(["--session", &id, title])
                    .output()
                    .await
                    .unwrap();
                let original = load().clarification_round[0].clone();
                let action = if answer.is_empty() {
                    json!({"action":"defer","question":original})
                } else {
                    json!({"action":"text","question":original,"text":format!("{answer} {remainder}")})
                };
                let _ = respond(&w, &id, action).output().await.unwrap();
                let capture = chat_receipts(&load()).pop().unwrap()["answers"]["q"].clone();
                let mut unresolved = vec![];
                if !remainder.is_empty() {
                    let entry = json!({"question_ref":capture["question_ref"],"scope":remainder});
                    paths.push(original);
                    pending.push(entry.clone());
                    unresolved.push(entry);
                }
                if answer.is_empty() {
                    continue;
                }
                let decision = json!({"kind":"decision","scope":"Registration","conclusion":answer,"answer_refs":[capture["answer_ref"]],"affected":affected});
                q.lock().unwrap().extend([reply("propose_decision",json!({"title":"Registration","decisions":[decision],"unresolved":unresolved})),done()]);
                let _ = json_chat(&w)
                    .args(["--session", &id, "Publish"])
                    .output()
                    .await
                    .unwrap();
                let preview = load().confirmation_text().unwrap().to_owned();
                for entry in &pending {
                    assert!(
                        preview.contains(entry["scope"].as_str().unwrap()),
                        "{title} {entry}"
                    );
                }
                if title == "Encoding?" {
                    // Confirmation cannot carry a remainder detached from
                    // either the resolved sibling or the original publication.
                    let sibling = load()
                        .questions
                        .iter()
                        .find_map(|q| {
                            let m = workspace::parse_note(&w.read(&q.path).unwrap()).unwrap().0;
                            (m["partial_of"]["path"] == paths[1]).then(|| {
                                if target == brd {
                                    q.path.clone()
                                } else {
                                    m["answer_path"].as_str().unwrap().to_owned()
                                }
                            })
                        })
                        .unwrap();
                    atomic_write(
                        &w.path(&sibling).unwrap(),
                        format!("{}\n", w.read(&sibling).unwrap()).as_bytes(),
                    )
                    .unwrap();
                    let _ = respond(&w, &id, json!({"action":"approve"}))
                        .output()
                        .await
                        .unwrap();
                    let failure = chat_receipts(&load()).pop().unwrap();
                    assert_eq!(failure["status"], "rejected", "{failure}");
                    assert!(
                        failure.to_string().contains("changed split decision"),
                        "{failure}"
                    );
                    assert_eq!(
                        chat_receipts(&load())
                            .iter()
                            .filter(|r| r["status"] == "published")
                            .count(),
                        3
                    );
                    continue;
                }
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
                let receipt = chat_receipts(&load()).pop().unwrap();
                assert_eq!(receipt["status"], "published", "{receipt}");
                assert_eq!(receipt["unresolved_questions"], json!(pending));
                assert_eq!(receipt["affected_documents"], affected);
                let saved = w
                    .read(receipt["document"]["path"].as_str().unwrap())
                    .unwrap();
                assert!(preview.ends_with(&saved));
                assert_eq!(saved.matches("<!-- decision:").count(), 1);
                for (path, row) in paths.iter().zip(&pending) {
                    assert!(saved.contains(path));
                    assert_eq!(saved.matches(row["scope"].as_str().unwrap()).count(), 1);
                }
                for prior in &confirmed {
                    assert!(!saved.contains(*prior));
                }
                confirmed.push(answer);
            }
            server.abort();
        }
    }
}

#[tokio::test]
async fn ordinary_chat_split_adoption_is_per_declared_target() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let brd = "04_Requirements/BRD-CLASS.md";
        let targets = [
            brd,
            "04_Requirements/BRD-OTHER.md",
            "05_Backlog/PBI-LATER.md",
        ];
        let (_dir, w) = fixture();
        let src = "01_Sources/Assets/rehearsal.md";
        let fact = "Use synthetic data for rehearsal.";
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let done = || fixture_reply(&protocol, "done", vec![]);
        let (url, q, requests, server) = server(vec![reply("ask_clarification",json!({"questions":[{"id":"q","header":"Access","question":"Eligibility and waitlist?","affected":targets}]})),done()]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let _ = json_chat(&w)
            .arg("Prepare a discussion draft")
            .output()
            .await
            .unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let open = load().questions[0].path.clone();
        let conclusion = "Residents only.";
        let _ = respond(
            &w,
            &id,
            json!({"action":"text","question":open,"text":"Residents only. Automatic waitlist?"}),
        )
        .output()
        .await
        .unwrap();
        let capture = chat_receipts(&load()).pop().unwrap()["answers"]["q"].clone();
        let deferred = &capture["question_ref"];
        let decision = json!({"kind":"decision","scope":"Enrolment","conclusion":conclusion,"answer_refs":[capture["answer_ref"]],"affected":targets});
        q.lock().unwrap().extend([
                reply(
                    "propose_decision",
                    json!({"title":"Eligibility","decisions":[decision],"unresolved":[{"question_ref":deferred,"scope":"Automatic waitlist?"}]}),
                ),
                done(),
            ]);
        let _ = json_chat(&w)
            .args(["--session", &id, "Publish"])
            .output()
            .await
            .unwrap();
        assert!(
            load()
                .confirmation_text()
                .unwrap()
                .contains("Automatic waitlist?")
        );
        let _ = respond(&w, &id, json!({"action":"approve"}))
            .output()
            .await
            .unwrap();
        let publication = chat_receipts(&load()).pop().unwrap();
        assert_eq!(publication["status"], "published");
        assert_eq!(
            publication["unresolved_questions"],
            json!([{"question_ref":deferred,"scope":"Automatic waitlist?"}])
        );
        let asset = publication["document"]["path"].as_str().unwrap();
        let decision = publication["decisions"][0]["decision_ref"]
            .as_str()
            .expect("verified publication handle");
        let answered = load().questions[1].path.clone();
        let sources = vec![src, open.as_str(), answered.as_str(), asset];
        for target in &sources {
            q.lock()
                .unwrap()
                .push_back(reply("read", json!({"target":target})));
        }
        q.lock().unwrap().push_back(done());
        let _ = json_chat(&w)
            .args(["--session", &id, "Read sources"])
            .output()
            .await
            .unwrap();
        let pins=chat_receipts(&load()).iter().filter(|v|v["source_ref"].is_string()).map(|v|json!({"source_ref":v["source_ref"],"start_line":1,"end_line":v["range"]["end_line"]})).collect::<Vec<_>>();
        assert_eq!(pins.len(), sources.len());
        for (index, brd) in targets[..2].iter().copied().enumerate() {
            let mut base = Value::Null;
            for version in [1, 2] {
                let mut body =
                    format!("# Discussion\n\n{fact}\n\nAutomatic waitlist? Pending. [[{open}]]");
                if version == 2 {
                    body = body.replace("Pending.", "Still pending.");
                }
                body.push_str(&format!("\n\n{conclusion}"));
                let content=note(json!({"id":brd.trim_start_matches("04_Requirements/").trim_end_matches(".md"),"type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Discussion"}),&body).unwrap();
                let mut units = assessment_values(&content, src, fact);
                units[2] = json!({"unit_id":3,"classification":"unknown","rationale":"Open.","evidence":[]});
                {
                    let meta = workspace::parse_note(&w.read(&answered).unwrap())
                        .unwrap()
                        .0;
                    units[3]["evidence"] = json!([{"path":asset,"line":fixture_line(&w.read(asset).unwrap(),conclusion)}]);
                    units[3]["applies_decisions"] = json!([meta["id"]]);
                    if protocol == Protocol::Responses {
                        for unit in &mut units.as_array_mut().unwrap()[..3] {
                            unit["applies_decisions"] = Value::Null;
                        }
                    }
                }
                if version == 1 && index == 0 {
                    let mut missing = pins.clone();
                    missing.remove(2);
                    for (candidate, evidence) in [
                        (content.clone(), missing),
                        (
                            content
                                .replace(&format!("Automatic waitlist? Pending. [[{open}]]"), ""),
                            pins.clone(),
                        ),
                    ] {
                        q.lock().unwrap().extend([reply("write_draft",json!({"target":brd,"base_ref":base,"content":candidate,"citations":evidence})),done()]);
                        let _ = json_chat(&w)
                            .args(["--session", &id, "--preview-drafts", "Check the evidence"])
                            .output()
                            .await
                            .unwrap();
                        assert_eq!(chat_receipts(&load()).pop().unwrap()["status"], "rejected");
                        assert!(!w.path(brd).unwrap().exists());
                    }
                }
                let citations = if index == 1 {
                    vec![
                        pins[0].clone(),
                        pins[1].clone(),
                        json!({"decision_ref":decision}),
                    ]
                } else {
                    pins.clone()
                };
                q.lock().unwrap().extend([
                    reply(
                        "write_draft",
                        json!({"target":brd,"base_ref":base,"content":content,"citations":citations}),
                    ),
                    reply(
                        "submit_grounding_review",
                        json!({"checked_sources":sources,"assessments":units,"findings":[]}),
                    ),
                    done(),
                ]);
                let _ = json_chat(&w)
                    .args(["--session", &id, "--preview-drafts", "Save draft"])
                    .output()
                    .await
                    .unwrap();
                assert!(
                    load().draft_preview.is_some(),
                    "{brd} {version} {:?}",
                    chat_receipts(&load())
                        .into_iter()
                        .rev()
                        .take(2)
                        .collect::<Vec<_>>()
                );
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
                let context = instructions(requests.lock().unwrap().last().unwrap()).to_owned();
                assert!(context.contains("Check dependent cases separately"));
                assert!(context.contains("Respect deferral and decline"));
                {
                    let requests = requests.lock().unwrap();
                    let pending = requests
                        .iter()
                        .rev()
                        .find(|r| r["tools"].to_string().contains("submit_grounding_review"))
                        .unwrap();
                    let tool = &pending["tools"][0];
                    let row = &tool.get("function").unwrap_or(tool)["parameters"]["properties"]["units"]
                        ["items"];
                    let applies = &row["properties"]["applies_decisions"];
                    if protocol == Protocol::Responses {
                        assert_eq!(tool["strict"], true);
                        assert!(
                            row["required"]
                                .as_array()
                                .unwrap()
                                .contains(&json!("applies_decisions"))
                        );
                        assert_eq!(applies["anyOf"][1]["type"], "null");
                    } else {
                        assert_eq!(applies["type"], "array");
                        assert!(
                            !row["required"]
                                .as_array()
                                .unwrap()
                                .contains(&json!("applies_decisions"))
                        );
                    }
                }
                assert!(context.contains("held") && context.contains("Automatic waitlist?"));
                assert!(
                    context.contains("reflected") && context.contains("published_pending_adoption")
                );
                let result = chat_receipts(&load()).pop().unwrap();
                assert_eq!(result["status"], "saved", "{result}");
                assert_eq!(result["review"], "supported");
                assert_eq!(result["readiness"], "partial");
                assert_eq!(result["document"]["version"], version);
                base = result["document"]["ref"].clone();
                let saved = workspace::parse_note(&w.read(brd).unwrap()).unwrap().0;
                let current = w.read(brd).unwrap();
                let hold = current
                    .lines()
                    .find(|line| line.contains("Automatic waitlist?") && line.contains(&open))
                    .unwrap();
                let audit = |text: &str, invalid: bool| {
                    atomic_write(&w.path(brd).unwrap(), text.as_bytes()).unwrap();
                    let findings = pm_agent::validation::inspect(&w).unwrap();
                    assert_eq!(
                        findings.iter().any(|f| f.level == "ERROR"
                            && f.file == brd
                            && f.code == "PENDING_DECISIONS"),
                        invalid,
                        "{findings:?}"
                    );
                };
                audit(&current.replace(hold, ""), true);
                audit(&current.replace(hold, &format!("{hold}\n{hold}")), true);
                audit(&current.replace(&format!("[[{open}]]"), ""), true);
                audit(
                    &current.replace(
                        hold,
                        &hold.replace("Automatic waitlist?", "Eligibility and waitlist?"),
                    ),
                    true,
                );
                audit(&current, false);
                let rows = saved["pending_decisions"].as_array().unwrap();
                assert_eq!(rows.len(), 1);
                assert_eq!(
                    rows[0]["question_sha256"],
                    hash(w.read(&open).unwrap().as_bytes())
                );
                assert!(
                    pm_agent::clarification::blockers(&w, brd, None, &[])
                        .unwrap()
                        .iter()
                        .any(|b| b.path == open)
                );
                assert!(!load().questions[0].resolved && load().questions[1].resolved);
                let receipts =
                    serde_json::to_value(load().clarification_receipts(&w).unwrap()).unwrap();
                assert!(
                    receipts.as_array().unwrap().iter().any(|r| r["adoption"]
                        .as_array()
                        .is_some_and(|a| a.len() == 3
                            && a.iter()
                                .filter(|row| row["state"] == "reflected")
                                .map(|row| row["path"].as_str().unwrap())
                                .collect::<Vec<_>>()
                                == targets[..=index])),
                    "{receipts}"
                );
                assert!(
                    pm_agent::validation::inspect(&w)
                        .unwrap()
                        .iter()
                        .any(|f| f.code == "PENDING_DECISIONS"
                            && f.file == brd
                            && f.level == "WARN")
                );
            }
        }
        // Reflection requires current reviewed evidence, even after a successful save.
        atomic_write(&w.path(src).unwrap(), b"Changed rehearsal guidance.").unwrap();
        let receipts = serde_json::to_value(load().clarification_receipts(&w).unwrap()).unwrap();
        assert!(
            receipts.as_array().unwrap().iter().any(|r| r["adoption"]
                .as_array()
                .is_some_and(|a| a.len() == 3 && a.iter().all(|row| row["state"] == "pending"))),
            "{receipts}"
        );
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_publication_preserves_deferred_brd_scope() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let brd = "04_Requirements/BRD-CLASS.md";
        for affected in [brd, "04_Requirements/BRD-OTHER.md"] {
            let (_dir, w) = fixture();
            let src = "01_Sources/Assets/rehearsal.md";
            let fact = "Use synthetic data for rehearsal.";
            atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
            let reply =
                |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
            let done = || fixture_reply(&protocol, "done", vec![]);
            let ask = |title: &str, target: &str| {
                reply(
                    "ask_clarification",
                    json!({"questions":[{"id":"q","header":"Access","question":title,"affected":[target]}]}),
                )
            };
            let (url, q, _, server) = server(vec![
                ask("Automatic waitlist?", brd),
                done(),
                ask("Who may enrol?", affected),
                done(),
            ])
            .await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let _ = json_chat(&w)
                .arg("Prepare a discussion draft")
                .output()
                .await
                .unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let open = load().questions[0].path.clone();
            let _ = respond(&w, &id, json!({"action":"defer","question":open}))
                .output()
                .await
                .unwrap();
            let _ = json_chat(&w)
                .args(["--session", &id, "Enrolment"])
                .output()
                .await
                .unwrap();
            let answered = load().questions[1].path.clone();
            let conclusion = "Residents only.";
            let _ = respond(
                &w,
                &id,
                json!({"action":"text","question":answered,"text":conclusion}),
            )
            .output()
            .await
            .unwrap();
            let receipts = chat_receipts(&load());
            let deferred = &receipts[0]["answers"]["q"]["question_ref"];
            let decision = json!({"kind":"decision","scope":"Enrolment","conclusion":conclusion,"answer_refs":[receipts[1]["answers"]["q"]["answer_ref"]],"affected":[affected]});
            q.lock().unwrap().extend([
                reply(
                    "propose_decision",
                    json!({"title":"Eligibility","decisions":[decision],"unresolved":[]}),
                ),
                done(),
            ]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Publish"])
                .output()
                .await
                .unwrap();
            assert!(
                load()
                    .confirmation_text()
                    .unwrap()
                    .contains("Automatic waitlist?")
            );
            let _ = respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap();
            let publication = chat_receipts(&load()).pop().unwrap();
            assert_eq!(publication["status"], "published");
            assert_eq!(
                publication["unresolved_questions"],
                json!([{"question_ref":deferred,"scope":"Automatic waitlist?"}])
            );
            let asset = publication["document"]["path"].as_str().unwrap();
            let mut sources = vec![src, open.as_str()];
            if affected == brd {
                sources.extend([&answered, asset]);
            }
            for target in &sources {
                q.lock()
                    .unwrap()
                    .push_back(reply("read", json!({"target":target})));
            }
            q.lock().unwrap().push_back(done());
            let _ = json_chat(&w)
                .args(["--session", &id, "Read sources"])
                .output()
                .await
                .unwrap();
            let pins=chat_receipts(&load()).iter().filter(|v|v["source_ref"].is_string()).map(|v|json!({"source_ref":v["source_ref"],"start_line":1,"end_line":v["range"]["end_line"]})).collect::<Vec<_>>();
            assert_eq!(pins.len(), sources.len());
            let mut base = Value::Null;
            for version in [1, 2] {
                let mut body =
                    format!("# Discussion\n\n{fact}\n\nAutomatic waitlist? Pending. [[{open}]]");
                if version == 2 {
                    body = body.replace("Pending.", "Still pending.");
                }
                if affected == brd {
                    body.push_str(&format!("\n\n{conclusion}"));
                }
                let content=note(json!({"id":"BRD-CLASS","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Discussion"}),&body).unwrap();
                let mut units = assessment_values(&content, src, fact);
                units[2] = json!({"unit_id":3,"classification":"unknown","rationale":"Open.","evidence":[]});
                if affected == brd {
                    let meta = workspace::parse_note(&w.read(&answered).unwrap())
                        .unwrap()
                        .0;
                    units[3]["evidence"] = json!([{"path":asset,"line":fixture_line(&w.read(asset).unwrap(),conclusion)}]);
                    units[3]["applies_decisions"] = json!([meta["id"]]);
                    if protocol == Protocol::Responses {
                        for unit in &mut units.as_array_mut().unwrap()[..3] {
                            unit["applies_decisions"] = Value::Null;
                        }
                    }
                }
                q.lock().unwrap().extend([
                    reply(
                        "write_draft",
                        json!({"target":brd,"base_ref":base,"content":content,"citations":pins}),
                    ),
                    reply(
                        "submit_grounding_review",
                        json!({"checked_sources":sources,"assessments":units,"findings":[]}),
                    ),
                    done(),
                ]);
                let _ = json_chat(&w)
                    .args(["--session", &id, "--preview-drafts", "Save draft"])
                    .output()
                    .await
                    .unwrap();
                assert!(
                    load().draft_preview.is_some(),
                    "{affected} {version} {:?}",
                    chat_receipts(&load())
                        .into_iter()
                        .rev()
                        .take(2)
                        .collect::<Vec<_>>()
                );
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
                let result = chat_receipts(&load()).pop().unwrap();
                assert_eq!(result["status"], "saved", "{result}");
                assert_eq!(result["review"], "supported");
                assert_eq!(result["readiness"], "partial");
                assert_eq!(result["document"]["version"], version);
                base = result["document"]["ref"].clone();
                let saved = workspace::parse_note(&w.read(brd).unwrap()).unwrap().0;
                let rows = saved["pending_decisions"].as_array().unwrap();
                assert_eq!(rows.len(), 1);
                assert_eq!(
                    rows[0]["question_sha256"],
                    hash(w.read(&open).unwrap().as_bytes())
                );
                assert!(!load().questions[0].resolved && load().questions[1].resolved);
            }
            q.lock()
                .unwrap()
                .extend([reply("read", json!({"target":brd})), done()]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Read the latest BRD"])
                .output()
                .await
                .unwrap();
            let base = chat_receipts(&load()).last().unwrap()["source_ref"].clone();
            // First advisory child may inherit its verified BRD's published scope.
            let plan = "09_Operations/PLAN-TEST.md";
            let content=note(json!({"id":"PLAN-TEST","type":"delivery_plan","doc_status":"draft","language":w.language().unwrap(),"title":"Discussion","advisory_only":true,"parents":[base]}),&format!("# Discussion\n\n{fact}\n\nAutomatic waitlist? Pending. [[{open}]]\n\n{conclusion}")).unwrap();
            let plan_pins = vec![
                pins[0].clone(),
                pins[1].clone(),
                json!({"decision_ref":publication["decisions"][0]["decision_ref"]}),
                json!({"source_ref":base,"start_line":1,"end_line":w.read(brd).unwrap().lines().count()}),
            ];
            let mut units = assessment_values(&content, src, fact);
            units[2] =
                json!({"unit_id":3,"classification":"unknown","rationale":"Open.","evidence":[]});
            units[3]["evidence"] =
                json!([{"path":asset,"line":fixture_line(&w.read(asset).unwrap(),conclusion)}]);
            units[3]["applies_decisions"] =
                json!([workspace::parse_note(&w.read(&answered).unwrap())
                    .unwrap()
                    .0["id"]]);
            if protocol == Protocol::Responses {
                for u in &mut units.as_array_mut().unwrap()[..3] {
                    u["applies_decisions"] = Value::Null;
                }
            }
            q.lock().unwrap().push_back(reply(
                "write_draft",
                json!({"target":plan,"base_ref":null,"content":content,"citations":plan_pins}),
            ));
            if affected == brd {
                sources.push(brd);
                q.lock().unwrap().push_back(reply(
                    "submit_grounding_review",
                    json!({"checked_sources":sources,"assessments":units,"findings":[]}),
                ));
            }
            q.lock().unwrap().push_back(done());
            let _ = json_chat(&w)
                .args(["--session", &id, "--preview-drafts", "Save plan"])
                .output()
                .await
                .unwrap();
            if affected == brd {
                assert!(
                    load().draft_preview.is_some(),
                    "{:?}",
                    chat_receipts(&load())
                        .iter()
                        .rev()
                        .take(2)
                        .collect::<Vec<_>>()
                );
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
                let result = chat_receipts(&load()).pop().unwrap();
                assert_eq!(result["status"], "saved", "{result}");
                assert_eq!(result["readiness"], "partial");
            } else {
                assert!(load().draft_preview.is_none());
                let result = chat_receipts(&load()).pop().unwrap();
                assert!(
                    result.to_string().contains("outside the target scope"),
                    "{result}"
                );
            }
            // A later publication must show the deferred scope that its
            // receipt will still report, even after a prior confirmation.
            q.lock().unwrap().extend([ask("Export?", affected), done()]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Export"])
                .output()
                .await
                .unwrap();
            let _ = respond(
                &w,
                &id,
                json!({"action":"text","question":load().questions[2].path,"text":"CSV"}),
            )
            .output()
            .await
            .unwrap();
            let key = chat_receipts(&load()).pop().unwrap()["answers"]["q"]["answer_ref"].clone();
            let next = json!({"kind":"decision","scope":"Export","conclusion":"CSV","answer_refs":[key],"affected":[affected]});
            q.lock().unwrap().extend([
                reply(
                    "propose_decision",
                    json!({"title":"Export","decisions":[next],"unresolved":[]}),
                ),
                done(),
            ]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Publish export decision"])
                .output()
                .await
                .unwrap();
            assert!(
                load()
                    .confirmation_text()
                    .unwrap()
                    .contains("Automatic waitlist?")
            );
            let _ = respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap();
            let receipt = chat_receipts(&load()).pop().unwrap();
            assert_eq!(receipt["status"], "published", "{receipt}");
            assert_eq!(
                receipt["unresolved_questions"],
                publication["unresolved_questions"]
            );
            assert!(
                w.read(receipt["document"]["path"].as_str().unwrap())
                    .unwrap()
                    .contains("Automatic waitlist?")
            );
            server.abort();
        }
    }
}

#[tokio::test]
async fn later_impact_does_not_rewrite_a_parent_or_require_a_new_hold() {
    for (protocol, mode) in [Protocol::Responses, Protocol::ChatCompletions]
        .into_iter()
        .flat_map(|p| ["resume", "fresh", "unanswered", "withdrawn"].map(|mode| (p.clone(), mode)))
    {
        let (_dir, w) = fixture();
        let src = "01_Sources/Assets/request.md";
        let brd = "04_Requirements/BRD-FIRST.md";
        let prd = "04_Requirements/PRD-FIRST.md";
        let fact = "Display the identifier on first print.";
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let done = || fixture_reply(&protocol, "done", vec![]);
        let (url, q, _, server) = server(vec![reply("read", json!({"target":src})), done()]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        json_chat(&w).arg("Read the brief").output().await.unwrap();
        let mut id = store.sessions().unwrap()[0].0.clone();
        let load = |key: &str| store.load::<Session>(key).unwrap();
        let mut pins = vec![
            json!({"source_ref":chat_receipts(&load(&id))[0]["source_ref"],"start_line":1,"end_line":1}),
        ];
        let mut meta = json!({"id":"BRD-FIRST","type":"brd","title":"First print","language":w.language().unwrap(),"doc_status":"draft"});
        let mut sources = vec![src];
        let mut parent = None;
        for path in [brd, prd] {
            let content = note(meta.clone(), &format!("# Print\n\n{fact}")).unwrap();
            q.lock().unwrap().extend([
                reply("write_draft",json!({"target":path,"base_ref":null,"content":content,"citations":pins})),
                reply("submit_grounding_review",json!({"checked_sources":sources,"assessments":assessment_values(&content,src,fact),"findings":[]})),
                done()]);
            json_chat(&w)
                .args(["--session", &id, "Draft only first print"])
                .output()
                .await
                .unwrap();
            if load(&id).draft_preview.is_some() {
                respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
            }
            let result = chat_receipts(&load(&id)).pop().unwrap();
            assert_eq!(
                result["status"],
                "saved",
                "{path} {:?}",
                chat_receipts(&load(&id))
                    .iter()
                    .rev()
                    .take(2)
                    .collect::<Vec<_>>()
            );
            if path == prd {
                assert_eq!(parent, Some(w.read(brd).unwrap()));
                let session = load(&id);
                let packet = &session.draft_reviews.last().unwrap().packet;
                assert_eq!(
                    packet.task_request.as_deref(),
                    Some("Draft only first print")
                );
                assert_eq!(packet.impact_only.len(), usize::from(mode != "withdrawn"));
                assert!(packet.plan_holds.is_empty());
                if mode == "resume" {
                    let h = session.handoff(&w).unwrap();
                    assert_eq!(h["new_save_count"], 1);
                    assert_eq!(h["open_or_unverified"], 0);
                    assert_eq!(h["documents"][brd]["relation"], "input");
                }
                assert!(!w.read(prd).unwrap().contains("QUESTION-"));
                // Chat -> fresh native submission with no conversational task.
                let submit = |out: std::process::Output| {
                    assert!(out.status.success(), "{out:?}");
                    serde_json::from_slice::<Value>(
                        out.stdout
                            .trim_ascii()
                            .rsplit(|b| *b == b'\n')
                            .next()
                            .unwrap(),
                    )
                    .unwrap()["submission"]
                        .clone()
                };
                let snapshot = store.sessions().unwrap();
                let current = submit(
                    json_chat(&w)
                        .args([
                            "--submit",
                            &json!({"name":"read","arguments":{"target":prd}}).to_string(),
                        ])
                        .output()
                        .await
                        .unwrap(),
                );
                let native = store
                    .sessions()
                    .unwrap()
                    .into_iter()
                    .find(|(k, _)| !snapshot.iter().any(|(old, _)| k == old))
                    .unwrap()
                    .0;
                let mut args = json!({"target":prd,"base_ref":current["source_ref"],"metadata":{},"content":workspace::parse_note(&content).unwrap().1});
                let native_request = |name: &str, args: &Value| {
                    let mut cmd = json_chat(&w);
                    cmd.args([
                        "--session",
                        &native,
                        "--submit",
                        &json!({"name":name,"arguments":args}).to_string(),
                    ]);
                    cmd
                };
                let same = submit(native_request("write_draft", &args).output().await.unwrap());
                assert_eq!(same["status"], "unchanged", "{same}");
                assert_eq!(same["review"], "supported", "{same}");
                assert_eq!(same["claim_proof"], result["claim_proof"]);
                if mode == "fresh" {
                    // Reading does not import the originating conversation's deferral.
                    let question = packet.impact_only.keys().next().unwrap();
                    let selection = submit(
                        native_request("read", &json!({"target":question}))
                            .output()
                            .await
                            .unwrap(),
                    );
                    args["citations"] = json!({"add":[{"source_ref":selection["source_ref"],"start_line":1,"end_line":selection["range"]["end_line"]}]});
                    let refused =
                        submit(native_request("write_draft", &args).output().await.unwrap());
                    assert_eq!(refused["status"], "rejected", "{refused}");
                    assert!(
                        refused.to_string().contains("explicit deferral"),
                        "{refused}"
                    );
                }
                assert!(load(&native).draft_reviews.is_empty());
                break;
            }
            parent = Some(w.read(brd).unwrap());
            q.lock().unwrap().push_back(reply("ask_clarification",json!({"questions":[{"id":"batch","header":"New scope","question":"Also support batch printing?","affected":[brd,prd]}]})));
            json_chat(&w)
                .args(["--session", &id, "Consider a later extension"])
                .output()
                .await
                .unwrap();
            let question = load(&id).clarification_round[0].clone();
            assert_eq!(load(&id).handoff(&w).unwrap()["pending_operation"], true);
            if mode != "unanswered" {
                q.lock().unwrap().push_back(done());
                respond(&w, &id, json!({"action":"defer","question":question}))
                    .output()
                    .await
                    .unwrap();
                if mode == "withdrawn" {
                    pm_agent::clarification::force_withdrawal::Review::open(&w, &question)
                        .unwrap()
                        .apply(&w, &workspace::WorkspaceLock::acquire(&w).unwrap())
                        .unwrap();
                }
            }
            if mode == "resume" {
                let summary = || load(&id).handoff(&w).unwrap();
                assert_eq!(summary()["questions"]["deferred"], 1);
                atomic_write(&w.path(src).unwrap(), b"Changed input").unwrap();
                q.lock().unwrap().push_back(done());
                assert!(
                    json_chat(&w)
                        .args(["--session", &id, "Explain another project"])
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
                let separate = summary();
                assert_eq!(separate["prior_questions"]["deferred"], 1);
                assert_eq!(separate["open_or_unverified"], 0);
                assert_eq!(
                    separate["documents"][brd]["proof"]["state"],
                    "review_required"
                );
                assert_eq!(separate["documents_to_check"], 0);
                assert_eq!(separate["check"], "no_document_receipts");
                q.lock().unwrap().extend([reply("update_plan",json!({"steps":[{"id":"b","description":"Revise BRD","outputs":[brd],"status":"completed"}]})), done()]);
                assert!(
                    json_chat(&w)
                        .args(["--session", &id, "Amend the previous BRD"])
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
                assert_eq!(summary()["documents_to_check"], 1);
                assert_eq!(summary()["missing_outputs"], json!([brd]));
                atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
            }
            if mode != "resume" {
                q.lock().unwrap().extend([
                    reply("read", json!({"target":src})),
                    reply("read", json!({"target":brd})),
                    done(),
                ]);
                json_chat(&w)
                    .arg("Read first print sources")
                    .output()
                    .await
                    .unwrap();
                id = store
                    .sessions()
                    .unwrap()
                    .into_iter()
                    .find(|(key, _)| key != &id)
                    .unwrap()
                    .0;
                pins[0]["source_ref"] = chat_receipts(&load(&id))[0]["source_ref"].clone();
            } else {
                q.lock()
                    .unwrap()
                    .extend([reply("read", json!({"target":brd})), done()]);
                json_chat(&w)
                    .args(["--session", &id, "Read the parent"])
                    .output()
                    .await
                    .unwrap();
            }
            let r = chat_receipts(&load(&id)).pop().unwrap();
            meta = json!({"id":"PRD-FIRST","type":"prd","title":"First print","parents":[r["source_ref"]],"language":w.language().unwrap(),"doc_status":"draft"});
            pins.push(json!({"source_ref":r["source_ref"],"start_line":1,"end_line":r["range"]["end_line"]}));
            sources.push(brd);
        }
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_conditional_plan_requires_pending_pins() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let brd = "04_Requirements/BRD-CLASS.md";
        let plan = "09_Operations/PLAN-CLASS.md";
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let done = || fixture_reply(&protocol, "done", vec![]);
        let titles = ["Automatic waitlist?", "Delivery order?"];
        let questions=titles.iter().enumerate().map(|(i,t)|json!({"id":i.to_string(),"header":"Enrolment","question":t,"affected":[brd]})).collect::<Vec<_>>();
        let (url, q, traffic, server) = server(vec![
            reply("ask_clarification", json!({"questions":questions})),
            done(),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w)
            .arg("Prepare conditional plan")
            .output()
            .await
            .unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let paths = load().clarification_round;
        let last: Value =
            serde_json::from_str(String::from_utf8_lossy(&out.stdout).lines().last().unwrap())
                .unwrap();
        assert_eq!(last["pending"]["questions"], json!(paths));
        for path in &paths {
            let _ = respond(&w, &id, json!({"action":"defer","question":path}))
                .output()
                .await
                .unwrap();
        }
        let fact = "Use synthetic data for rehearsal.";
        let src = "01_Sources/Assets/rehearsal.md";
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        for p in [src, &paths[0], &paths[1]] {
            q.lock()
                .unwrap()
                .push_back(reply("read", json!({"target":p})));
        }
        q.lock().unwrap().push_back(done());
        let _ = json_chat(&w)
            .args(["--session", &id, "Read evidence and open questions"])
            .output()
            .await
            .unwrap();
        let pins = || {
            chat_receipts(&load()).iter().filter(|v|v["source_ref"].is_string()).map(|v|json!({"source_ref":v["source_ref"],"start_line":1,"end_line":v["range"]["end_line"]})).collect::<Vec<_>>()
        };
        let citations = pins();
        let meta = json!({"id":"BRD-CLASS","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Discussion"});
        let mut base = Value::Null;
        for mode in [
            "missing",
            "invented",
            "unlinked",
            "fabricated",
            "first",
            "revision",
        ] {
            let mut m = meta.clone();
            if mode == "invented" {
                m["pending_decisions"] = json!([]);
            }
            let detail = if mode == "revision" {
                "Rehearsal only."
            } else if mode == "fabricated" {
                "Approved."
            } else {
                "Pending."
            };
            let mut body = format!(
                "# Discussion\n\n{fact}\n\nAutomatic waitlist? {detail} [[{}]]\n\nDelivery order? Pending. [[{}]]",
                paths[0], paths[1]
            );
            if mode == "unlinked" {
                body = body.replace(&format!("[[{}]]", paths[1]), "");
            }
            let content = note(m, &body).unwrap();
            let valid = matches!(mode, "first" | "revision");
            q.lock().unwrap().push_back(reply("write_draft",json!({"target":brd,"base_ref":base,"content":content,"citations":&citations[..if mode=="missing"{2}else{3}]})));
            if valid || mode == "fabricated" {
                let mut review = json!({"checked_sources":[src,paths[0],paths[1]],"assessments":assessment_values(&content,src,fact),"findings":[]});
                for unit in if valid { vec![3, 4] } else { vec![4] } {
                    review["assessments"][unit - 1] = json!({"unit_id":unit,"classification":"unknown","rationale":"Open.","evidence":[]});
                }
                q.lock()
                    .unwrap()
                    .push_back(reply("submit_grounding_review", review));
            }
            q.lock().unwrap().push_back(done());
            let _ = json_chat(&w)
                .args(["--session", &id, "--preview-drafts", mode])
                .output()
                .await
                .unwrap();
            if mode == "fabricated" {
                let last = chat_receipts(&load()).pop().unwrap();
                assert_eq!(last["code"], "review_failed", "{last}");
                assert!(
                    last["reason"]
                        .as_str()
                        .unwrap()
                        .contains("linked scope units [3]")
                );
                assert!(!w.path(brd).unwrap().exists());
                continue;
            }
            if !valid {
                assert_eq!(
                    chat_receipts(&load()).last().unwrap()["status"],
                    "rejected",
                    "{mode}"
                );
                assert!(!w.path(brd).unwrap().exists());
                continue;
            }
            assert!(
                load().draft_preview.is_some(),
                "{mode}: {:?}",
                chat_receipts(&load()).last()
            );
            let _ = respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap();
            let result = chat_receipts(&load()).pop().unwrap();
            assert_eq!(result["status"], "saved", "{mode} {result}");
            assert_eq!(result["readiness"], "partial");
            assert!(
                result["findings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["code"] == "PENDING_DECISIONS")
            );
            let saved = workspace::parse_note(&w.read(brd).unwrap()).unwrap().0;
            assert_eq!(saved["version"], if mode == "first" { 1 } else { 2 });
            for path in &paths {
                assert!(
                    saved["pending_decisions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|row| row["affected_path"] == brd
                            && row["question_sha256"] == hash(w.read(path).unwrap().as_bytes()))
                );
            }
            q.lock()
                .unwrap()
                .extend([reply("read", json!({"target":brd})), done()]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Read current BRD"])
                .output()
                .await
                .unwrap();
            base = pins().pop().unwrap()["source_ref"].clone();
        }
        let sources = [src, brd, &paths[0], &paths[1]];
        let mut citations = citations;
        citations.insert(1, pins().pop().unwrap());
        // B88/B95: a reference can discuss a subset of work while an
        // independently held question remains open. It cannot schedule it.
        for mode in ["missing", "assigned", "items", "conditional"] {
            let mut meta = json!({"id":"PLAN-CLASS","title":"Discussion","type":"delivery_plan","language":w.language().unwrap(),"doc_status":"draft","parents":[base],"advisory_only":true});
            if mode == "assigned" {
                meta["owner"] = json!("Alice")
            }
            if mode == "items" {
                meta["items"] = json!([base]);
            }
            if mode == "conditional" {
                meta["planning_refs"] = json!([{"source_ref":base,"description":"這是一項初步的規劃建議，僅供團隊討論工作先後及相依條件；並不代表已指派工作或承諾交付日期。"}]);
            }
            let content=note(meta,&format!("# Discussion\n\n{fact}\n\nAutomatic waitlist? Pending. [[{}]]\n\nDelivery order? Pending. [[{}]]",paths[0],paths[1])).unwrap();
            q.lock().unwrap().push_back(reply("write_draft",json!({"target":plan,"base_ref":null,"content":content,"citations":&citations[..if mode=="missing"{3}else{4}]})));
            if mode == "conditional" {
                let mut review = json!({"checked_sources":sources,"assessments":assessment_values(&content,src,fact),"findings":[]});
                for unit in [3, 4] {
                    review["assessments"][unit - 1] = json!({"unit_id":unit,"classification":"unknown","rationale":"Open.","evidence":[]});
                }
                q.lock()
                    .unwrap()
                    .push_back(reply("submit_grounding_review", review));
            }
            q.lock().unwrap().push_back(done());
            let _ = json_chat(&w)
                .args(["--session", &id, "Save advisory plan"])
                .output()
                .await
                .unwrap();
            if load().draft_preview.is_some() {
                assert_eq!(mode, "conditional");
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
            }
            let result = chat_receipts(&load()).pop().unwrap();
            if mode == "items" {
                assert!(result.to_string().contains("planning_refs"), "{result}");
                assert!(!w.path(plan).unwrap().exists());
            }
            if mode == "conditional" {
                let saved = workspace::parse_note(&w.read(plan).unwrap()).unwrap().0;
                let context = &saved["planning_refs"][0];
                assert_eq!(context["use"], "context_only");
                assert_eq!(context["path"], brd);
                assert_eq!(context["sha256"], hash(w.read(brd).unwrap().as_bytes()));
                assert!(context.get("source_ref").is_none());
                assert_eq!(result["readiness"], "partial");
                assert!(
                    result["findings"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v["code"] == "PENDING_DECISIONS")
                );
            }
            assert_eq!(
                result["status"],
                if mode == "conditional" {
                    "saved"
                } else {
                    "rejected"
                },
                "{mode} {result}"
            );
        }
        // A previously saved empty discussion remains a plan. Reuse its
        // actual base and assess the pending BRD scope on each revision.
        let old_plan = "09_Operations/PLAN-PRIOR.md";
        let mut original = json!({"id":"PLAN-PRIOR","title":"Earlier discussion","type":"plan","language":w.language().unwrap(),"doc_status":"draft","parents":[brd],"items":[]});
        let body = format!(
            "# Discussion\n\n{fact}\n\nAutomatic waitlist? Pending. [[{}]]\n\nDelivery order? Pending. [[{}]]",
            paths[0], paths[1]
        );
        let mut prior_meta = original.clone();
        prior_meta["version"] = json!(1);
        let mut revision = Value::Null;
        for mode in ["new", "scheduled", "missing", "existing"] {
            if mode == "scheduled" {
                atomic_write(
                    &w.path(old_plan).unwrap(),
                    note(prior_meta.clone(), "# Prior").unwrap().as_bytes(),
                )
                .unwrap();
                q.lock()
                    .unwrap()
                    .extend([reply("read", json!({"target":old_plan})), done()]);
                let _ = json_chat(&w)
                    .args(["--session", &id, "Read prior discussion"])
                    .output()
                    .await
                    .unwrap();
                revision = pins().pop().unwrap()["source_ref"].clone();
                original["items"] = json!(["PBI-ALLOCATION"]);
            } else {
                original["items"] = json!([]);
            }
            let mut submit = original.clone();
            submit["parents"] = json!([citations[1]["source_ref"]]);
            let content = note(submit, &body).unwrap();
            q.lock().unwrap().push_back(reply("write_draft",json!({"target":old_plan,"base_ref":revision,"content":content,"citations":&citations[..if mode=="missing"{3}else{4}]})));
            if mode == "existing" {
                let mut review = json!({"checked_sources":sources,"assessments":assessment_values(&content,src,fact),"findings":[]});
                for unit in [3, 4] {
                    review["assessments"][unit - 1] = json!({"unit_id":unit,"classification":"unknown","rationale":"Open.","evidence":[]});
                }
                q.lock()
                    .unwrap()
                    .push_back(reply("submit_grounding_review", review));
            }
            q.lock().unwrap().push_back(done());
            let _ = json_chat(&w)
                .args(["--session", &id, "Review discussion"])
                .output()
                .await
                .unwrap();
            if load().draft_preview.is_some() {
                assert_eq!(mode, "existing");
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
            }
            let result = chat_receipts(&load()).pop().unwrap();
            if mode == "existing" {
                assert_eq!(result["status"], "saved", "{result}");
                let saved = workspace::parse_note(&w.read(old_plan).unwrap()).unwrap().0;
                assert_eq!(saved["version"], 2);
                assert_eq!(saved["type"], "plan");
                assert_eq!(saved["pending_decisions"].as_array().unwrap().len(), 2);
            } else {
                assert_eq!(result["status"], "rejected", "{result}");
                if mode == "new" {
                    assert!(result.to_string().contains("delivery_plan"), "{result}");
                }
            }
        }
        for path in [plan, old_plan] {
            let original = w.read(path).unwrap();
            let (meta, body) = workspace::parse_note(&original).unwrap();
            for change in [
                json!({}),
                json!({"owner":"A"}),
                json!({"sprint":1}),
                json!({"forecast_version":1}),
                json!({"work_packages":[]}),
                json!({"owner":"A","advisory_only":true}),
                json!({"sprint":1,"forecast_version":1}),
            ] {
                let mut edited = meta.clone();
                edited
                    .as_object_mut()
                    .unwrap()
                    .extend(change.as_object().unwrap().clone());
                atomic_write(
                    &w.path(path).unwrap(),
                    note(edited, &body).unwrap().as_bytes(),
                )
                .unwrap();
                let findings = pm_agent::validation::inspect(&w).unwrap();
                assert!(
                    findings.iter().any(|f| f.file == path
                        && f.code == "PENDING_DECISIONS"
                        && f.level == if change == json!({}) { "WARN" } else { "ERROR" }),
                    "{path} {change} {findings:?}"
                );
            }
            atomic_write(&w.path(path).unwrap(), original.as_bytes()).unwrap();
        }
        // Two inherited holds and a new local one coexist on the same draft.
        let evidence = fixture_evidence(&w, src, fact).await;
        let prd = "04_Requirements/PRD-CLASS.md";
        // A later impact notification cannot change the pinned parent. The
        // selected scope still carries both earlier holds and its own question.
        let original_parent = w.read(brd).unwrap();
        q.lock().unwrap().extend([reply("ask_clarification",json!({"questions":[{"id":"extra","header":"Expansion","question":"Add batch processing?","affected":[brd,prd]}]})),done()]);
        let _ = json_chat(&w)
            .args(["--session", &id, "Consider a separate extension"])
            .output()
            .await
            .unwrap();
        let impacted = load().clarification_round[0].clone();
        let _ = respond(&w, &id, json!({"action":"defer","question":impacted}))
            .output()
            .await
            .unwrap();

        q.lock().unwrap().extend([reply("ask_clarification",json!({"questions":[{"id":"local","header":"Access","question":"Check eligibility?","affected":[prd]}]})),done()]);
        let _ = json_chat(&w)
            .args(["--session", &id, "Clarify eligibility"])
            .output()
            .await
            .unwrap();
        let local = load().clarification_round[0].clone();
        let _ = respond(&w, &id, json!({"action":"defer","question":local}))
            .output()
            .await
            .unwrap();
        q.lock().unwrap().extend([
            reply("read", json!({"target":local})),
            reply("read", json!({"target":evidence})),
            done(),
        ]);
        let _ = json_chat(&w)
            .args(["--session", &id, "Read the question"])
            .output()
            .await
            .unwrap();
        let all = pins();
        citations.extend_from_slice(&all[all.len() - 2..]);
        let parent = chat_receipts(&load())
            .into_iter()
            .rev()
            .find(|row| row["document"]["path"] == brd && row["source_ref"].is_string())
            .unwrap();
        let rows = parent["claim_store"]["claims"].as_array().unwrap();
        let fact_ref = rows
            .iter()
            .find(|c| c["line"] == fixture_line(&w.read(brd).unwrap(), fact))
            .unwrap();
        assert!(fact_ref["evidence_ref"].is_string());
        let origin = &fact_ref["original_ranges"][0];
        assert_eq!(origin["path"], src);
        assert_eq!(origin["start_line"], 1);
        assert_eq!(origin["end_line"], 1);
        assert!(origin.get("source_ref").is_none());
        assert!(
            rows.iter()
                .filter(|c| c["classification"] == "unknown")
                .all(|c| c.get("evidence_ref").is_none())
        );
        citations[1] = json!({"evidence_ref":fact_ref["evidence_ref"]});
        let content=note(json!({"id":"PRD-CLASS","title":"Discussion","type":"prd","evidence":[citations.last().unwrap()["source_ref"]],"language":w.language().unwrap(),"doc_status":"draft","parents":[parent["source_ref"]]}),&format!("# Discussion\n\n{fact}\n\nAutomatic waitlist? Pending. [[{}]]\n\nDelivery order? Pending. [[{}]]\n\nCheck eligibility? Pending. [[{local}]]",paths[0],paths[1])).unwrap();
        let mut review = json!({"checked_sources":[src,brd,paths[0],paths[1],local,evidence],"assessments":assessment_values(&content,src,fact),"findings":[]});
        // Under both inherited and local holds the parent assertion is sufficient.
        review["assessments"][1]["evidence"] = json!([{"path":brd,"line":fact_ref["line"]}]);
        for unit in 3..=5 {
            review["assessments"][unit - 1] = json!({"unit_id":unit,"classification":"unknown","rationale":"Open.","evidence":[]});
        }
        let mut base = Value::Null;
        for version in [1, 2] {
            let content = if version == 1 {
                content.clone()
            } else {
                content.replace("Pending.", "Still pending.")
            };
            q.lock().unwrap().extend([
                reply(
                    "write_draft",
                    json!({"target":prd,"base_ref":base,"content":content,"citations":citations}),
                ),
                reply("submit_grounding_review", review.clone()),
                done(),
            ]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Draft product rules"])
                .output()
                .await
                .unwrap();
            if load().draft_preview.is_some() {
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
            }
            let result = chat_receipts(&load()).pop().unwrap();
            assert_eq!(
                result["status"],
                "saved",
                "{:?}",
                chat_receipts(&load())
                    .into_iter()
                    .rev()
                    .take(2)
                    .collect::<Vec<_>>()
            );
            assert_eq!(result["readiness"], "partial");
            let page: Value = serde_json::from_slice(
                &std::fs::read(
                    w.path(result["claim_proof"]["path"].as_str().unwrap())
                        .unwrap(),
                )
                .unwrap(),
            )
            .unwrap();
            let edge = &page["claims"][1]["support"][0];
            assert_eq!(edge["kind"], "upstream");
            assert_eq!(edge["claims"][0]["claim_id"], fact_ref["claim_id"]);
            assert_eq!(edge["origins"][0]["path"], src);
            let saved = workspace::parse_note(&w.read(prd).unwrap()).unwrap().0;
            assert_eq!(saved["version"], version);
            base = result["document"]["ref"].clone();
            let rows = saved["pending_decisions"].as_array().unwrap();
            assert_eq!(w.read(brd).unwrap(), original_parent);
            {
                let frames = traffic.lock().unwrap();
                let last = frames
                    .iter()
                    .rev()
                    .find(|r| {
                        r["tools"][0]
                            .to_string()
                            .contains("submit_grounding_review")
                    })
                    .unwrap();
                let packet: Value = serde_json::from_str(
                    last.get("input")
                        .unwrap_or(&last["messages"])
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|m| m["role"] == "user")
                        .unwrap()["content"]
                        .as_str()
                        .unwrap(),
                )
                .unwrap();
                assert_eq!(
                    packet["impact_only"][&impacted]["sha256"],
                    hash(w.read(&impacted).unwrap().as_bytes())
                );
                assert!(
                    !packet["sources"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|s| s["path"] == impacted)
                );
                assert!(!packet["candidate"].as_str().unwrap().contains(&impacted));
            }
            assert_eq!(rows.len(), 3);
            for row in rows {
                let direct = row["question_sha256"] == hash(w.read(&local).unwrap().as_bytes());
                assert_eq!(row["affected_path"], if direct { prd } else { brd });
            }
            assert!(
                !pm_agent::validation::inspect(&w)
                    .unwrap()
                    .iter()
                    .any(|f| f.file == prd && f.code == "PENDING_DECISIONS" && f.level == "ERROR")
            );
        }
        // Coordinates may be unknown without losing the Question pin. Exercise
        // external edits against actual reviewed documents, including descendants.
        for path in [brd, prd, plan] {
            let raw = w.read(path).unwrap();
            let (mut meta, body) = workspace::parse_note(&raw).unwrap();
            let hold = body.lines().find(|l| l.contains(&paths[0])).unwrap();
            let audit = |m: &Value, b: &str, expected: &str| {
                atomic_write(
                    &w.path(path).unwrap(),
                    note(m.clone(), b).unwrap().as_bytes(),
                )
                .unwrap();
                let findings = pm_agent::validation::inspect(&w).unwrap();
                let levels: Vec<_> = findings
                    .iter()
                    .filter(|f| f.file == path && f.code == "PENDING_DECISIONS")
                    .map(|f| f.level)
                    .collect();
                assert_eq!(levels, [expected], "{path} {findings:?}");
            };
            meta.as_object_mut().unwrap().remove("evidence_ranges");
            audit(&meta, &body, "WARN");
            audit(&meta, &body.replace(hold, ""), "ERROR");
            audit(
                &meta,
                &body.replace(hold, &format!("{hold}\n{hold}")),
                "ERROR",
            );
            let mut changed = meta.clone();
            changed["pending_decisions"][0]["affected_path"] =
                json!("04_Requirements/BRD-OTHER.md");
            audit(&changed, &body, "ERROR");
            meta.as_object_mut().unwrap().remove("pending_decisions");
            audit(&meta, &body, "ERROR");
            meta.as_object_mut().unwrap().remove("sources");
            audit(&meta, &body.replace(hold, ""), "ERROR");
            meta.as_object_mut().unwrap().remove("evidence_paths");
            audit(&meta, "# Discussion", "ERROR");
            // Same path with no recorded proof for this revision is not enough.
            meta["version"] = json!(90);
            atomic_write(
                &w.path(path).unwrap(),
                note(meta, "# Discussion").unwrap().as_bytes(),
            )
            .unwrap();
            assert!(
                !pm_agent::validation::inspect(&w)
                    .unwrap()
                    .iter()
                    .any(|f| f.file == path && f.code == "PENDING_DECISIONS")
            );
            atomic_write(&w.path(path).unwrap(), raw.as_bytes()).unwrap();
        }
        let audit = || {
            pm_agent::validation::inspect(&w)
                .unwrap()
                .into_iter()
                .filter(|f| f.code == "PENDING_DECISIONS" && f.file == brd)
                .map(|f| f.level)
                .collect::<Vec<_>>()
        };
        assert_eq!(audit(), vec!["WARN"]);
        let (original, body) = workspace::parse_note(&w.read(brd).unwrap()).unwrap();
        for defect in [
            "missing",
            "empty",
            "incomplete",
            "duplicate",
            "forged",
            "scope",
            "stale",
        ] {
            let mut m = original.clone();
            match defect {
                "missing" => {
                    m.as_object_mut().unwrap().remove("pending_decisions");
                }
                "empty" => m["pending_decisions"] = json!([]),
                "incomplete" => {
                    m["pending_decisions"].as_array_mut().unwrap().pop();
                }
                "duplicate" => m["pending_decisions"][1] = m["pending_decisions"][0].clone(),
                "forged" => m["pending_decisions"][0]["question_sha256"] = json!("forged"),
                "scope" => {
                    m["pending_decisions"][0]["affected_path"] =
                        json!("04_Requirements/BRD-OTHER.md")
                }
                "stale" => atomic_write(
                    &w.path(&paths[0]).unwrap(),
                    format!("{}\n", w.read(&paths[0]).unwrap()).as_bytes(),
                )
                .unwrap(),
                _ => unreachable!(),
            }
            atomic_write(&w.path(brd).unwrap(), note(m, &body).unwrap().as_bytes()).unwrap();
            assert_eq!(audit(), vec!["ERROR"], "{defect}");
        }
        assert_eq!(
            workspace::parse_note(&w.read(plan).unwrap()).unwrap().0["pending_decisions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(
            load()
                .questions
                .iter()
                .all(|q| q.answer.is_none() && !q.resolved)
        );
        server.abort()
    }
}

// Abort real SQLite transactions after opening the public runtime. No test-only
// runtime paths, fake receipts or provider access during reconciliation.
#[tokio::test]
async fn ordinary_chat_mutation_receipt_and_response_boundaries() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for decision in [false, true] {
            for fault in ["before", "receipt", "response"] {
                let (_dir, w) = fixture();
                let old = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
                let path = old["path"].as_str().unwrap();
                let src = old["citations"][0]["path"].as_str().unwrap();
                let reply =
                    |name, args| fixture_reply(&protocol, "", vec![call(0, "op", name, args)]);
                let done = || fixture_reply(&protocol, "done", vec![]);
                let first = if decision {
                    reply(
                        "ask_clarification",
                        json!({"questions":[{"id":"choice","header":"Reprint","question":"Missing numbers?","affected":[path]}]}),
                    )
                } else {
                    reply("read", json!({"target":src}))
                };
                let (url, q, requests, server) = server(vec![first, done()]).await;
                configure_chat(&w, url, &protocol);
                let db = w.path(".pm-agent/runtime.sqlite3").unwrap();
                let store = store::Store::open(&db).unwrap();
                let _ = json_chat(&w).arg("Prepare").output().await.unwrap();
                let id = store.sessions().unwrap()[0].0.clone();
                let load = || store.load::<Session>(&id).unwrap();
                let (tool, preview) = if decision {
                    let question = load().questions[0].path.clone();
                    let _ = respond(
                        &w,
                        &id,
                        json!({"action":"text","question":&question,"text":"Require number"}),
                    )
                    .output()
                    .await
                    .unwrap();
                    let key = chat_receipts(&load())[0]["answers"]["choice"]["answer_ref"].clone();
                    q.lock().unwrap().push_back(reply("propose_decision",json!({"title":"Printing","decisions":[{"kind":"decision","scope":"Missing numbers?","conclusion":"Require number","answer_refs":[key],"affected":[path]}],"unresolved":[]})));
                    let _ = json_chat(&w)
                        .args(["--session", &id, "Review"])
                        .output()
                        .await
                        .unwrap();
                    assert_eq!(load().status, Status::WaitingApproval);
                    ("propose_decision", None)
                } else {
                    let source = chat_receipts(&load())[0]["source_ref"].clone();
                    let text = w.read(src).unwrap();
                    q.lock().unwrap().extend([reply("write_draft",json!({"target":path,"base_ref":null,"content":old["content"],"citations":[{"source_ref":source,"start_line":1,"end_line":text.lines().count()}]})),reply("submit_grounding_review",json!({"checked_sources":[src],"assessments":assessment_values(old["content"].as_str().unwrap(),src,&text),"findings":[]}))]);
                    let _ = json_chat(&w)
                        .args(["--session", &id, "[preview-drafts] save"])
                        .output()
                        .await
                        .unwrap();
                    ("write_draft", Some(load().draft_preview.unwrap().id))
                };
                let rt = Runtime::open_chat(
                    w.clone(),
                    Config::read(&w.path(".pm-agent/config.toml").unwrap()).unwrap(),
                )
                .await
                .unwrap();
                let mut session = load();
                let approved = if let Some(preview) = preview {
                    rt.confirm_draft(&mut session, &preview).unwrap();
                    None
                } else {
                    let key = session.pending[0].local_id().to_owned();
                    rt.decision(&mut session, true).unwrap();
                    Some(key)
                };
                let sql = rusqlite::Connection::open(&db).unwrap();
                let when = match fault {
                    "before" => format!(
                        "BEFORE INSERT ON ledger WHEN NEW.name='{tool}' AND NEW.status='started'"
                    ),
                    "receipt" => format!(
                        "BEFORE UPDATE ON ledger WHEN NEW.name='{tool}' AND NEW.status='completed'"
                    ),
                    _ => format!(
                        "BEFORE UPDATE ON sessions WHEN json_array_length(NEW.payload,'$.pending')=0 AND EXISTS(SELECT 1 FROM ledger WHERE name='{tool}' AND status='completed')"
                    ),
                };
                sql.execute_batch(&format!("CREATE TRIGGER inject {when} BEGIN SELECT RAISE(ABORT,'injected interruption'); END;")).unwrap();
                let count = requests.lock().unwrap().len();
                q.lock().unwrap().push_back(done());
                let (tx, _rx) = events();
                let outcome = rt
                    .run(&mut session, approved, &tx, &CancellationToken::new())
                    .await;
                drop(rt);
                sql.execute_batch("DROP TRIGGER inject").unwrap();
                let files = || {
                    let mut paths = std::fs::read_dir(w.path("01_Sources/Assets").unwrap())
                        .unwrap()
                        .flatten()
                        .filter(|d| {
                            d.file_name()
                                .to_string_lossy()
                                .starts_with("CLARIFICATION-")
                        })
                        .map(|d| d.path())
                        .collect::<Vec<_>>();
                    if w.path(path).unwrap().exists() {
                        paths.push(w.path(path).unwrap())
                    }
                    paths
                        .into_iter()
                        .map(|p| {
                            (
                                p.clone(),
                                std::fs::read(&p).unwrap(),
                                std::fs::metadata(p).unwrap().modified().unwrap(),
                            )
                        })
                        .collect::<Vec<_>>()
                };
                let actual = files();
                assert_eq!(
                    actual.len(),
                    usize::from(fault != "before"),
                    "{decision} {fault} {outcome:?} {:?}",
                    session.error
                );
                if fault != "before" {
                    assert_eq!(requests.lock().unwrap().len(), count);
                    if fault == "receipt" {
                        assert_eq!(load().status, Status::NeedsReconciliation);
                        let _ = json_chat(&w)
                            .args(["--session", &id])
                            .output()
                            .await
                            .unwrap();
                        assert_eq!(requests.lock().unwrap().len(), count);
                    }
                    let mut cmd = if fault == "receipt" {
                        respond(
                            &w,
                            &id,
                            json!({"action":"reconcile","outcome":"Observed saved file"}),
                        )
                    } else {
                        let mut c = json_chat(&w);
                        c.args(["--session", &id]);
                        c
                    };
                    let out = cmd.output().await.unwrap();
                    assert!(out.status.success(), "{decision} {fault} {out:?}");
                    assert_eq!(files(), actual);
                    assert_eq!(requests.lock().unwrap().len(), count + 1);
                    let results = chat_receipts(&load());
                    assert_eq!(
                        results.last().unwrap()["status"],
                        if fault == "receipt" {
                            "reconciled_by_user"
                        } else if decision {
                            "published"
                        } else {
                            "saved"
                        }
                    );
                }
                server.abort();
            }
        }
    }
}

#[tokio::test]
async fn ordinary_chat_discard_only_before_dispatch() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let (url, _, requests, server) =
            server(vec![fixture_reply(&protocol, "idle", vec![])]).await;
        configure_chat(&w, url, &protocol);
        assert!(
            json_chat(&w)
                .arg("hello")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let mut s = store.load::<Session>(&id).unwrap();
        s.status = Status::Running;
        s.pending.push(Call {
            id: "wire".into(),
            execution_id: Some("queued".into()),
            name: "pm".into(),
            arguments: json!({"command":"intake","args":{}}).to_string(),
        });
        store.save(&id, &s).unwrap();
        let inspect = json_chat(&w)
            .args(["--session", &id, "--inspect"])
            .output()
            .await
            .unwrap();
        let last: Value = serde_json::from_str(
            std::str::from_utf8(&inspect.stdout)
                .unwrap()
                .lines()
                .last()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(last["interaction"]["kind"], "recovery");
        let reply =
            json!({"id":last["interaction"]["id"],"response":{"action":"discard"}}).to_string();
        for once in [true, false] {
            let out = json_chat(&w)
                .args(["--session", &id, "--respond", &reply])
                .output()
                .await
                .unwrap();
            assert_eq!(out.status.success(), once, "{out:?}");
            let saved = store.load::<Session>(&id).unwrap();
            assert!(saved.pending.is_empty());
            assert!(store.calls(&id).unwrap().is_empty());
            assert_eq!(requests.lock().unwrap().len(), 1);
        }
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_question_refs_survive_local_id_reuse() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let target = "04_Requirements/PRD-GROUND.md";
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let ask = |question: &str| {
            reply(
                "ask_clarification",
                json!({"questions":[{"id":"same","header":"Tokens","question":question,"affected":[target]}]}),
            )
        };
        let done = || fixture_reply(&protocol, "done", vec![]);
        let (url, q, _, server) = server(vec![
            ask("Literal token?"),
            done(),
            ask("Second token?"),
            done(),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let _ = json_chat(&w).arg("Tokens").output().await.unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let first = load().questions[0].path.clone();
        let literal = if matches!(protocol, Protocol::Responses) {
            "/defer"
        } else {
            "undecided"
        };
        let _ = respond(
            &w,
            &id,
            json!({"action":"text","question":first,"text":literal}),
        )
        .output()
        .await
        .unwrap();
        let _ = json_chat(&w)
            .args(["--session", &id, "Second"])
            .output()
            .await
            .unwrap();
        let second = load().questions[1].path.clone();
        let _ = respond(&w, &id, json!({"action":"defer","question":second}))
            .output()
            .await
            .unwrap();
        let receipts = chat_receipts(&load());
        let answer = &receipts[0]["answers"]["same"];
        let deferred = &receipts[1]["answers"]["same"];
        assert_ne!(answer["question_ref"], deferred["question_ref"]);
        assert!(deferred["answer_ref"].is_null());
        let valid = json!({"question_ref":deferred["question_ref"],"scope":"Second token?"});
        let saved = store.load::<Value>(&id).unwrap();
        for mode in ["local", "forged", "unpinned", "valid"] {
            let mut snapshot = saved.clone();
            if mode == "unpinned" {
                snapshot["chat"]["answers"][answer["answer_ref"].as_str().unwrap()]
                    .as_object_mut()
                    .unwrap()
                    .remove("pins");
            }
            store.save(&id, &snapshot).unwrap();
            let open = match mode {
                "local" => json!({"question_id":"same","scope":"Second token?"}),
                "forged" => json!({"question_ref":"same","scope":"Second token?"}),
                _ => valid.clone(),
            };
            q.lock().unwrap().push_back(reply("propose_decision",json!({"title":"Tokens","decisions":[{"kind":"decision","scope":"First token","conclusion":format!("Show {literal}"),"answer_refs":[answer["answer_ref"]],"affected":[target]}],"unresolved":[open]})));
            q.lock().unwrap().push_back(done());
            let _ = json_chat(&w)
                .args(["--session", &id, mode])
                .output()
                .await
                .unwrap();
            if mode != "valid" {
                assert_eq!(
                    chat_receipts(&load()).last().unwrap()["status"],
                    "rejected",
                    "{mode}"
                );
                continue;
            }
            assert_eq!(
                load().status,
                Status::WaitingApproval,
                "{:?}",
                chat_receipts(&load()).last()
            );
            let _ = respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap();
            let receipts = chat_receipts(&load());
            let result = receipts.last().unwrap();
            assert_eq!(result["status"], "published", "{result}");
            assert_eq!(result["unresolved_questions"], json!([valid]));
            assert!(
                w.read(result["document"]["path"].as_str().unwrap())
                    .unwrap()
                    .contains(&format!("Show {literal}"))
            );
            assert_eq!(load().questions.len(), 2);
            assert!(load().questions[0].resolved);
            assert!(!load().questions[1].resolved);
        }
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_recovers_deferred_question_from_legacy_call() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let ask = |question: &str| {
            reply(
                "ask_clarification",
                json!({"questions":[{"id":"same","header":"Printing","question":question}]}),
            )
        };
        let done = || fixture_reply(&protocol, "done", vec![]);
        let (url, q, _, server) =
            server(vec![ask("Reprint?"), done(), ask("First print?"), done()]).await;
        configure_chat(&w, url, &protocol);
        let db = w.path(".pm-agent/runtime.sqlite3").unwrap();
        let store = store::Store::open(&db).unwrap();
        let _ = json_chat(&w).arg("Reprint").output().await.unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let _ = respond(
            &w,
            &id,
            json!({"action":"text","question":load().questions[0].path,"text":"Require a number"}),
        )
        .output()
        .await
        .unwrap();
        let _ = json_chat(&w)
            .args(["--session", &id, "Another question"])
            .output()
            .await
            .unwrap();
        let path = load().questions[1].path.clone();
        let _ = respond(&w, &id, json!({"action":"defer","question":path}))
            .output()
            .await
            .unwrap();
        let receipts = chat_receipts(&load());
        let key = &receipts[0]["answers"]["same"]["answer_ref"];
        let expected = &receipts[1]["answers"]["same"]["question_ref"];
        // Recreate the e79b849 capture and journal shape. Only the completed
        // ledger call identifies the original execution behind each local ID.
        let mut legacy = store.load::<Value>(&id).unwrap();
        for a in legacy["chat"]["answers"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            a.as_object_mut().unwrap().remove("question_ref");
            a["question_id"] = json!("same");
        }
        let sql = rusqlite::Connection::open(&db).unwrap();
        assert_eq!(sql.execute("UPDATE ledger SET result=json_remove(result,'$.answers.same.question_ref') WHERE name='ask_clarification'",[]).unwrap(),2);
        for broken in [true, false] {
            let mut snapshot = legacy.clone();
            if broken {
                for a in snapshot["chat"]["answers"]
                    .as_object_mut()
                    .unwrap()
                    .values_mut()
                {
                    if a["kind"] == "deferred" {
                        a["question_id"] = json!("unknown");
                    }
                }
            }
            store.save(&id, &snapshot).unwrap();
            q.lock().unwrap().extend([reply("propose_decision",json!({"title":"Print","decisions":[{"kind":"decision","scope":"Reprint","conclusion":"Require a number","answer_refs":[key],"affected":[]}],"unresolved":[]})),done()]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Summarize"])
                .output()
                .await
                .unwrap();
            if broken {
                assert_eq!(chat_receipts(&load()).last().unwrap()["status"], "rejected");
                continue;
            }
            assert!(load().confirmation_text().unwrap().contains("First print?"));
            let _ = respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap();
            let receipts = chat_receipts(&load());
            let receipt = receipts.last().unwrap();
            assert_eq!(
                receipt["unresolved_questions"],
                json!([{"question_ref":expected,"scope":"First print?"}])
            );
            assert!(
                w.read(receipt["document"]["path"].as_str().unwrap())
                    .unwrap()
                    .contains("First print?")
            );
            assert_eq!(
                workspace::parse_note(&w.read(&path).unwrap()).unwrap().0["workflow_status"],
                "open"
            );
            let persisted = store.load::<Value>(&id).unwrap();
            assert!(
                persisted["chat"]["answers"]
                    .as_object()
                    .unwrap()
                    .values()
                    .any(|a| a["question_ref"] == *expected)
            );
        }
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_transport_after_save_requires_explicit_resume() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let old = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
        let src = old["citations"][0]["path"].as_str().unwrap();
        let path = w.path(old["path"].as_str().unwrap()).unwrap();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "step", name, args)]);
        let done = || fixture_reply(&protocol, "Done", vec![]);
        let (url, q, requests, server) =
            server(vec![reply("read", json!({"target":src})), done()]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        assert!(
            json_chat(&w)
                .arg("Read source")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let read = chat_receipts(&load()).remove(0);
        let failure = |status, message| {
            format!(
                "fixture-http:{status}:{}",
                json!({"error":{"type":"server_error","code":"internal_server_error","message":message}})
            )
        };
        q.lock().unwrap().extend([
            reply("write_draft",json!({"target":old["path"],"base_ref":null,"content":old["content"],"citations":[{"source_ref":read["source_ref"],"start_line":1,"end_line":read["range"]["end_line"]}]})),
            reply("submit_grounding_review",json!({"checked_sources":[src],"assessments":assessment_values(old["content"].as_str().unwrap(),src,&w.read(src).unwrap()),"findings":[]})),
            failure(500,"Post private-value: stream error: stream ID 1; PROTOCOL_ERROR; received from peer"),
            failure(503,"auth_unavailable: no auth available (private-value; last upstream error: PROTOCOL_ERROR)"),
            done()
        ]);
        let _ = json_chat(&w)
            .args(["--session", &id, "--preview-drafts", "Save"])
            .output()
            .await
            .unwrap();
        let approval = respond(&w, &id, json!({"action":"approve"}))
            .output()
            .await
            .unwrap();
        assert!(!approval.status.success());
        let stamp = || std::fs::metadata(&path).unwrap().modified().unwrap();
        let saved = stamp();
        let check = |count, finish| {
            let s = load();
            assert_eq!(s.status, Status::Failed);
            assert_eq!(requests.lock().unwrap().len(), count);
            assert_eq!(chat_receipts(&s)[1]["status"], "saved");
            assert_eq!(s.draft_reviews.len(), 1);
            assert!(!serde_json::to_string(&s).unwrap().contains("private-value"));
            let ledger = s.request_ledger.unwrap();
            assert_eq!(ledger.requests.len(), count);
            assert_eq!(
                ledger
                    .requests
                    .last()
                    .unwrap()
                    .terminal
                    .as_ref()
                    .unwrap()
                    .finish,
                finish
            );
        };
        check(5, "gateway_protocol");
        let resume = || {
            let mut c = json_chat(&w);
            c.args(["--session", &id]);
            c
        };
        let failed = resume().output().await.unwrap();
        assert!(!failed.status.success());
        check(6, "auth_unavailable");
        assert!(!String::from_utf8_lossy(&failed.stdout).contains("private-value"));
        assert!(resume().output().await.unwrap().status.success());
        assert_eq!(stamp(), saved);
        assert_eq!(chat_receipts(&load()).len(), 2);
        let seen = requests.lock().unwrap();
        assert_eq!(seen.len(), 7);
        for body in &seen[4..] {
            assert!(body.to_string().contains("applied_preview"));
        }
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_brd_separates_open_choices_from_unsupported_decisions() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for (fact, choice, unsupported) in [
            (
                "The request came from Operations.",
                "Ownership remains open.",
                "Operations will own the rollout.",
            ),
            (
                "Print the existing booking number.",
                "How to display a missing number remains open.",
                "Printing is prohibited for missing numbers.",
            ),
            (
                "Record waitlist entries.",
                "Whether promotion is automatic remains open.",
                "Automation is excluded from the pilot.",
            ),
        ] {
            let (_dir, w) = fixture();
            let brd = "04_Requirements/BRD-CHOICE.md";
            let src = "01_Sources/Assets/brief.md";
            atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
            let reply =
                |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
            let done = || fixture_reply(&protocol, "Done", vec![]);
            let (url, q, requests, server) =
                server(vec![reply("read", json!({"target":src})), done()]).await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            assert!(
                json_chat(&w)
                    .arg("Read original")
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let pin = chat_receipts(&load())[0]["source_ref"].clone();
            for (line, material) in [(unsupported, false), (unsupported, true), (choice, false)] {
                let open = line == choice;
                let content=note(json!({"id":"BRD-CHOICE","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Discussion"}),&format!("# Discussion\n\n{fact}\n\n{line}")).unwrap();
                let mut assessments = assessment_values(&content, src, fact);
                let mut findings = vec![];
                let (decision, class) = if open {
                    ("supported", "unknown")
                } else {
                    let action = if material {
                        "decision_required"
                    } else {
                        "revision_required"
                    };
                    findings.push(json!({"unit_id":3,"action":action,"reason":"The source does not establish this rule. Leave the choice open."}));
                    (
                        if material {
                            "needs_clarification"
                        } else {
                            "revise_draft"
                        },
                        "unsupported",
                    )
                };
                assessments[2] = json!({"unit_id":3,"classification":class,"evidence":[],"rationale":"No decision is authorized."});
                if material {
                    assessments[2]["evidence"] = json!([{"path":src,"line":1}]);
                }
                q.lock().unwrap().extend([
                    reply("write_draft",json!({"target":brd,"base_ref":null,"content":content,"citations":[{"source_ref":pin,"start_line":1,"end_line":1}]})),
                    reply("submit_grounding_review",json!({"checked_sources":[src],"assessments":assessments,"findings":findings})),done()]);
                let _ = json_chat(&w)
                    .args([
                        "--session",
                        &id,
                        "--preview-drafts",
                        "Draft the supported scope",
                    ])
                    .output()
                    .await
                    .unwrap();
                if open {
                    assert!(load().draft_preview.is_some(), "{:?}", load().error);
                    let before = store.load::<Value>(&id).unwrap();
                    let mut drift = before.clone();
                    drift["chat"]["request_standard"] = json!("earlier-policy");
                    store.save(&id, &drift).unwrap();
                    let count = requests.lock().unwrap().len();
                    let refused = respond(&w, &id, json!({"action":"approve"}))
                        .output()
                        .await
                        .unwrap();
                    assert!(!refused.status.success(), "{refused:?}");
                    assert_eq!(requests.lock().unwrap().len(), count);
                    assert!(!w.path(brd).unwrap().exists());
                    store.save(&id, &before).unwrap();
                    assert!(
                        respond(&w, &id, json!({"action":"approve"}))
                            .output()
                            .await
                            .unwrap()
                            .status
                            .success()
                    );
                }
                let result = chat_receipts(&load()).pop().unwrap();
                assert_eq!(w.path(brd).unwrap().exists(), open, "{result}");
                if open {
                    assert_eq!(result["status"], "saved", "{result}");
                    assert_eq!(result["review"], "supported");
                    assert!(w.read(brd).unwrap().contains(choice));
                    assert_eq!(result["readiness"], "partial");
                    assert!(result["findings"].as_array().unwrap().iter().any(|f| {
                        f["code"] == "CONTEXT"
                            && f["repair"]
                                .as_str()
                                .is_some_and(|r| r.contains("CONTEXT-MAP.md"))
                    }));
                } else {
                    assert_eq!(result["status"], "rejected", "{result}");
                    assert_eq!(
                        result["findings"][0]["action"],
                        if material {
                            "decision_required"
                        } else {
                            "revision_required"
                        }
                    );
                    assert!(result.get("question").is_none());
                    assert!(
                        result.to_string().contains("Leave the choice open"),
                        "{result}"
                    );
                }
                assert_eq!(result["review"], decision);
                assert!(load().questions.is_empty());
            }
            let wire = requests.lock().unwrap();
            let reviewer = instructions(&wire[3]);
            let handoff = include_str!("../../../90_Agent/Evidence-and-Clarification-Policy.md")
                .lines()
                .find(|l| l.starts_with("Before dependent work"))
                .unwrap();
            assert!(instructions(&wire[0]).contains(handoff));
            assert!(instructions(&wire[0]).contains("Before repeating a dependent write, use ask_clarification for the unresolved choice"));
            assert!(reviewer.contains("Do not require an answer just to record an open choice"));
            for line in include_str!("../../resources/prompts/document-standard.md").lines() {
                for req in wire
                    .iter()
                    .filter(|r| !r["tools"].to_string().contains("submit_grounding_review"))
                {
                    assert!(
                        instructions(req).contains(line),
                        "missing author rule: {line}"
                    );
                }
                if !line.starts_with("- ") || line.starts_with("- brd:") {
                    assert!(reviewer.contains(line), "missing reviewer rule: {line}");
                }
            }
            assert!(!reviewer.contains("- pbi:"));
            assert!(!reviewer.contains("Before dependent work"));
            let packet = &load().draft_reviews[0].packet;
            let selected = include_str!("../../resources/prompts/document-standard.md")
                .lines()
                .filter(|line| !line.starts_with("- ") || line.starts_with("- brd:"))
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(
                packet.authoring_sha256,
                Some(workspace::hash(selected.as_bytes()))
            );
            assert_eq!(packet.authoring_version, Some(18));
            let mut stale = packet.clone();
            stale.authoring_version = Some(2);
            assert!(stale.fingerprint().is_err());
            let policy = packet.policy();
            assert!(policy.contains("Document Authoring Standard v18"));
            server.abort();
        }
    }
}

#[tokio::test]
async fn ordinary_chat_evidence_identity_is_not_a_source_or_operation() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let src = "01_Sources/Assets/request.md";
        atomic_write(
            &w.path(src).unwrap(),
            b"Print receipts and preserve bookings.",
        )
        .unwrap();
        register_fixture_source(&w, src);
        let legacy = |id: &str| {
            [
                "--id",
                id,
                "--claim",
                "Print",
                "--source",
                "SRC-REG",
                "--locator",
                "line 1",
            ]
            .map(String::from)
        };
        let bad = tools::run_pm(&w, "evidence", &legacy("SRC-REG"))
            .await
            .unwrap();
        assert_eq!(bad["exit_code"], 2, "{bad}");
        assert!(!w.path("01_Sources/Evidence/SRC-REG.md").unwrap().exists());
        let other = "02_Domain/Moved.md";
        atomic_write(
            &w.path(other).unwrap(),
            note(
                json!({"id":"EVD-BOOK-PRINT-NEED","type":"reference","title":"Existing"}),
                "Existing",
            )
            .unwrap()
            .as_bytes(),
        )
        .unwrap();
        let captured = capture_handler_evidence(&w).await;
        let material = json!({"command":"evidence","args":{"mnemonic":"BOOK-PRINT-NEED","source":"SRC-REG","locator":"line 1","claim":"Print receipts."}});
        let mut second = material.clone();
        second["args"]["claim"] = json!("Preserve bookings.");
        let repo = json!({"command":"evidence","args":{"mnemonic":"TEST","repo":"fixture-service","path":"src/handler.rs","start":1,"end":1,"claim":"Returns true."}});
        let search =
            json!({"scope":"repository","query":"process","filters":{"repo":"fixture-service"}});
        let reply = |id, name, args| fixture_reply(&protocol, "", vec![call(0, id, name, args)]);
        let done = || fixture_reply(&protocol, "done", vec![]);
        let (url, q, requests, server) = server(vec![
            reply("first", "pm", material.clone()),
            reply("other", "pm", second),
            reply("repo", "pm", repo.clone()),
            reply("find", "search", search.clone()),
            reply("list", "search", json!({"scope":"source","query":""})),
            done(),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        assert!(
            json_chat(&w)
                .arg("Capture claims")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let receipts = chat_receipts(&load());
        let wire = requests.lock().unwrap()[0].clone();
        let schema = |name: &str| {
            wire["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.get("function").unwrap_or(t))
                .find(|t| t["name"] == name)
                .unwrap()["parameters"]
                .clone()
        };
        let pm = schema("pm");
        for valid in [&material, &repo] {
            tools::validate_arguments(&pm, valid).unwrap();
        }
        for (key, val) in [("id", "SRC-REG"), ("mnemonic", "EVD-BOOK"), ("path", "bad")] {
            let mut bad = material.clone();
            bad["args"][key] = json!(val);
            assert!(tools::validate_arguments(&pm, &bad).is_err());
        }
        let mut incomplete = repo.clone();
        incomplete["args"].as_object_mut().unwrap().remove("start");
        assert!(tools::validate_arguments(&pm, &incomplete).is_err());
        let mut invalid = search.clone();
        invalid["filters"] = json!({"snapshot_id":"snap"});
        let find = schema("search");
        assert!(tools::validate_arguments(&find, &invalid).is_err());
        let capture = &receipts[3]["items"][0];
        assert_eq!(capture["source_path"], repo["args"]["path"]);
        for (scope, filters) in [
            ("current", json!({"repo":"x"})),
            ("openwiki", json!({"kind":"x"})),
            (
                "source",
                json!({"source_id":"SRC-REG","snapshot_id":"snap"}),
            ),
        ] {
            assert!(
                tools::validate_arguments(
                    &find,
                    &json!({"scope":scope,"query":"a","filters":filters})
                )
                .is_err()
            );
        }
        let mut forbidden = material.clone();
        forbidden["args"]["id"] = json!("SRC-REG");
        let mut stale = capture["locator"].clone();
        stale["sha256"] = json!("0".repeat(64));
        let files = json!({"scope":"source","query":"src/","filters":{"source_id":"REPO-fixture-service","snapshot_id":capture["snapshot_id"]}});
        tools::validate_arguments(&find, &files).unwrap();
        for (i, expected) in [
            "EVD-BOOK-PRINT-NEED-02",
            "EVD-BOOK-PRINT-NEED-03",
            "EVD-TEST-02",
        ]
        .iter()
        .enumerate()
        {
            let r = &receipts[i]["result"];
            assert_eq!(r["id"], *expected, "{r}");
            assert_eq!(
                r["locator"]["path"],
                format!("01_Sources/Evidence/{expected}.md")
            );
        }
        for (i, item) in [&receipts[0]["result"], capture, &receipts[4]["items"][0]]
            .into_iter()
            .enumerate()
        {
            let args = json!({"target":item["locator"]});
            tools::validate_arguments(&schema("read"), &args).unwrap();
            q.lock()
                .unwrap()
                .push_back(reply(["evidence", "code", "registered"][i], "read", args));
        }
        q.lock().unwrap().extend([
            reply("files", "search", files),
            reply("wrong", "search", invalid),
            reply("forged","pm",forbidden),
            reply("stale","read",json!({"target":stale})),
            reply("draft","write_draft",json!({"target":"02_Domain/Bypass.md","base_ref":null,"content":note(json!({"type":"evidence","id":"EVD-X","language":"en","doc_status":"draft","title":"Bypass"}),"# Bypass").unwrap(),"citations":[]})),
            done(),
        ]);
        assert!(
            json_chat(&w)
                .args(["--session", &id, "Read exact results"])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let results = chat_receipts(&load());
        for r in &results[5..8] {
            assert_eq!(r["status"], "ok", "{r}");
        }
        assert_eq!(results[8]["items"][0]["locator"], capture["locator"]);
        for r in &results[9..13] {
            assert_eq!(r["status"], "rejected", "{r}");
        }
        assert!(
            results[12].to_string().contains("mnemonic"),
            "{}",
            results[12]
        );
        assert!(!w.path("02_Domain/Bypass.md").unwrap().exists());
        assert!(!w.path("01_Sources/Evidence/SRC-REG.md").unwrap().exists());
        let mut session = load();
        let original = &store.calls(&id).unwrap()[0];
        session.pending.push(Call {
            id: "first".into(),
            execution_id: Some(original.call_id.clone()),
            name: "pm".into(),
            arguments: original.arguments.clone(),
        });
        session.status = Status::Running;
        store.save(&id, &session).unwrap();
        q.lock().unwrap().push_back(done());
        let out = json_chat(&w)
            .args(["--session", &id])
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(chat_receipts(&load()).last(), Some(&receipts[0]));
        assert!(
            !w.path("01_Sources/Evidence/EVD-BOOK-PRINT-NEED-04.md")
                .unwrap()
                .exists()
        );
        assert_eq!(
            tools::run_pm(&w, "coverage", &[]).await.unwrap()["exit_code"],
            0
        );
        assert_eq!(
            tools::run_pm(&w, "trace", &["SRC-REG".into()])
                .await
                .unwrap()["exit_code"],
            0
        );
        drop(captured);
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_report_namespace_and_registration_drift() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for view_first in [false, true] {
            let (_dir, w) = fixture();
            let _repo = capture_handler_evidence(&w).await;
            let src = "01_Sources/Assets/brief.md";
            atomic_write(&w.path(src).unwrap(), b"Observed").unwrap();
            register_fixture_source(&w, src);
            let report = "90_Agent/Reports/Status-Report.md";
            let managed = "01_Sources/Evidence/REPORT-STATUS.md";
            let id = "REPORT-STATUS";
            for view in [view_first, !view_first] {
                let args = [
                    "--id",
                    id,
                    "--source",
                    "SRC-REG",
                    "--locator",
                    "line 1",
                    "--claim",
                    "Observed",
                ]
                .map(String::from);
                let result = if view {
                    tools::run_pm(&w, "status", &[]).await
                } else {
                    tools::run_pm(&w, "evidence", &args).await
                }
                .unwrap();
                assert_eq!(result["exit_code"], 0, "{result}");
            }
            let reply =
                |key, name, args| fixture_reply(&protocol, "", vec![call(0, key, name, args)]);
            let done = || fixture_reply(&protocol, "done", vec![]);
            let (url, q, requests, server) = server(vec![
                reply("find", "search", json!({"scope":"current","query":id})),
                done(),
            ])
            .await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            assert!(
                json_chat(&w)
                    .arg("Find records")
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            let sid = store.sessions().unwrap()[0].0.clone();
            let results = || chat_receipts(&store.load::<Session>(&sid).unwrap());
            let rows = results()[0]["items"].as_array().unwrap().clone();
            assert_eq!(rows.iter().filter(|r| r["id"] == id).count(), 1);
            let view = rows.iter().find(|r| r["path"] == report).unwrap();
            assert!(view["id"].is_null());
            assert_eq!(view["view_id"], id);
            let reg = w
                .path("03_Systems/Repositories/REPO-fixture-service.md")
                .unwrap();
            let (mut m, b) =
                pm_agent::workspace::parse_note(&std::fs::read_to_string(&reg).unwrap()).unwrap();
            m["repo_id"] = json!("other");
            atomic_write(&reg, note(m, &b).unwrap().as_bytes()).unwrap();
            q.lock().unwrap().extend([
                reply("view","read",json!({"target":view["locator"]})),
                reply("managed","read",json!({"target":id})),
                reply("ev","pm",json!({"command":"evidence","args":{"mnemonic":"DRIFT","claim":"Returns true.","repo":"fixture-service","path":"src/handler.rs","start":1,"end":1}})),
                reply("repo","search",json!({"scope":"repository","query":"process","filters":{"repo":"fixture-service"}})),
                done()]);
            assert!(
                json_chat(&w)
                    .args(["--session", &sid, "Inspect"])
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            let r = results();
            assert_eq!(r[1]["document"]["path"], report);
            assert!(r[1]["document"]["id"].is_null());
            assert_eq!(r[1]["document"]["view_id"], id);
            assert_eq!(r[2]["document"]["path"], managed);
            assert_eq!(r[2]["document"]["id"], id);
            assert_eq!(r[3]["result"]["exit_code"], 2);
            assert_eq!(r[4]["status"], "rejected");
            assert!(!w.path("01_Sources/Evidence/EVD-DRIFT.md").unwrap().exists());
            assert_eq!(requests.lock().unwrap().len(), 7);
            server.abort();
        }
    }
}

#[tokio::test]
async fn ordinary_chat_coordinate_repair_is_bounded_and_audited() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for mode in [
            "mixed_fields_pin",
            "mixed_fields_gap",
            "mixed_fields_empty",
            "fields_only",
            "mixed_pin",
            "mixed_empty",
            "mixed_rationale",
            "repair",
            "exhaust",
            "partition",
            "merged",
            "disjoint",
        ] {
            let (_dir, w) = fixture();
            let old = grounding_args(&w, "A duration is required.");
            let path = old["path"].as_str().unwrap();
            let src = old["citations"][0]["path"].as_str().unwrap();
            let mixed = mode.starts_with("mixed");
            let sparse = mixed || mode == "fields_only";
            let text = if sparse {
                "Select duration.\nUse integers.\nCheck bounds.\nExcluded."
            } else {
                "Select duration.\r\nUse integers.\r\nCheck bounds."
            };
            atomic_write(&w.path(src).unwrap(), text.as_bytes()).unwrap();
            let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, name, name, args)]);
            let done = || fixture_reply(&protocol, "Done.", vec![]);
            let (url, q, requests, task) =
                server(vec![reply("read", json!({"target":src})), done()]).await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            assert!(
                json_chat(&w)
                    .arg("read")
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let r = chat_receipts(&load())[0]["source_ref"].clone();
            let cite = |a, b| json!({"source_ref":r,"start_line":a,"end_line":b});
            let citations = if sparse {
                json!([cite(1, 1), cite(3, 3)])
            } else if mode == "partition" {
                json!([cite(2, 1), cite(2, 3)])
            } else {
                json!([cite(3, 1)])
            };
            let draft = json!({"target":path,"content":old["content"],"base_ref":null,"citations":citations});
            let span = |a, b| json!({"path":src,"start_line":a,"end_line":b});
            let review = |e: Value, extra: bool| {
                let mut a = assessment_values(old["content"].as_str().unwrap(), src, text);
                a[1]["evidence"] = e;
                if extra {
                    a[1]["unknown_attribute"] = json!("unexpected");
                }
                if matches!(mode, "mixed_empty" | "mixed_fields_empty") {
                    a[0]["classification"] = json!("supported");
                }
                if mode == "mixed_rationale" {
                    a[0]["rationale"] = json!(" ");
                }
                reply(
                    "submit_grounding_review",
                    json!({"checked_sources":[src],"assessments":a,"findings":[]}),
                )
            };
            let bad = || review(json!([span(1, 8), span(2, 9)]), false);
            let valid = || {
                review(
                    if matches!(mode, "disjoint" | "fields_only") {
                        json!([span(1, 1), span(3, 3)])
                    } else {
                        json!([span(2, 1), span(2, 3)])
                    },
                    false,
                )
            };
            q.lock()
                .unwrap()
                .push_back(reply("write_draft", draft.clone()));
            if mode == "fields_only" {
                q.lock()
                    .unwrap()
                    .push_back(review(json!([span(1, 1)]), true));
            } else if matches!(mode, "repair" | "exhaust") {
                q.lock().unwrap().push_back(bad());
            }
            q.lock()
                .unwrap()
                .push_back(if mode.starts_with("mixed_fields") {
                    review(
                        match mode {
                            "mixed_fields_pin" => json!([span(4, 4)]),
                            "mixed_fields_gap" => json!([span(1, 1), span(3, 1)]),
                            _ => json!([span(1, 1)]),
                        },
                        true,
                    )
                } else if mode == "mixed_pin" {
                    review(json!([span(1, 8), span(4, 4)]), false)
                } else if mode == "exhaust" || mixed {
                    bad()
                } else {
                    valid()
                });
            if mixed || mode == "exhaust" {
                q.lock()
                    .unwrap()
                    .push_back(reply("pm", json!({"command":"validate","args":{}})));
            }
            q.lock().unwrap().push_back(done());
            let output = json_chat(&w)
                .args(["--session", &id, "--preview-drafts", "Draft."])
                .output()
                .await
                .unwrap();
            let s = load();
            for req in requests.lock().unwrap().iter() {
                tool_guidance::check(req);
            }
            assert_eq!(
                s.draft_reviews.len(),
                if matches!(mode, "repair" | "exhaust" | "fields_only") {
                    2
                } else {
                    1
                },
                "{mode}: {:?}",
                s.error
            );
            assert!(output.status.success(), "{mode}: {:?}", s.error);
            if mixed || mode == "exhaust" {
                let results = chat_receipts(&s);
                assert_eq!(results[1]["code"], "review_failed");
                let result = &results[1];
                assert_eq!(result["attempts"], if mixed { 1 } else { 2 });
                assert_eq!(result["status"], "rejected");
                assert_eq!(result["outcome"], "not_applied");
                assert_eq!(
                    result["candidate_sha256"],
                    s.draft_reviews[0].candidate_sha256
                );
                let reason = result["reason"].as_str().unwrap();
                assert!(
                    !reason.contains("/continue") && !reason.contains("discard-pending"),
                    "{reason}"
                );
                assert!(reason.contains("independent work"), "{reason}");
                if mixed {
                    assert!(json!(s.draft_reviews[0])["contract_repair"].is_null());
                }
                if mixed && !mode.starts_with("mixed_fields") {
                    assert!(reason.contains("1..8"), "{reason}");
                    assert!(
                        reason.contains(match mode {
                            "mixed_pin" => "4..4",
                            "mixed_empty" => "empty support",
                            _ => "assessment contract",
                        }),
                        "{reason}"
                    );
                }
                assert!(s.draft_preview.is_none());
                assert_eq!(results[2]["status"], "completed");
                assert!(!w.path(path).unwrap().exists());
            } else {
                let a = &s
                    .draft_reviews
                    .last()
                    .unwrap()
                    .review
                    .as_ref()
                    .unwrap()
                    .assessments[1];
                if matches!(mode, "partition" | "disjoint" | "fields_only") {
                    assert_eq!(a.evidence.len(), 2);
                } else {
                    assert_eq!(a.evidence.len(), 1);
                    assert_eq!(a.evidence[0].quote, text);
                }
                assert!(s.draft_preview.is_some(), "{mode}: {:?}", s.error);
                let before = requests.lock().unwrap().len();
                assert!(
                    respond(&w, &id, json!({"action":"approve"}))
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
                assert_eq!(requests.lock().unwrap().len(), before + 1);
                assert!(w.path(path).unwrap().exists());
            }
            task.abort();
        }
    }
}

#[tokio::test]
async fn ordinary_chat_pending_only_keeps_the_actual_question_without_publication() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let targets = json!([
            "04_Requirements/BRD-PILOT.md",
            "09_Operations/PLAN-PILOT.md"
        ]);
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let done = || fixture_reply(&protocol, "done", vec![]);
        let (url,q,_,server)=server(vec![reply("ask_clarification",json!({"questions":[{"id":"q","header":"Pilot","question":"Require eligibility review?","affected":targets}]})),done()]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let _ = json_chat(&w).arg("Plan pilot").output().await.unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let path = load().clarification_round[0].clone();
        let original = w.read(&path).unwrap();
        let _ = respond(
            &w,
            &id,
            json!({"action":"text","question":path,"text":"Still undecided. Document the risk."}),
        )
        .output()
        .await
        .unwrap();
        let capture = chat_receipts(&load()).pop().unwrap()["answers"]["q"].clone();
        for (reference, status) in [
            (json!("q"), "rejected"),
            (capture["question_ref"].clone(), "unresolved"),
            (capture["question_ref"].clone(), "unresolved"),
        ] {
            q.lock().unwrap().extend([reply("propose_decision",json!({"title":"Pilot","decisions":[],"unresolved":[{"question_ref":reference,"scope":"Eligibility"}]})),done()]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Review open issues"])
                .output()
                .await
                .unwrap();
            let s = load();
            let receipt = chat_receipts(&s).pop().unwrap();
            assert_eq!(receipt["status"], status, "{receipt}");
            assert!(s.confirmation_text().is_none());
            assert_eq!(w.read(&path).unwrap(), original);
            assert!(receipt.get("document").is_none());
            if status == "unresolved" {
                assert_eq!(
                    receipt["unresolved_questions"],
                    json!([{"question_ref":reference,"scope":"Require eligibility review?"}])
                );
                assert_eq!(receipt["published"], false);
            }
        }
        // A real text answer can leave the policy open. Neither the planned
        // second target nor the private answer grants a decision to cite.
        let src = "01_Sources/Assets/rehearsal.md";
        let fact = "Use synthetic data for rehearsal.";
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        let sources = [src, &path];
        for source in sources {
            q.lock()
                .unwrap()
                .push_back(reply("read", json!({"target":source})));
        }
        q.lock().unwrap().push_back(done());
        let _ = json_chat(&w)
            .args(["--session", &id, "Read the sources"])
            .output()
            .await
            .unwrap();
        let pins=chat_receipts(&load()).iter().filter(|v|v["source_ref"].is_string()).map(|v|json!({"source_ref":v["source_ref"],"start_line":1,"end_line":v["range"]["end_line"]})).collect::<Vec<_>>();
        let content=note(json!({"id":"BRD-PILOT","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Pilot"}),&format!("# Pilot\n\n{fact}\n\nRequire eligibility review? Pending. [[{path}]]")).unwrap();
        let mut assessments = assessment_values(&content, src, fact);
        *assessments.as_array_mut().unwrap().last_mut().unwrap() = json!({"unit_id":3,"classification":"unknown","rationale":"Policy stays open.","evidence":[]});
        q.lock().unwrap().extend([
            reply(
                "write_draft",
                json!({"target":targets[0],"base_ref":null,"content":content,"citations":pins}),
            ),
            reply(
                "submit_grounding_review",
                json!({"checked_sources":sources,"assessments":assessments,"findings":[]}),
            ),
            done(),
        ]);
        let _ = json_chat(&w)
            .args(["--session", &id, "Document the open issue"])
            .output()
            .await
            .unwrap();
        if load().draft_preview.is_some() {
            let _ = respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap();
        }
        let saved = chat_receipts(&load()).pop().unwrap();
        assert_eq!(
            saved["status"],
            "saved",
            "{:?}",
            chat_receipts(&load())
                .iter()
                .rev()
                .take(2)
                .collect::<Vec<_>>()
        );
        assert_eq!(saved["readiness"], "partial");
        assert_eq!(w.read(&path).unwrap(), original);
        assert!(!w.path(targets[1].as_str().unwrap()).unwrap().exists());
        assert_eq!(load().questions.len(), 1);
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_partial_and_full_share_one_summary_and_recheck_all_targets() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for drift in [false, true] {
            let (_dir, w) = fixture();
            let brd = "04_Requirements/BRD-PILOT.md";
            let plan = "09_Operations/PLAN-PILOT.md";
            let reply =
                |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
            let done = || fixture_reply(&protocol, "done", vec![]);
            let ask = json!({"questions":[
                {"id":"scope","header":"Scope","question":"Pilot and rollout?","affected":[brd,plan]},
                {"id":"data","header":"Data","question":"What data?","affected":[brd]}
            ]});
            let (url, q, _, server) = server(vec![reply("ask_clarification", ask), done()]).await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let _ = json_chat(&w).arg("Plan pilot").output().await.unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let paths = load().clarification_round.clone();
            for (path, text) in paths
                .iter()
                .zip(["Two courses only. Rollout is open.", "Synthetic data."])
            {
                let _ = respond(
                    &w,
                    &id,
                    json!({"action":"text","question":path,"text":text}),
                )
                .output()
                .await
                .unwrap();
            }
            let a = chat_receipts(&load()).pop().unwrap()["answers"].clone();
            let unresolved = json!([{"question_ref":a["scope"]["question_ref"],"scope":"Rollout"}]);
            let summary = "Rehearse two courses with synthetic data.";
            let proposal = json!({"title":"Pilot","decisions":[{"kind":"decision","scope":"Pilot","conclusion":summary,"affected":[plan,brd],"answer_refs":[a["scope"]["answer_ref"],a["data"]["answer_ref"]]}],"unresolved":unresolved});
            q.lock()
                .unwrap()
                .extend([reply("propose_decision", proposal), done()]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Review"])
                .output()
                .await
                .unwrap();
            let preview = load().confirmation_text().unwrap().to_owned();
            if drift {
                atomic_write(&w.path(plan).unwrap(), b"New after preview").unwrap();
            }
            let _ = respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap();
            let s = load();
            let receipt = chat_receipts(&s).pop().unwrap();
            assert_eq!(
                workspace::parse_note(&w.read(&paths[0]).unwrap())
                    .unwrap()
                    .0["workflow_status"],
                "open"
            );
            if drift {
                assert_eq!(receipt["status"], "rejected", "{receipt}");
                assert_eq!(s.questions.len(), 2);
            } else {
                assert_eq!(receipt["status"], "published", "{receipt}");
                assert_eq!(receipt["affected_documents"], json!([brd, plan]));
                assert_eq!(receipt["unresolved_questions"], unresolved);
                let asset = w
                    .read(receipt["document"]["path"].as_str().unwrap())
                    .unwrap();
                assert!(preview.ends_with(&asset));
                assert_eq!(asset.matches(summary).count(), 1);
                assert_eq!(s.questions.len(), 3);
                let receipts = serde_json::to_value(s.clarification_receipts(&w).unwrap()).unwrap();
                let rows = receipts.as_array().unwrap();
                assert_eq!(
                    rows.iter().filter(|r| r["state"] == "published").count(),
                    2,
                    "{rows:?}"
                );
                assert!(rows.iter().any(|r| {
                    r["adoption"].as_array().is_some_and(|items| {
                        items.len() == 2 && items.iter().all(|item| item["state"] != "reflected")
                    })
                }));
            }
            server.abort();
        }
    }
}

#[tokio::test]
async fn ordinary_chat_unverified_answers_are_not_replayed() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for damage in [
            "duplicate",
            "yaml",
            "target",
            "question",
            "source",
            "withdrawn",
        ] {
            let (_dir, w) = fixture();
            let target = if damage == "source" {
                let path = "01_Sources/Notes/SRC-PILOT.md";
                let asset = "01_Sources/Assets/pilot.txt";
                atomic_write(&w.path(asset).unwrap(), b"Original").unwrap();
                let source = note(json!({"type":"source","id":"SRC-PILOT","title":"Pilot","asset":asset,"sha256":workspace::hash(b"Original"),"extraction_status":"text_extracted"}),"# Pilot").unwrap();
                atomic_write(&w.path(path).unwrap(), source.as_bytes()).unwrap();
                path
            } else {
                "04_Requirements/PRD-FUTURE.md"
            };
            let reply =
                |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
            let done = || fixture_reply(&protocol, "Ok", vec![]);
            let ask = json!({"questions":[{"id":"pilot","header":"Pilot","question":"Who may enrol?","affected":[target]}]});
            let (url, q, requests, server) =
                server(vec![reply("ask_clarification", ask), done(), done()]).await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            assert!(
                json_chat(&w)
                    .arg("Review pilot")
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let question = load().questions[0].path.clone();
            let secret = "Residents only (private-75628)";
            assert!(
                respond(
                    &w,
                    &id,
                    json!({"action":"text","question":question,"text":secret})
                )
                .output()
                .await
                .unwrap()
                .status
                .success()
            );
            let original = chat_receipts(&load())[0].clone();
            let key = original["answers"]["pilot"]["answer_ref"].as_str().unwrap();
            let write = |path: &str, text: &str| {
                atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap()
            };
            let other = note(
                json!({"type":"brd","id":"BRD-ELSE","title":"Else","doc_status":"draft"}),
                "# Else",
            )
            .unwrap();
            match damage {
                "withdrawn" => pm_agent::clarification::force_withdrawal::Review::open(&w,&question).unwrap().apply(&w,&workspace::WorkspaceLock::acquire(&w).unwrap()).unwrap(),
                "source" => write(target,&format!("{}\nRevised",w.read(target).unwrap())),
                "target"=>write(target,&note(json!({"type":"prd","id":"PRD-FUTURE","title":"Future","doc_status":"draft"}),"# Future").unwrap()),
                "question"=>write(&question,&format!("{}\nChanged",w.read(&question).unwrap())),
                "duplicate"=>{write("04_Requirements/BRD-A.md",&other);write("04_Requirements/BRD-B.md",&other);}
                _=>write("04_Requirements/BRD-BAD.md","---\ntype: [broken\n---\n# Invalid"),
            }
            let out = json_chat(&w)
                .args(["--session", &id, "Explain a checklist"])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{damage}: {out:?}");
            let wire = requests.lock().unwrap()[2].clone();
            let unavailable = matches!(damage, "duplicate" | "yaml");
            let state = if damage == "withdrawn" {
                "withdrawn"
            } else if unavailable {
                "unavailable"
            } else {
                "stale_or_changed"
            };
            assert!(instructions(&wire).contains(state), "{damage}");
            if damage != "withdrawn" {
                let line: Value = serde_json::from_str(
                    String::from_utf8_lossy(&out.stdout).lines().last().unwrap(),
                )
                .unwrap();
                assert_eq!(line["clarification_receipts"][0]["state"], state);
            }
            assert!(
                !wire.to_string().contains(secret) && !wire.to_string().contains(key),
                "{damage}"
            );
            if unavailable {
                q.lock().unwrap().push_back(done());
                let out = chat_command(std::ffi::OsStr::new(env!("CARGO_BIN_EXE_pm-agent")), &w)
                    .args(["--session", &id, "Explain a milestone"])
                    .output()
                    .await
                    .unwrap();
                assert!(out.status.success(), "{damage}: {out:?}");
                assert!(
                    String::from_utf8_lossy(&out.stderr)
                        .contains("Clarification receipts unavailable")
                );
                assert!(
                    !requests
                        .lock()
                        .unwrap()
                        .last()
                        .unwrap()
                        .to_string()
                        .contains(secret)
                );
            }
            assert_eq!(chat_receipts(&load())[0], original);
            q.lock().unwrap().extend([reply("propose_decision",json!({"title":"Admission","decisions":[{"kind":"decision","affected":[target],"answer_refs":[key],"scope":"Pilot","conclusion":"Residents only"}],"unresolved":[]})),done()]);
            let out = json_chat(&w)
                .args(["--session", &id, "Review proposal"])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{damage}: {out:?}");
            assert_eq!(chat_receipts(&load()).last().unwrap()["status"], "rejected");
            assert!(load().interaction().is_none());
            assert_eq!(
                workspace::parse_note(&w.read(&question).unwrap())
                    .unwrap()
                    .0["workflow_status"],
                if damage == "withdrawn" {
                    "withdrawn"
                } else {
                    "open"
                }
            );
            if unavailable {
                let bad = if damage == "duplicate" {
                    "04_Requirements/BRD-B.md"
                } else {
                    "04_Requirements/BRD-BAD.md"
                };
                std::fs::remove_file(w.path(bad).unwrap()).unwrap();
                q.lock().unwrap().push_back(done());
                let out = json_chat(&w)
                    .args(["--session", &id, "Check again"])
                    .output()
                    .await
                    .unwrap();
                assert!(out.status.success(), "{out:?}");
                let current = requests.lock().unwrap().last().unwrap().clone();
                assert_eq!(current.to_string().matches(secret).count(), 1);
                assert!(instructions(&current).contains(key));
            }
            server.abort();
        }
    }
}

#[tokio::test]
async fn ordinary_chat_denied_proposal_is_private_across_replay() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let path = "05_Backlog/PBI-PRINT.md";
        let initial=note(json!({"type":"pbi","id":"PBI-PRINT","title":"Print","doc_status":"draft","version":1,"language":w.language().unwrap(),"delivery_status":"proposed","work_type":"feature"}),"# Print\n\nAC-01: Print.").unwrap();
        atomic_write(&w.path(path).unwrap(), initial.as_bytes()).unwrap();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let done = || fixture_reply(&protocol, "Recorded", vec![]);
        let (url,q,requests,first_server)=server(vec![reply("ask_clarification",json!({"questions":[{"id":"days","header":"Effort","question":"Expected documentation effort?","affected":[path]}]})),done()]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let _ = json_chat(&w).arg("Estimate").output().await.unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let question = load().questions[0].path.clone();
        let secret = "/expected-days 3";
        assert!(
            respond(
                &w,
                &id,
                json!({"action":"text","question":question,"text":secret})
            )
            .output()
            .await
            .unwrap()
            .status
            .success()
        );
        let key = chat_receipts(&load())[0]["answers"]["days"]["answer_ref"]
            .as_str()
            .unwrap()
            .to_owned();
        q.lock().unwrap().extend([reply("propose_decision",json!({"title":"Sizing","decisions":[{"kind":"estimate","affected":[path],"answer_refs":[key],"scope":"Print","conclusion":secret,"expected_days":3}],"unresolved":[]})),done(),done()]);
        let _ = json_chat(&w)
            .args(["--session", &id, "Review"])
            .output()
            .await
            .unwrap();
        assert_eq!(load().status, Status::WaitingApproval);
        assert!(
            respond(&w, &id, json!({"action":"deny"}))
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        assert!(
            json_chat(&w)
                .args(["--session", &id, "Explain the current state"])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let denied = requests.lock().unwrap().last().unwrap().to_string();
        assert_eq!(denied.matches(secret).count(), 1);
        assert!(denied.contains("denied") && denied.contains("historical_proposal"));
        let original = load().history;
        assert!(
            serde_json::to_string(&original)
                .unwrap()
                .matches(secret)
                .count()
                >= 2
        );
        atomic_write(
            &w.path(path).unwrap(),
            format!("{initial}\nChanged").as_bytes(),
        )
        .unwrap();
        let check = |wire: &Value| {
            assert!(instructions(wire).contains("stale_or_changed"));
            assert!(!wire.to_string().contains(secret) && !wire.to_string().contains(&key));
        };
        assert!(
            json_chat(&w)
                .args(["--session", &id, "Continue"])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        check(requests.lock().unwrap().last().unwrap());
        let other = if matches!(protocol, Protocol::Responses) {
            Protocol::ChatCompletions
        } else {
            Protocol::Responses
        };
        let (url, _, more, portable) = server(vec![
            fixture_reply(&other, "Recorded", vec![]),
            fixture_reply(&other, "Recorded", vec![]),
        ])
        .await;
        configure_chat(&w, url.clone(), &other);
        for compact in [false, true] {
            if compact {
                let mut saved = load();
                for _ in 0..12 {
                    saved
                        .history
                        .push(json!({"role":"assistant","content":"x".repeat(62000)}));
                }
                store.save(&id, &saved).unwrap();
            }
            let mut cmd = json_chat(&w);
            if !compact {
                cmd.args(["--confirm-provider", &url]);
            }
            let out = cmd
                .args(["--session", &id, "Continue"])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            check(more.lock().unwrap().last().unwrap());
            assert!(load().history.starts_with(&original));
        }
        assert!(store.load::<Value>(&id).unwrap()["context_checkpoint"].is_object());
        first_server.abort();
        portable.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_skill_selection_survives_input_and_reopen() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let method = |name: &str| {
            fixture_reply(
                &protocol,
                "",
                vec![call(
                    0,
                    "skill",
                    "read",
                    json!({"target":{"kind":"skill","name":name}}),
                )],
            )
        };
        let done = || fixture_reply(&protocol, "Done", vec![]);
        let ask = fixture_reply(
            &protocol,
            "",
            vec![call(
                0,
                "ask",
                "ask_clarification",
                json!({"questions":[{"id":"q","header":"Pilot","question":"Which group?"}]}),
            )],
        );
        let (url, _, requests, server) = server(vec![
            method("pm-brd"),
            ask,
            done(),
            done(),
            method("pm-prd"),
            done(),
            method("pm-workflow"),
            done(),
            done(),
            done(),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w)
            .arg("Help define the business outcome")
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let first = load();
        let results = chat_receipts(&first);
        assert_eq!(results[0]["status"], "ok", "{results:?}");
        assert!(results[0].get("source_ref").is_none());
        let play = "90_Agent/Playbooks/04-BRD.md";
        let content = w.read(play).unwrap();
        assert!(
            results[0]["skills"]
                .to_string()
                .contains(&workspace::hash(content.as_bytes()))
        );
        let response = || {
            respond(
                &w,
                &id,
                json!({"action":"text","question":first.questions[0].path,"text":"Residents"}),
            )
        };
        atomic_write(
            &w.path(play).unwrap(),
            format!("{content}\nChanged").as_bytes(),
        )
        .unwrap();
        assert!(!response().output().await.unwrap().status.success());
        assert_eq!(
            load().interaction().unwrap().id,
            first.interaction().unwrap().id
        );
        assert_eq!(requests.lock().unwrap().len(), 2);
        atomic_write(&w.path(play).unwrap(), content.as_bytes()).unwrap();
        assert!(response().output().await.unwrap().status.success());
        let mut session = load();
        for _ in 0..12 {
            session
                .history
                .push(json!({"role":"assistant","content":"x".repeat(62000)}));
        }
        store.save(&id, &session).unwrap();
        for text in [
            "Clarify the scope",
            "Work on product behavior",
            "Return to general work",
            "$pm-language Review terminology",
            "Follow up",
        ] {
            let out = json_chat(&w)
                .args(["--session", &id, text])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        }
        assert!(store.load::<Value>(&id).unwrap()["context_checkpoint"].is_object());
        let seen = requests.lock().unwrap();
        assert_eq!(seen.len(), 10);
        for (i, req) in seen.iter().enumerate() {
            tool_guidance::check(req);
            let prompt = instructions(req);
            assert!(
                prompt
                    .contains(include_str!("../../resources/prompts/document-standard.md").trim())
            );
            assert!(prompt.contains("# Project workflow entry point"));
            assert!(!prompt.contains("source_review"));
            assert_eq!(
                prompt.contains("Start with reviewed claims"),
                (1..=4).contains(&i),
                "{i}"
            );
            assert_eq!(
                prompt.contains("Trace causes, impact and numeric targets"),
                (1..=4).contains(&i)
            );
            assert_eq!(
                prompt.contains("Hand off a linked PRD"),
                (5..=6).contains(&i)
            );
            assert_eq!(
                prompt.contains("Identify the context, source terminology"),
                i >= 8
            );
        }
        server.abort()
    }
}

#[tokio::test]
async fn ordinary_chat_skill_registration_is_bounded_and_separate_from_evidence() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        for (name, rules) in [
            ("loop", "requires: [loop]"),
            ("escape", "references: [../../../04_Requirements/BRD.md]"),
            ("broken", "references: [missing.md]"),
            ("shared", "requires: [pm-brd, pm-brd]"),
        ] {
            let path = w.path(&format!(".agents/skills/{name}/SKILL.md")).unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            atomic_write(&path,format!("---\nname: {name}\ndescription: Test method\npm_agent:\n  {rules}\n---\nBody for {name}").as_bytes()).unwrap();
        }
        let mut replies = vec![];
        for name in [
            "shared",
            "loop",
            "escape",
            "broken",
            "missing",
            "90_Agent/Playbooks/04-BRD.md",
        ] {
            let target = if name.contains('/') {
                json!(name)
            } else {
                json!({"kind":"skill","name":name})
            };
            replies.push(fixture_reply(
                &protocol,
                "",
                vec![call(0, name, "read", json!({"target":target}))],
            ));
        }
        replies.push(fixture_reply(&protocol, "Done", vec![]));
        let (url, _, requests, server) = server(replies).await;
        configure_chat(&w, url, &protocol);
        let out = json_chat(&w).arg("Review").output().await.unwrap();
        assert!(out.status.success(), "{out:?}");
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let results = chat_receipts(
            &store
                .load::<Session>(&store.sessions().unwrap()[0].0)
                .unwrap(),
        );
        assert_eq!(results.len(), 6, "{results:?}");
        assert_eq!(results[0]["status"], "ok");
        assert!(
            results[1..]
                .iter()
                .all(|r| r["status"] == "rejected" && r.get("source_ref").is_none()),
            "{results:?}"
        );
        for req in requests.lock().unwrap().iter().skip(1) {
            let prompt = instructions(req);
            assert!(prompt.contains("Body for shared"));
            assert_eq!(
                prompt
                    .matches("Trace causes, impact and numeric targets")
                    .count(),
                1
            );
        }
        server.abort()
    }
}

#[tokio::test]
async fn ordinary_chat_skill_batch_keeps_the_request_methods_until_approval() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for (switches, drift) in [(1, true), (0, true), (2, true), (1, false)] {
            let (_dir, w) = fixture();
            let method = |i, name: &str| {
                call(
                    i,
                    if i == 0 { "method" } else { "second" },
                    "read",
                    json!({"target":{"kind":"skill","name":name}}),
                )
            };
            let (url,q,requests,server)=server(vec![
                fixture_reply(&protocol,"",vec![method(0,"pm-brd")]),
                fixture_reply(&protocol,"",vec![call(0,"ask","ask_clarification",json!({"questions":[{"id":"print","header":"Print","question":"Require a number?","affected":["04_Requirements/PRD-GROUND.md"]}]}))]),
                fixture_reply(&protocol,"Captured",vec![]),
            ]).await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let out = json_chat(&w)
                .arg("Resolve printing")
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let question = load().questions[0].path.clone();
            let out = respond(
                &w,
                &id,
                json!({"action":"text","question":question,"text":"Yes"}),
            )
            .output()
            .await
            .unwrap();
            assert!(out.status.success(), "{out:?}");
            let answers = chat_receipts(&load());
            let answer = &answers.last().unwrap()["answers"]["print"]["answer_ref"];
            let mut batch = vec![];
            if switches > 0 {
                batch.push(method(0, "pm-prd"));
            }
            if switches == 2 {
                batch.push(call(1, "lookup", "read", json!({"target":question})));
                batch.push(method(2, "pm-language"));
            }
            batch.push(call(batch.len(),"proposal","propose_decision",json!({"title":"Printing","decisions":[{"kind":"decision","scope":"Printing","conclusion":"Require a number","answer_refs":[answer],"affected":["04_Requirements/PRD-GROUND.md"]}],"unresolved":[]})));
            q.lock().unwrap().extend([
                fixture_reply(&protocol, "", batch),
                fixture_reply(&protocol, "Published", vec![]),
            ]);
            let out = json_chat(&w)
                .args(["--session", &id, "Publish"])
                .output()
                .await
                .unwrap();
            assert_eq!(load().status, Status::WaitingApproval, "{out:?}");
            let preview = load().interaction().unwrap().id;
            let approve = || respond(&w, &id, json!({"action":"approve"}));
            let mut duplicate = approve();
            let count = requests.lock().unwrap().len();
            assert!(
                instructions(requests.lock().unwrap().last().unwrap())
                    .contains("Start with reviewed claims")
            );
            let assets = || {
                std::fs::read_dir(w.path("01_Sources/Assets").unwrap())
                    .unwrap()
                    .filter(|e| {
                        e.as_ref()
                            .unwrap()
                            .file_name()
                            .to_string_lossy()
                            .starts_with("CLARIFICATION-")
                    })
                    .count()
            };
            assert_eq!(assets(), 0);
            let receipts = chat_receipts(&load());
            let reads = &receipts[2..];
            assert_eq!(reads.len(), if switches == 2 { 3 } else { switches });
            assert!(reads.iter().all(|r| r["status"] == "ok"), "{reads:?}");
            if drift {
                let file = w.path("90_Agent/Playbooks/04-BRD.md").unwrap();
                let original = std::fs::read(&file).unwrap();
                atomic_write(&file, b"Changed method").unwrap();
                let refused = approve().output().await.unwrap();
                assert!(!refused.status.success(), "{switches}: {refused:?}");
                assert_eq!(load().interaction().unwrap().id, preview);
                assert_eq!(requests.lock().unwrap().len(), count);
                assert_eq!(assets(), 0);
                atomic_write(&file, &original).unwrap();
            }
            let out = approve().output().await.unwrap();
            assert!(out.status.success(), "{out:?}");
            assert!(!duplicate.output().await.unwrap().status.success());
            assert_eq!(assets(), 1);
            let reqs = requests.lock().unwrap();
            assert_eq!(reqs.len(), count + 1);
            let prompt = instructions(reqs.last().unwrap());
            assert_eq!(prompt.contains("Start with reviewed claims"), switches == 0);
            assert_eq!(prompt.contains("Hand off a linked PRD"), switches == 1);
            assert_eq!(
                prompt.contains("Identify the context, source terminology"),
                switches == 2
            );
            server.abort()
        }
    }
}

#[tokio::test]
async fn ordinary_chat_publication_binds_only_current_related_answers() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for scenario in ["shared", "disjoint", "before", "during", "current"] {
            let shared = scenario != "disjoint";
            let mixed = matches!(scenario, "before" | "during" | "current");
            let other = "04_Requirements/BRD-OTHER.md";
            let mut reference = Value::Null;
            let a = "04_Requirements/PRD-GROUND.md";
            let (_dir, w) = fixture();
            let reply =
                |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
            let done = || fixture_reply(&protocol, "Done", vec![]);
            let (url, q, _, server) = server(vec![done()]).await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let _ = json_chat(&w)
                .arg("Review two projects")
                .output()
                .await
                .unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let mut proposals = vec![];
            let mut paths = vec![];
            for (name, path) in [
                ("Printing", a),
                (
                    "Other",
                    if shared {
                        a
                    } else {
                        "04_Requirements/BRD-OTHER.md"
                    },
                ),
            ] {
                let targets = if mixed && name == "Other" {
                    vec![path, other]
                } else {
                    vec![path]
                };
                q.lock().unwrap().extend([reply("ask_clarification",json!({"questions":[{"id":"q","header":"Project","question":format!("Allow {name}?"),"affected":targets}]})),done()]);
                let _ = json_chat(&w)
                    .args(["--session", &id, name])
                    .output()
                    .await
                    .unwrap();
                let question = load().clarification_round[0].clone();
                let _ = respond(
                    &w,
                    &id,
                    json!({"action":"text","question":question,"text":"Yes"}),
                )
                .output()
                .await
                .unwrap();
                let capture = chat_receipts(&load()).pop().unwrap()["answers"]["q"].clone();
                reference = capture["question_ref"].clone();
                proposals.push(json!({"title":name,"decisions":[{"kind":"decision","scope":name,"conclusion":format!("Allow {name}"),"answer_refs":[capture["answer_ref"]],"affected":[path]}],"unresolved":[]}));
                paths.push(question);
            }
            if mixed {
                proposals[0]["unresolved"] =
                    json!([{"question_ref":reference,"scope":"Allow Other?"}]);
                let create = || {
                    atomic_write(&w.path(other).unwrap(),note(json!({"type":"brd","id":"BRD-OTHER","title":"Other","language":w.language().unwrap(),"doc_status":"draft","version":1}),"# Other").unwrap().as_bytes()).unwrap()
                };
                if scenario == "before" {
                    create();
                }
                q.lock()
                    .unwrap()
                    .extend([reply("propose_decision", proposals[0].clone()), done()]);
                let _ = json_chat(&w)
                    .args(["--session", &id, "Publish and keep B open"])
                    .output()
                    .await
                    .unwrap();
                if scenario != "before" {
                    assert_eq!(
                        load().status,
                        Status::WaitingApproval,
                        "{:?}",
                        chat_receipts(&load()).last()
                    );
                    if scenario == "during" {
                        create();
                    }
                    let _ = respond(&w, &id, json!({"action":"approve"}))
                        .output()
                        .await
                        .unwrap();
                } else {
                    assert!(load().confirmation_text().is_none());
                }
                let receipt = chat_receipts(&load()).pop().unwrap();
                let published = scenario == "current";
                assert_eq!(
                    receipt["status"] == "published",
                    published,
                    "{scenario} {receipt}"
                );
                assert_eq!(
                    std::fs::read_dir(w.path("01_Sources/Assets").unwrap())
                        .unwrap()
                        .flatten()
                        .any(|p| p.file_name().to_string_lossy().starts_with("CLARIFICATION")),
                    published
                );
                if published {
                    assert_eq!(
                        receipt["unresolved_questions"][0]["question_ref"],
                        reference
                    );
                }
                server.abort();
                continue;
            }
            let file = w.path(&paths[1]).unwrap();
            let before = w.read(&paths[1]).unwrap();
            let change =
                |s: &str| atomic_write(&file, format!("{before}\n{s}").as_bytes()).unwrap();
            change("Edited");
            q.lock().unwrap().extend([
                reply("propose_decision", proposals[1].clone()),
                done(),
                reply("propose_decision", proposals[0].clone()),
                done(),
            ]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Publish B"])
                .output()
                .await
                .unwrap();
            assert_eq!(chat_receipts(&load()).last().unwrap()["status"], "rejected");
            let _ = json_chat(&w)
                .args(["--session", &id, "Publish A"])
                .output()
                .await
                .unwrap();
            if shared {
                assert_eq!(chat_receipts(&load()).last().unwrap()["status"], "rejected");
                assert!(load().confirmation_text().is_none());
                server.abort();
                continue;
            }
            let pending = load();
            assert_eq!(
                pending.status,
                Status::WaitingApproval,
                "{:?}",
                chat_receipts(&pending).last()
            );
            assert!(!pending.confirmation_text().unwrap().contains(&paths[1]));
            change("Changed during confirmation");
            let out = respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            let result = chat_receipts(&load()).pop().unwrap();
            assert_eq!(result["status"], "published", "{result}");
            assert_eq!(result["unresolved_questions"], json!([]));
            assert!(
                !w.read(result["document"]["path"].as_str().unwrap())
                    .unwrap()
                    .contains(&paths[1])
            );
            assert_eq!(
                w.read(&paths[1]).unwrap(),
                format!("{before}\nChanged during confirmation")
            );
            atomic_write(&file, before.as_bytes()).unwrap();
            q.lock()
                .unwrap()
                .push_back(reply("propose_decision", proposals[1].clone()));
            let _ = json_chat(&w)
                .args(["--session", &id, "Review B"])
                .output()
                .await
                .unwrap();
            assert_eq!(load().status, Status::WaitingApproval);
            server.abort()
        }
    }
}

#[tokio::test]
async fn native_document_submission_uses_review_and_receipt() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let old = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
        let path = old["path"].as_str().unwrap();
        let src = old["citations"][0]["path"].as_str().unwrap();
        let (url, q, requests, server) = server(vec![]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let read = |target: &str| json!({"name":"read","arguments":{"target":target}}).to_string();
        let output = |o: std::process::Output| {
            assert!(o.status.success(), "{o:?}");
            let v: Value = serde_json::from_slice(
                o.stdout
                    .trim_ascii()
                    .rsplit(|b| *b == b'\n')
                    .next()
                    .unwrap(),
            )
            .unwrap();
            v["submission"].clone()
        };
        let r = output(
            json_chat(&w)
                .args(["--submit", &read(src)])
                .output()
                .await
                .unwrap(),
        );
        assert!(r["source_ref"].is_string(), "{r}");
        let id = store.sessions().unwrap()[0].0.clone();
        let proposal = json!({"name":"write_draft","arguments":{"target":path,"content":old["content"],"base_ref":null,"citations":[{"source_ref":r["source_ref"],"start_line":1,"end_line":1}]}});
        q.lock().unwrap().push_back(fixture_reply(&protocol,"",vec![call(0,"review","submit_grounding_review",json!({"checked_sources":[src],"assessments":assessment_values(old["content"].as_str().unwrap(),src,w.read(src).unwrap().lines().next().unwrap()),"findings":[]}))]));
        let out = json_chat(&w)
            .args(["--session", &id, "--submit", &proposal.to_string()])
            .output()
            .await
            .unwrap();
        assert!(
            store.load::<Session>(&id).unwrap().draft_preview.is_some(),
            "{out:?}"
        );
        assert!(w.read(path).is_err());
        let save = output(
            respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap(),
        );
        assert_eq!(save["status"], "saved", "{save}");
        let inspect = || async {
            json_chat(&w)
                .args(["--session", &id, "--submit", &read(path)])
                .output()
                .await
        };
        let current = output(inspect().await.unwrap());
        assert!(
            current["claim_store"]["claims"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["evidence_ref"].is_string()),
            "{current}"
        );
        let source = w.read(src).unwrap();
        let check = || store.load::<Session>(&id).unwrap().handoff(&w).unwrap();
        assert_eq!(check()["documents"][path]["proof"]["state"], "current");
        assert_eq!(check()["output_inventory"], "not_enumerated");
        assert!(check()["missing_output_count"].is_null());
        assert_eq!(check()["documents"][path]["latest_submission"], "saved");
        atomic_write(&w.path(src).unwrap(), b"Edited source").unwrap();
        assert_eq!(
            check()["documents"][path]["proof"]["state"],
            "review_required"
        );
        assert_eq!(
            output(inspect().await.unwrap())["claim_store"]["state"],
            "review_required"
        );
        atomic_write(&w.path(src).unwrap(), source.as_bytes()).unwrap();
        let original = w.read(path).unwrap();
        let external = original.replace("1 through 7", "1 through 6");
        assert_ne!(original, external);
        atomic_write(&w.path(path).unwrap(), external.as_bytes()).unwrap();
        assert_eq!(
            output(inspect().await.unwrap())["claim_store"]["state"],
            "review_required"
        );
        atomic_write(&w.path(path).unwrap(), original.as_bytes()).unwrap();
        let reread = output(inspect().await.unwrap());
        assert_eq!(current["claim_store"], reread["claim_store"]);
        let mut repeat = proposal.clone();
        repeat["arguments"]["base_ref"] = reread["source_ref"].clone();
        let same = output(
            json_chat(&w)
                .args(["--session", &id, "--submit", &repeat.to_string()])
                .output()
                .await
                .unwrap(),
        );
        assert_eq!(same["status"], "unchanged", "{same}");
        assert_eq!(same["claim_proof"], save["claim_proof"]);
        // Same content and effective basis across adapters. A new instruction
        // must not consume a review, issue a new receipt, or lower readiness.
        let reply =
            |name, args| fixture_reply(&protocol, "", vec![call(0, "resubmit", name, args)]);
        let done = || fixture_reply(&protocol, "done", vec![]);
        q.lock()
            .unwrap()
            .extend([reply("read", json!({"target":path})), done()]);
        json_chat(&w)
            .arg("Inspect this draft")
            .output()
            .await
            .unwrap();
        let fresh = store
            .sessions()
            .unwrap()
            .into_iter()
            .find(|(key, _)| key != &id)
            .unwrap()
            .0;
        // No preceding save in the submitting session. The ID must bind
        // to this read even if a later catalog would resolve it differently.
        for native in [true, false] {
            for form in ["id", "handle", "path", "mismatch", "missing", "stale"] {
                let snapshot = store.sessions().unwrap();
                let pin = output(
                    json_chat(&w)
                        .args(["--submit", &read(path)])
                        .output()
                        .await
                        .unwrap(),
                );
                let key = store
                    .sessions()
                    .unwrap()
                    .into_iter()
                    .find(|(k, _)| !snapshot.iter().any(|(old, _)| k == old))
                    .unwrap()
                    .0;
                let target = match form {
                    "handle" => pin["source_ref"].clone(),
                    "path" => json!(path),
                    "mismatch" => json!("RISK-OTHER"),
                    _ => pin["document"]["id"].clone(),
                };
                let mut args = json!({"target":target,"base_ref":pin["source_ref"],"metadata":{},"content":pin["editable_content"],"citations":[]});
                if form == "missing" {
                    args["base_ref"] = Value::Null;
                }
                if form == "stale" {
                    atomic_write(&w.path(path).unwrap(), format!("{original}\n").as_bytes())
                        .unwrap();
                }
                let result = if native {
                    output(
                        json_chat(&w)
                            .args([
                                "--session",
                                &key,
                                "--submit",
                                &json!({"name":"write_draft","arguments":args}).to_string(),
                            ])
                            .output()
                            .await
                            .unwrap(),
                    )
                } else {
                    q.lock()
                        .unwrap()
                        .extend([reply("write_draft", args), done()]);
                    assert!(
                        json_chat(&w)
                            .args(["--session", &key, "Revise this document"])
                            .output()
                            .await
                            .unwrap()
                            .status
                            .success()
                    );
                    chat_receipts(&store.load::<Session>(&key).unwrap())
                        .pop()
                        .unwrap()
                };
                assert_eq!(result["status"], "rejected", "{form} {result}");
                let summary = || store.load::<Session>(&key).unwrap().handoff(&w).unwrap();
                let h = summary();
                if matches!(form, "mismatch" | "missing") {
                    assert!(h["documents"].get(path).is_none());
                } else {
                    assert_eq!(
                        h["documents"][path]["effect"], "not_applied",
                        "{native} {form} {h}"
                    );
                    assert_eq!(h["documents_to_check"], 1);
                    assert_eq!(h["check"], "gaps");
                    assert_eq!(h["new_save_count"], 0);
                    if form == "stale" {
                        atomic_write(&w.path(path).unwrap(), original.as_bytes()).unwrap();
                    }
                    if form == "id" {
                        let moved = "04_Requirements/PRD-REASSIGNED.md";
                        let reread = || async {
                            output(
                                json_chat(&w)
                                    .args(["--session", &key, "--submit", &read(path)])
                                    .output()
                                    .await
                                    .unwrap(),
                            )
                        };
                        atomic_write(&w.path(moved).unwrap(), original.as_bytes()).unwrap();
                        assert_eq!(reread().await["source_ref"], pin["source_ref"]);
                        assert_eq!(summary(), h);
                        std::fs::remove_file(w.path(moved).unwrap()).unwrap();
                        assert_eq!(summary(), h);
                        assert_eq!(reread().await["source_ref"], pin["source_ref"]);
                        assert_eq!(summary(), h);
                        std::fs::rename(w.path(path).unwrap(), w.path(moved).unwrap()).unwrap();
                        assert_eq!(summary(), h);
                        std::fs::rename(w.path(moved).unwrap(), w.path(path).unwrap()).unwrap();
                    }
                }
            }
        }
        let latest = || {
            chat_receipts(&store.load::<Session>(&fresh).unwrap())
                .pop()
                .unwrap()
        };
        let inspected = latest();
        assert_eq!(inspected["claim_store"]["state"], "current");
        let args =
            json!({"target":path,"base_ref":inspected["source_ref"],"content":old["content"]});
        q.lock()
            .unwrap()
            .extend([reply("write_draft", args.clone()), done()]);
        json_chat(&w)
            .args(["--session", &fresh, "Keep the same text and sources"])
            .output()
            .await
            .unwrap();
        let unchanged = latest();
        assert_eq!(unchanged["status"], "unchanged", "{unchanged}");
        assert_eq!(unchanged["review"], "supported", "{unchanged}");
        assert_eq!(unchanged["claim_proof"], save["claim_proof"]);
        let observe = || store.load::<Session>(&fresh).unwrap().handoff(&w).unwrap();
        let seen = observe();
        assert_eq!(seen["documents"][path]["effect"], "verified_existing");
        assert_eq!(seen["documents"][path]["sha256"], save["sha256"]);
        assert_eq!(seen["new_save_count"], 0);
        assert_eq!(seen["acceptance"], "not_assessed");
        let plan = || {
            reply(
                "update_plan",
                json!({"steps":[{"id":"a","status":"completed","description":"Amend the risk","outputs":[path]}]}),
            )
        };
        q.lock().unwrap().extend([plan(), done()]);
        assert!(
            json_chat(&w)
                .args(["--session", &fresh, "Amend this Risk."])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let previous = observe();
        assert_eq!(previous["missing_outputs"], json!([path]));
        assert_eq!(previous["documents"][path]["effect"], "prior");
        q.lock().unwrap().extend([
            plan(),
            reply(
                "write_draft",
                json!({"target":path,"base_ref":inspected["source_ref"],"content":args["content"]}),
            ),
            done(),
        ]);
        assert!(
            json_chat(&w)
                .args(["--session", &fresh, "Make the amendment now."])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let unchanged_plan = observe();
        assert_eq!(unchanged_plan["missing_outputs"], json!([path]));
        assert_eq!(
            unchanged_plan["documents"][path]["effect"],
            "verified_existing"
        );
        assert_eq!(unchanged_plan["new_save_count"], 0);
        q.lock().unwrap().extend([done()]);
        assert!(
            json_chat(&w)
                .args(["--session", &fresh, "Explain an unrelated concept."])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        assert_eq!(observe()["check"], "no_document_receipts");

        assert_eq!(unchanged["readiness"], same["readiness"]);
        assert!(
            store
                .load::<Session>(&fresh)
                .unwrap()
                .draft_reviews
                .is_empty()
        );
        for target in [
            save["document"]["id"].clone(),
            json!(path),
            reread["source_ref"].clone(),
        ] {
            for (applied, status, observed) in [
                (false, "rejected", "not_applied"),
                (true, "unchanged", "unchanged"),
            ] {
                let mut command = repeat.clone();
                command["arguments"]["target"] = target.clone();
                if !applied {
                    command["arguments"]["citations"] = json!([]);
                }
                let response = output(
                    json_chat(&w)
                        .args(["--session", &id, "--submit", &command.to_string()])
                        .output()
                        .await
                        .unwrap(),
                );
                assert_eq!(response["status"], status, "{response}");
                let row = &check()["documents"][path];
                assert_eq!(row["latest_submission"], observed);
                assert_eq!(row["sha256"], save["sha256"]);
            }
        }
        let proof = save["claim_proof"]["path"].as_str().unwrap();
        let bytes = std::fs::read(w.path(proof).unwrap()).unwrap();
        let (_portable, copy) = fixture();
        for f in [path, src, proof] {
            atomic_write(
                &copy.path(f).unwrap(),
                &std::fs::read(w.path(f).unwrap()).unwrap(),
            )
            .unwrap();
        }
        configure_chat(&copy, "http://127.0.0.1:1/v1".into(), &protocol);
        let imported = output(
            json_chat(&copy)
                .args(["--submit", &read(path)])
                .output()
                .await
                .unwrap(),
        );
        assert_eq!(imported["claim_store"]["state"], "unverified");
        assert!(!imported.to_string().contains("evidence_ref"));
        assert_eq!(std::fs::read(copy.path(proof).unwrap()).unwrap(), bytes);
        atomic_write(
            &w.path(save["claim_proof"]["path"].as_str().unwrap())
                .unwrap(),
            b"{}",
        )
        .unwrap();
        let stale = output(inspect().await.unwrap());
        assert_eq!(stale["claim_store"]["state"], "review_required");
        assert!(!stale.to_string().contains("evidence_ref"));
        assert_eq!(requests.lock().unwrap().len(), 11 + 6 * 2);
        let mut last = save;
        for (mode, version) in [
            ("identical", 1),
            ("corrupt", 2),
            ("missing", 3),
            ("recreate", 4),
        ] {
            let side = w
                .path(last["claim_proof"]["path"].as_str().unwrap())
                .unwrap();
            let mut request = proposal.clone();
            request["recheck"] = json!(true);
            let heading = format!("# Grounding fixture {mode}");
            if mode != "identical" {
                request["arguments"]["content"] = json!(
                    old["content"]
                        .as_str()
                        .unwrap()
                        .replace("# Grounding fixture", &heading)
                );
            }
            if mode == "recreate" {
                std::fs::remove_file(w.path(path).unwrap()).unwrap();
            } else {
                if mode != "identical" {
                    if mode == "missing" {
                        std::fs::remove_file(side).unwrap();
                    } else {
                        atomic_write(&side, b"{}").unwrap();
                    }
                    let current = w.read(path).unwrap();
                    let prior = current
                        .lines()
                        .find(|l| l.starts_with("# Grounding fixture"))
                        .unwrap();
                    atomic_write(
                        &w.path(path).unwrap(),
                        current.replace(prior, &heading).as_bytes(),
                    )
                    .unwrap();
                }
                request["arguments"]["base_ref"] =
                    output(inspect().await.unwrap())["source_ref"].clone();
            }
            q.lock().unwrap().push_back(fixture_reply(&protocol,"",vec![call(0,"review","submit_grounding_review",json!({"checked_sources":[src],"assessments":assessment_values(request["arguments"]["content"].as_str().unwrap(),src,w.read(src).unwrap().lines().next().unwrap()),"findings":[]}))]));
            let out = json_chat(&w)
                .args(["--session", &id, "--submit", &request.to_string()])
                .output()
                .await
                .unwrap();
            assert!(
                store.load::<Session>(&id).unwrap().draft_preview.is_some(),
                "{mode} {out:?}"
            );
            last = output(
                respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap(),
            );
            assert_eq!(last["document"]["version"], version, "{mode} {last}");
            assert_eq!(check()["documents"][path]["version"], version);
            assert_eq!(check()["documents"][path]["effect"], "saved");
            assert_eq!(
                output(inspect().await.unwrap())["claim_store"]["state"],
                "current"
            );
        }
        server.abort();
    }
}
#[tokio::test]
async fn generated_heading_is_only_context_even_without_pending_questions() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        check_context_ranges(
            protocol.clone(),
            "Integer durations from 1 through 7 are valid.",
            true,
        )
        .await;
        check_context_ranges(protocol, "The rehearsal accepts whole days.", false).await;
    }
    async fn check_context_ranges(protocol: Protocol, fact: &str, numeric: bool) {
        let (_dir, w) = fixture();
        let old = grounding_args(&w, fact);
        let src = old["citations"][0]["path"].as_str().unwrap();
        if !numeric {
            atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        }
        let parent = "04_Requirements/BRD-SOURCE.md";
        let child = "09_Operations/PLAN-CHILD.md";

        let content=note(json!({"id":"BRD-SOURCE","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Discussion"}),&format!("# Discussion\n\n{fact}\n\nOther durations unknown.\n\n{fact}")).unwrap();
        let mut units = assessment_values(&content, src, fact);
        units[2] =
            json!({"unit_id":3,"classification":"unknown","rationale":"Unresolved.","evidence":[]});
        let (url, q, requests, server) = server(vec![]).await;
        configure_chat(&w, url, &protocol);
        let reviewer = |sources: Value, rows: Value| {
            fixture_reply(
                &protocol,
                "",
                vec![call(
                    0,
                    "review",
                    "submit_grounding_review",
                    json!({"checked_sources":sources,"assessments":rows,"findings":[]}),
                )],
            )
        };
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let submit = |id: &str, name: &str, args: Value| {
            let mut cmd = json_chat(&w);
            if !id.is_empty() {
                cmd.args(["--session", id]);
            }
            cmd.args([
                "--submit",
                &json!({"name":name,"arguments":args}).to_string(),
            ]);
            async move {
                let o = cmd.output().await.unwrap();
                serde_json::from_slice::<Value>(
                    o.stdout
                        .trim_ascii()
                        .rsplit(|c| *c == b'\n')
                        .next()
                        .unwrap(),
                )
                .unwrap()["submission"]
                    .clone()
            }
        };
        let r = submit("", "read", json!({"target":src})).await;
        let id = store.sessions().unwrap()[0].0.clone();
        q.lock().unwrap().push_back(reviewer(json!([src]), units));
        let first=submit(&id,"write_draft",json!({"target":parent,"content":content,"base_ref":null,"citations":[{"source_ref":r["source_ref"],"start_line":1,"end_line":1}]})).await;
        assert!(
            store.load::<Session>(&id).unwrap().draft_preview.is_some(),
            "{first}"
        );
        let _ = respond(&w, &id, json!({"action":"approve"}))
            .output()
            .await
            .unwrap();
        let read = submit(&id, "read", json!({"target":parent})).await;
        let body = w.read(parent).unwrap();
        let heading = fixture_line(&body, "# Discussion");
        let child_content=note(json!({"id":"PLAN-CHILD","type":"delivery_plan","advisory_only":true,"doc_status":"draft","language":w.language().unwrap(),"title":"Details","parents":[parent]}),&format!("# Details\n\n{fact}")).unwrap();
        for (a, b, pass) in [
            (0, 0, false),
            (4, 4, false),
            (2, 4, false),
            (2, 6, false),
            (0, 2, true),
        ] {
            if numeric && (a, b) == (2, 4) {
                continue;
            }
            let mut units = assessment_values(&child_content, src, fact);
            units[1]["evidence"] =
                json!([{"path":parent,"start_line":heading+a,"end_line":heading+b}]);
            // Only one interval has a unique eligible line plus context.
            // Even then a repeated invalid assessment must not reach preview.
            let attempts = if (a, b) == (2, 4) { 2 } else { 1 };
            for _ in 0..attempts {
                q.lock()
                    .unwrap()
                    .push_back(reviewer(json!([src, parent]), units.clone()));
            }
            let outcome=submit(&id,"write_draft",json!({"target":child,"base_ref":null,"content":child_content,"citations":[{"source_ref":read["source_ref"],"start_line":heading,"end_line":heading+6},{"source_ref":r["source_ref"],"start_line":1,"end_line":1}]})).await;
            assert_eq!(
                store.load::<Session>(&id).unwrap().draft_preview.is_some(),
                pass,
                "{a}-{b}: {outcome}"
            );
            if pass {
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
                assert!(w.read(child).is_ok());
            } else {
                assert!(w.read(child).is_err());
                if numeric {
                    continue;
                }
                assert_eq!(outcome["attempts"], attempts, "{outcome}");
                assert_eq!(outcome["findings"][0]["unit_id"], 2, "{a}-{b}: {outcome}");
                assert_eq!(
                    outcome["findings"][0]["spans"][0]["inherited_lines"],
                    json!([heading + 2, heading + 6])
                );
            }
        }
        assert_eq!(requests.lock().unwrap().len(), if numeric { 5 } else { 7 });
        server.abort();
    }
}

#[path = "claim_lineage.rs"]
mod claim_lineage;

#[tokio::test]
async fn capacity_confirmation_is_an_explicit_revision_bound_choice() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for mode in ["ordinary", "escalate", "approve", "drift"] {
            let (_dir, w) = fixture();
            let people = "06_Delivery/People.md";
            let original = w.read(people).unwrap().replace(
                "\n\nLeave this",
                "\n| Example | Dev | 1 | PROJECT-NEW | 0.75 | 4 | 0 | 1 | 0 |\n\nLeave this",
            );
            atomic_write(&w.path(people).unwrap(), original.as_bytes()).unwrap();
            let target = "09_Operations/PLAN-CLASS.md";
            let explicit = matches!(mode, "approve" | "drift");
            let mut question = json!({"id":"q","header":"Pilot","question":"Use manual handling?","affected":[target]});
            let mut answer = "Use manual handling for two courses.";
            if explicit {
                question["premise"] = json!("allocation_capacity");
                question["question"] = json!("Confirm current inputs for nominal capacity?");
                answer = "Use these inputs only for this calculation.";
            }
            let reply =
                |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
            let done = || fixture_reply(&protocol, "done", vec![]);
            let (url, q, _, server) = server(vec![
                reply("ask_clarification", json!({"questions":[question]})),
                done(),
            ])
            .await;
            configure_chat(&w, url, &protocol);
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let _ = json_chat(&w).arg("Plan a pilot").output().await.unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let path = load().clarification_round[0].clone();
            let note = w.read(&path).unwrap();
            assert_eq!(note.contains("allocation_request"), explicit);
            assert!(!note.contains("allocation_input_sha256"));
            let _ = respond(
                &w,
                &id,
                json!({"action":"text","question":path,"text":answer}),
            )
            .output()
            .await
            .unwrap();
            let capture = chat_receipts(&load()).pop().unwrap()["answers"]["q"].clone();
            let kind = if mode == "ordinary" {
                "decision"
            } else {
                "allocation_capacity"
            };
            let decision = json!({"kind":kind,"scope":"Pilot","conclusion":answer,"answer_refs":[capture["answer_ref"]],"affected":[target]});
            q.lock().unwrap().extend([
                reply(
                    "propose_decision",
                    json!({"title":"Pilot","decisions":[decision],"unresolved":[]}),
                ),
                done(),
            ]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Publish"])
                .output()
                .await
                .unwrap();
            if mode != "escalate" {
                let preview = load().confirmation_text().unwrap().to_owned();
                assert_eq!(preview.contains("Input revision:"), explicit);
                if explicit {
                    assert!(preview.contains("0.75") && preview.contains(target));
                }
                if mode == "drift" {
                    atomic_write(
                        &w.path(people).unwrap(),
                        original.replace("0.75", "0.50").as_bytes(),
                    )
                    .unwrap();
                }
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
            }
            let result = chat_receipts(&load()).pop().unwrap();
            if matches!(mode, "drift" | "escalate") {
                assert_eq!(result["status"], "rejected", "{result}");
                assert_eq!(w.read(&path).unwrap(), note);
            } else {
                assert_eq!(result["status"], "published", "{result}");
                let asset = w
                    .read(result["document"]["path"].as_str().unwrap())
                    .unwrap();
                assert_eq!(asset.contains("<!-- allocation_capacity/v1:"), explicit);
            }
            server.abort()
        }
    }
}

#[tokio::test]
async fn native_review_has_one_status_per_unit_and_preserves_both_actions() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let old = grounding_args(&w, "Use a timeout of 9 days.\nDeploy to all sites.");
        atomic_write(&w.path(old["citations"][0]["path"].as_str().unwrap()).unwrap(),b"Integer durations from 1 through 7 are valid. Pilot site selection is required for rollout.").unwrap();
        let path = old["path"].as_str().unwrap();
        let src = old["citations"][0]["path"].as_str().unwrap();
        let (url, q, requests, server) = server(vec![]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let submit = |o: std::process::Output| {
            assert!(o.status.success(), "{o:?}");
            serde_json::from_slice::<Value>(
                o.stdout
                    .trim_ascii()
                    .rsplit(|b| *b == b'\n')
                    .next()
                    .unwrap(),
            )
            .unwrap()["submission"]
                .clone()
        };
        let read = submit(
            json_chat(&w)
                .args([
                    "--submit",
                    &json!({"name":"read","arguments":{"target":src}}).to_string(),
                ])
                .output()
                .await
                .unwrap(),
        );
        let id = store.sessions().unwrap()[0].0.clone();
        let request=json!({"name":"write_draft","arguments":{"target":path,"content":old["content"],"base_ref":null,"citations":[{"source_ref":read["source_ref"],"start_line":1,"end_line":1}]}}).to_string();
        let both = json!({"checked_sources":[1],"units":[
          {"unit_id":1,"status":"structural","reason":"Heading only.","evidence":[]},
          {"unit_id":2,"status":"revision_required","reason":{"rule":"evidence","rationale":"The duration exceeds the cited range.","correction":"Use an evidenced duration from 1 through 7."},"evidence":[{"source_id":1,"start_line":1,"end_line":1}]},
          {"unit_id":3,"status":"decision_required","reason":{"rule":"authority","rationale":"The pilot boundary determines scope.","correction":"Confirm the pilot boundary before promising rollout."},"evidence":[{"source_id":1,"start_line":1,"end_line":1}]}
        ]});
        // Send raw argument strings through both transports. An object built
        // with json! cannot represent a duplicate member.
        let mut supported = both.clone();
        for i in [1, 2] {
            supported["units"][i]["status"] = json!("supported");
            supported["units"][i]["reason"] = json!("Confirmed by the pinned source.");
            supported["units"][i]["evidence"] = supported["units"][1]["evidence"].clone();
        }
        let valid = supported.to_string();
        let mut replies = Vec::new();
        for (field, other) in [
            (r#""status":"supported""#, r#""status":"revision_required""#),
            (
                r#""status":"supported""#,
                r#""st\u0061tus":"revision_required""#,
            ),
            (r#""start_line":1"#, r#""start_line":9"#),
            (r#""source_id":1"#, r#""source_id":2"#),
            (r#""reason":"Heading only.""#, r#""reason":"Heading only.""#),
        ] {
            for pair in [format!("{other},{field}"), format!("{field},{other}")] {
                assert!(valid.contains(field));
                replies.push(valid.replacen(field, &pair, 1));
            }
        }
        let units = &supported["units"];
        let issues = &both["units"];
        for (first, last) in [(issues, units), (units, issues)] {
            replies.push(format!(
                r#"{{"checked_sources":[1],"units":{first},"units":{last}}}"#
            ));
        }
        for raw in &replies {
            let mut tool = call(0, "unit", "submit_grounding_review", supported.clone());
            tool["function"]["arguments"] = json!(raw);
            q.lock()
                .unwrap()
                .push_back(fixture_reply(&protocol, "", vec![tool]));
            let result = submit(
                json_chat(&w)
                    .args(["--session", &id, "--submit", &request])
                    .output()
                    .await
                    .unwrap(),
            );
            let session = store.load::<Session>(&id).unwrap();
            let response = session
                .draft_reviews
                .last()
                .unwrap()
                .response
                .as_ref()
                .unwrap();
            assert_eq!(response["calls"][0]["arguments"], *raw);
            assert_eq!(result["attempts"], 1);
            assert!(
                result["reason"]
                    .as_str()
                    .unwrap()
                    .contains("Grounding review Json"),
                "{result}"
            );
            assert_eq!(result["code"], "review_failed", "{result}");
            assert_eq!(result["outcome"], "not_applied");
            assert!(result.get("review").is_none() && w.read(path).is_err());
        }
        for mode in [
            "old",
            "duplicate",
            "structural",
            "unknown",
            "null",
            "foreign",
            "unlocated",
            "invented_request",
            "mixed",
        ] {
            let mut wire = both.clone();
            match mode {
                "old" => {
                    wire = json!({"checked_sources":[1],"assessments":[{"unit_id":2,"classification":"supported","rationale":"Claims support.","evidence":[]}],"findings":[{"unit_id":2,"action":"revision_required","reason":"Conflicting verdict."}]})
                }
                "duplicate" => wire["units"][2]["unit_id"] = json!(2),
                "structural" | "unknown" => wire["units"][1]["status"] = json!(mode),
                "null" => wire["units"][1]["reason"] = Value::Null,
                "foreign" => wire["checked_sources"] = json!([2]),
                "unlocated" => wire["units"][2]["evidence"] = json!([]),
                "invented_request" => {
                    wire["units"][2]["reason"]["request_quote"] = json!("Launch worldwide")
                }
                "mixed" => {}
                _ => unreachable!(),
            }
            q.lock().unwrap().push_back(fixture_reply(
                &protocol,
                "",
                vec![call(0, "unit", "submit_grounding_review", wire)],
            ));
            let result = submit(
                json_chat(&w)
                    .args(["--session", &id, "--submit", &request])
                    .output()
                    .await
                    .unwrap(),
            );
            assert_eq!(result["outcome"], "not_applied", "{mode} {result}");
            assert!(w.read(path).is_err());
            if mode == "mixed" {
                assert_eq!(result["review"], "needs_clarification", "{result}");
                assert_eq!(result["findings"].as_array().unwrap().len(), 2);
                let anchor = &result["findings"][1]["scope_anchor"];
                assert_eq!(anchor["path"], src);
                assert_eq!(anchor["start_line"], 1);
                assert_eq!(
                    anchor["sha256"],
                    workspace::hash(w.read(src).unwrap().as_bytes())
                );
                for (f, u) in result["findings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .zip(&both["units"].as_array().unwrap()[1..])
                {
                    assert_eq!(f["action"], u["status"]);
                    assert_eq!(f["reason"], u["reason"]["rationale"]);
                    assert_eq!(f["rule"], u["reason"]["rule"]);
                    assert_eq!(f["correction"], u["reason"]["correction"]);
                    assert_eq!(f["unit_id"], u["unit_id"]);
                }
            } else {
                assert_eq!(result["code"], "review_failed", "{mode} {result}");
                assert!(result.get("review").is_none());
            }
        }
        assert_eq!(requests.lock().unwrap().len(), 9 + replies.len());
        server.abort();
    }
}

#[tokio::test]
async fn native_revision_reviews_changed_context_only() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let old = grounding_args(&w, "Integers.\nMinimum 1.\nMaximum 7.\nDurations.");
        let path = old["path"].as_str().unwrap();
        let src = old["citations"][0]["path"].as_str().unwrap();
        let (url, q, requests, server) = server(vec![]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let read = |target: &str| json!({"name":"read","arguments":{"target":target}}).to_string();
        let output = |o: std::process::Output| {
            assert!(o.status.success(), "{o:?}");
            let v: Value = serde_json::from_slice(
                o.stdout
                    .trim_ascii()
                    .rsplit(|b| *b == b'\n')
                    .next()
                    .unwrap(),
            )
            .unwrap();
            v["submission"].clone()
        };
        let r = output(
            json_chat(&w)
                .args(["--submit", &read(src)])
                .output()
                .await
                .unwrap(),
        );
        assert!(r["source_ref"].is_string(), "{r}");
        let id = store.sessions().unwrap()[0].0.clone();
        let proposal = json!({"name":"write_draft","arguments":{"target":path,"content":old["content"],"base_ref":null,"citations":[{"source_ref":r["source_ref"],"start_line":1,"end_line":1}]}});
        q.lock().unwrap().push_back(fixture_reply(&protocol,"",vec![call(0,"review","submit_grounding_review",json!({"checked_sources":[src],"assessments":assessment_values(old["content"].as_str().unwrap(),src,w.read(src).unwrap().lines().next().unwrap()),"findings":[]}))]));
        let out = json_chat(&w)
            .args(["--session", &id, "--submit", &proposal.to_string()])
            .output()
            .await
            .unwrap();
        assert!(
            store.load::<Session>(&id).unwrap().draft_preview.is_some(),
            "{out:?}"
        );
        assert!(w.read(path).is_err());
        let save = output(
            respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap(),
        );
        assert_eq!(save["status"], "saved", "{save}");
        let inspect = || async {
            json_chat(&w)
                .args(["--session", &id, "--submit", &read(path)])
                .output()
                .await
        };
        let current = output(inspect().await.unwrap());

        let mut revised = proposal;
        revised["arguments"]["base_ref"] = current["source_ref"].clone();
        let text = old["content"]
            .as_str()
            .unwrap()
            .replace("Durations.", "Valid durations.");
        revised["arguments"]["content"] = json!(text);
        let mut rows = assessment_values(&text, src, &w.read(src).unwrap());
        rows.as_array_mut()
            .unwrap()
            .retain(|r| r["unit_id"] != 2 && r["unit_id"] != 3);
        q.lock().unwrap().push_back(fixture_reply(
            &protocol,
            "",
            vec![call(
                0,
                "second",
                "submit_grounding_review",
                json!({"checked_sources":[src],"assessments":rows,"findings":[]}),
            )],
        ));
        let out = json_chat(&w)
            .args(["--session", &id, "--submit", &revised.to_string()])
            .output()
            .await
            .unwrap();
        assert!(
            store.load::<Session>(&id).unwrap().draft_preview.is_some(),
            "{out:?}"
        );
        let result = output(
            respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap(),
        );
        assert_eq!(result["status"], "saved", "{result}");
        assert_eq!(requests.lock().unwrap().len(), 2);
        let verified = output(inspect().await.unwrap());
        assert_eq!(verified["claim_store"]["state"], "current", "{verified}");
        server.abort();
    }
}

#[tokio::test]
async fn navigation_handles_never_persist_as_markdown_destinations() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let draft = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
        let src = draft["citations"][0]["path"].as_str().unwrap();
        let path = draft["path"].as_str().unwrap();
        let reply =
            |name: &str, args| fixture_reply(&protocol, "", vec![call(0, name, name, args)]);
        let done = || fixture_reply(&protocol, "Done", vec![]);
        let (url, q, requests, server) =
            server(vec![reply("read", json!({"target":src})), done()]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        assert!(
            json_chat(&w)
                .arg("Read")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let id = store.sessions().unwrap()[0].0.clone();
        let last = || {
            chat_receipts(&store.load::<Session>(&id).unwrap())
                .pop()
                .unwrap()
        };
        let r = last()["source_ref"].as_str().unwrap().to_owned();
        let submit = |link: &str| {
            reply(
                "write_draft",
                json!({"target":path,"base_ref":null,"content":format!("{} {link}",draft["content"].as_str().unwrap().trim_end()),"citations":[{"source_ref":r,"start_line":1,"end_line":1}]}),
            )
        };
        let turn = || {
            let mut cmd = json_chat(&w);
            cmd.args(["--session", &id, "Continue"]);
            cmd
        };
        for invalid in [
            format!("[DEV]({r})"),
            format!("[DEV]({{{{link:{r}}}}})"),
            "[DEV](Raaaaaaaaaaaaaaaaaaaa)".into(),
        ] {
            let count = requests.lock().unwrap().len();
            q.lock().unwrap().extend([submit(&invalid), done()]);
            let _ = turn().output().await.unwrap();
            let result = last();
            assert_eq!(result["status"], "rejected", "{result}");
            assert!(
                result.to_string().contains("Markdown destination"),
                "{result}"
            );
            assert_eq!(requests.lock().unwrap().len(), count + 2);
            assert!(!w.path(path).unwrap().exists());
        }
        q.lock().unwrap().extend([
            submit(&format!("{{{{link:{r}|DEV}}}}")),
            reply("submit_grounding_review",json!({"checked_sources":[src],"assessments":assessment_values(draft["content"].as_str().unwrap(),src,&w.read(src).unwrap()),"findings":[]})),
            done()]);
        let _ = turn().output().await.unwrap();
        if store.load::<Session>(&id).unwrap().draft_preview.is_some() {
            let _ = respond(&w, &id, json!({"action":"approve"}))
                .output()
                .await
                .unwrap();
        }
        assert_eq!(last()["status"], "saved", "{}", last());
        let saved = w.read(path).unwrap();
        q.lock()
            .unwrap()
            .extend([reply("read", json!({"target":path})), done()]);
        let _ = turn().output().await.unwrap();
        let read = last();
        let body = read["editable_content"].as_str().unwrap();
        assert!(body.contains(&format!("[DEV](../{src})")) && !saved.contains(&r));
        q.lock().unwrap().extend([reply("write_draft",json!({"target":path,"base_ref":read["source_ref"],"metadata":{"title":"Grounding fixture"},"content":body})),done()]);
        let _ = turn().output().await.unwrap();
        assert_eq!(last()["status"], "unchanged", "{}", last());
        assert_eq!(w.read(path).unwrap(), saved);
        server.abort();
    }
}
