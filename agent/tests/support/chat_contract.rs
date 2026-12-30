use super::author_guidance::{configure_chat, instructions};
use super::*;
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
                    json!({"steps":[{"id":"s","description":"inspect now","status":"pending"}]}),
                )],
            ),
            fixture_reply(&protocol, "planned", vec![]),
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
        for text in ["plan", "what next?"] {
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
        assert_eq!(requests.len(), 4);
        for r in requests.iter() {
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
        assert!(instructions(&requests[3]).contains("inspect now"));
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
        let (url, q, _, server) = server(vec![
            reply(vec![call(0, "read", "read", json!({"target":src}))]),
            done(),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w).arg("read").output().await.unwrap();
        assert!(out.status.success(), "{out:?}");
        let id = store.sessions().unwrap()[0].0.clone();
        let receipts = || chat_receipts(&store.load::<Session>(&id).unwrap());
        let r = receipts()[0]["source_ref"].clone();
        let mut proposal = json!({"target":path,"content":old["content"],"base_ref":null,"citations":[{"source_ref":r,"start_line":1,"end_line":1}]});
        let mut saved = String::new();
        for mode in [
            "outside",
            "review_outside",
            "deny",
            "save",
            "unchanged",
            "basis",
            "revise",
            "stale",
        ] {
            proposal["citations"][0]["end_line"] = json!(match mode {
                "outside" => 3,
                "basis" | "revise" | "stale" => 2,
                _ => 1,
            });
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
            q.lock().unwrap().push_back(reply(vec![call(
                0,
                "write",
                "write_draft",
                proposal.clone(),
            )]));
            if matches!(
                mode,
                "review_outside" | "save" | "deny" | "basis" | "revise"
            ) {
                q.lock().unwrap().push_back(reply(vec![call(0,"review","submit_grounding_review",json!({"decision":"supported","checked_sources":[src],"assessments":assessment_values(proposal["content"].as_str().unwrap(),src,if matches!(mode,"save"|"deny"){text.lines().next().unwrap()}else{&text}),"findings":[],"question":"","body":""}))]));
            }
            if mode != "deny" {
                q.lock().unwrap().push_back(done());
            }
            let out = json_chat(&w)
                .args([
                    "--session",
                    &id,
                    if matches!(mode, "deny" | "save") {
                        "[preview-drafts] save"
                    } else {
                        "save"
                    },
                ])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{mode} {:?} {out:?}", receipts());
            if matches!(mode, "deny" | "save") {
                let s: Session = store.load(&id).unwrap();
                assert_eq!(s.status, Status::WaitingDraftReview, "{:?}", receipts());
                let preview = s.draft_preview.unwrap();
                assert!(preview.text.contains("Grounding fixture"));
                assert!(!w.path(path).unwrap().exists());
                if mode == "deny" {
                    assert!(
                        json_chat(&w)
                            .args(["--session", &id, "--deny"])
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
                let apply = || {
                    let mut cmd = json_chat(&w);
                    cmd.args(["--session", &id, "--apply-draft", &preview.id]);
                    cmd
                };
                let out = apply().output().await.unwrap();
                assert!(out.status.success(), "{out:?}");
                assert!(!apply().output().await.unwrap().status.success());
            }
            let result = receipts().pop().unwrap();
            assert_eq!(
                result["status"],
                match mode {
                    "save" | "basis" | "revise" => "saved",
                    "unchanged" => "unchanged",
                    _ => "rejected",
                },
                "{result}"
            );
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
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_capture_review_publish() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let ask = json!({"questions":[{"id":"print","question":"Allow missing numbers on reprint?","header":"Reprint","options":[{"label":"No","description":"Require number"},{"label":"Yes","description":"Allow gaps"}],"affected":["04_Requirements/PRD-GROUND.md"]}]});
        let (url, q, _, server) = server(vec![reply("ask_clarification", ask)]).await;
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
        q.lock()
            .unwrap()
            .push_back(fixture_reply(&protocol, "Captured", vec![]));
        let out = json_chat(&w)
            .args([
                "--session",
                &id,
                "--answer",
                &question,
                "No, only for reprint",
            ])
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let answers = chat_receipts(&load());
        let answer = &answers[0]["answers"]["print"];
        assert_eq!(answer["answer"], "No, only for reprint");
        for broad in [true, false] {
            let proposal = json!({"title":"Printing","decisions":[{"kind":"decision","scope":if broad{"both"}else{"reprint"},"conclusion":"Require number","answer_refs":[answer["answer_ref"]],"affected":["04_Requirements/PRD-GROUND.md"]}],"unresolved":[]});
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
            if !broad {
                q.lock()
                    .unwrap()
                    .push_back(fixture_reply(&protocol, "Published", vec![]));
            }
            let out = json_chat(&w)
                .args(["--session", &id, if broad { "--deny" } else { "--approve" }])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            assert_eq!(
                workspace::parse_note(&w.read(&question).unwrap())
                    .unwrap()
                    .0["workflow_status"],
                if broad { "open" } else { "resolved" },
                "{:?}",
                chat_receipts(&load())
            );
        }
        assert_eq!(
            chat_receipts(&load()).last().unwrap()["status"],
            "published"
        );
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_audit_search_and_typed_settings() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "reused", name, args)]);
        let (url, q, requests, server) = server(vec![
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
        assert_eq!(
            s.status,
            Status::WaitingApproval,
            "{:?} {results:?}",
            out.status
        );
        assert_eq!(results[0]["items"], json!([]), "{:?}", results[0]);
        assert_eq!(results[1]["status"], "completed");
        assert_eq!(results[1]["result"]["valid"], false, "{:?}", results[1]);
        assert_eq!(results[2]["status"], "rejected");
        let previous = w.language().unwrap();
        let denied = json_chat(&w)
            .args(["--session", &id, "--deny"])
            .output()
            .await
            .unwrap();
        assert!(denied.status.success());
        assert_eq!(w.language().unwrap(), previous);
        assert_eq!(requests.lock().unwrap().len(), 4);
        q.lock()
            .unwrap()
            .push_back(fixture_reply(&protocol, "Stopped", vec![]));
        assert!(
            json_chat(&w)
                .args(["--session", &id])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        assert_eq!(
            chat_receipts(&store.load::<Session>(&id).unwrap())
                .last()
                .unwrap()["status"],
            "denied"
        );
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
        let (url, _, requests, server) = server(vec![reply(), reply()]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let out = json_chat(&w).arg("Revise").output().await.unwrap();
        assert_eq!(out.status.code(), Some(2));
        let id = store.sessions().unwrap()[0].0.clone();
        let mut s = store.load::<Session>(&id).unwrap();
        assert_eq!(chat_receipts(&s).len(), 2);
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
        assert_eq!(requests.lock().unwrap().len(), 2);
        assert_eq!(store.calls(&id).unwrap().len(), 3);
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
            let mut c = json_chat(&w);
            c.args(["--session", &id, "--answer", &paths[index], value]);
            c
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
        assert_eq!(answers["second"], json!({"status":"deferred"}));
        assert_eq!(requests.lock().unwrap().len(), 2);
        server.abort();
    }
}
