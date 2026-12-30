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
                let preview = s.draft_preview.expect("Explicit repair preview");
                assert!(w.read(path).unwrap().contains("workflow_status"));
                let apply = json_chat(&w)
                    .args(["--session", &id, "--apply-draft", &preview.id])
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
                    "save" | "basis" | "revise" | "repair" => "saved",
                    "unchanged" | "status" => "unchanged",
                    _ => "rejected",
                },
                "{result}"
            );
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
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_capture_review_publish() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let ask = json!({"questions":[{"id":"print","question":"Allow missing numbers on reprint?","header":"Reprint and first print","options":[{"label":"No","description":"Require number"},{"label":"Yes","description":"Allow gaps"}],"affected":["04_Requirements/PRD-GROUND.md"]}]});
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
        assert_eq!(answer["scope"], "Allow missing numbers on reprint?");
        for (scope, conclusion) in [
            ("Reprint and first print", "No, only for reprint"),
            (
                "Allow missing numbers on reprint?",
                "Require numbers for first print",
            ),
        ] {
            q.lock().unwrap().extend([reply("propose_decision",json!({"title":"Printing","decisions":[{"kind":"decision","scope":scope,"conclusion":conclusion,"answer_refs":[answer["answer_ref"]],"affected":["04_Requirements/PRD-GROUND.md"]}],"unresolved":[]})),fixture_reply(&protocol,"Revise",vec![])]);
            let _ = json_chat(&w)
                .args(["--session", &id, "Review"])
                .output()
                .await
                .unwrap();
            assert_eq!(load().status, Status::Completed);
            assert_eq!(chat_receipts(&load()).last().unwrap()["status"], "rejected");
        }
        for deny in [true, false] {
            let proposal = json!({"title":"Printing","decisions":[{"kind":"decision","scope":"Allow missing numbers on reprint?","conclusion":"No, only for reprint","answer_refs":[answer["answer_ref"]],"affected":["04_Requirements/PRD-GROUND.md"]}],"unresolved":[]});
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
            if !deny {
                q.lock()
                    .unwrap()
                    .push_back(fixture_reply(&protocol, "Published", vec![]));
            }
            let out = json_chat(&w)
                .args(["--session", &id, if deny { "--deny" } else { "--approve" }])
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{out:?}");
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
                json_chat(&w)
                    .args(["--session", &id, "--answer", &current, "A"])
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
                !json_chat(&w)
                    .args(["--session", &id, "--answer", key, "B"])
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
        let (_dir, w) = fixture();
        let pbi = "05_Backlog/PBI-PRINT.md";
        let initial=note(json!({"type":"pbi","id":"PBI-PRINT","title":"Print","doc_status":"draft","version":1,"language":w.language().unwrap(),"delivery_status":"proposed","work_type":"feature"}),"# Print\n\nAC-01: Print.").unwrap();
        atomic_write(&w.path(pbi).unwrap(), initial.as_bytes()).unwrap();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let done = || fixture_reply(&protocol, "done", vec![]);
        let (url,q,_,server)=server(vec![reply("ask_clarification",json!({"questions":[{"id":"days","header":"Effort","question":"Expected effort for documentation only, excluding implementation and QA?","affected":[pbi]}]})),done()]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let _ = json_chat(&w).arg("Estimate").output().await.unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let question = load().questions[0].path.clone();
        let _ = json_chat(&w)
            .args([
                "--session",
                &id,
                "--answer",
                &question,
                "3 expected days, QA and range unknown",
            ])
            .output()
            .await
            .unwrap();
        let key = chat_receipts(&load())[0]["answers"]["days"]["answer_ref"].clone();
        for (days, scope, text) in [
            (5, "PBI-PRINT", "5 expected days only"),
            (3, "another", "3 expected days only"),
            (3, "Print", "Also QA 2 days"),
            (3, "Print", "3 expected days only"),
        ] {
            let valid = days == 3 && scope == "Print" && text == "3 expected days only";
            q.lock().unwrap().push_back(reply("propose_decision",json!({"title":"Sizing","decisions":[{"kind":"estimate","affected":[pbi],"answer_refs":[key],"scope":scope,"conclusion":text,"expected_days":days}],"unresolved":[]})));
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
        let _ = json_chat(&w)
            .args(["--session", &id, "--approve"])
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
            text.contains("PBI-PRINT") && text.contains("3 expected days, QA and range unknown")
        );
        assert!(
            text.contains(
                "Expected effort for documentation only, excluding implementation and QA?"
            )
        );
        assert!(!text.contains("whole current package"));
        assert_eq!(w.read(pbi).unwrap(), initial);
        assert!(
            !json_chat(&w)
                .args(["--session", &id, "--approve"])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        server.abort();
    }
}

#[tokio::test]
async fn ordinary_chat_conditional_plan_requires_pending_pins() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let brd = "04_Requirements/BRD-CLASS.md";
        let plan = "09_Operations/PLAN-CLASS.md";
        let mut m = json!({"id":"BRD-CLASS","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Discussion","version":1});
        atomic_write(
            &w.path(brd).unwrap(),
            note(m.clone(), "# Discussion").unwrap().as_bytes(),
        )
        .unwrap();
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let done = || fixture_reply(&protocol, "done", vec![]);
        let titles = ["Automatic waitlist?", "Delivery order?"];
        let questions=titles.iter().enumerate().map(|(i,t)|json!({"id":i.to_string(),"header":"Enrolment","question":t,"affected":[brd]})).collect::<Vec<_>>();
        let (url, q, _, server) = server(vec![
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
            let _ = json_chat(&w)
                .args(["--session", &id, "--answer", path, "/defer"])
                .output()
                .await
                .unwrap();
        }
        m["pending_decisions"]=json!(paths.iter().zip(titles).map(|(p,t)|json!({"id":workspace::parse_note(&w.read(p).unwrap()).unwrap().0["id"],"question":t,"question_sha256":hash(w.read(p).unwrap().as_bytes()),"affected_path":brd})).collect::<Vec<_>>());
        atomic_write(
            &w.path(brd).unwrap(),
            note(m, "# Discussion").unwrap().as_bytes(),
        )
        .unwrap();
        let fact = "Use synthetic data for rehearsal.";
        let src = "01_Sources/Assets/rehearsal.md";
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        let sources = [src, brd, &paths[0], &paths[1]];
        for p in sources {
            q.lock()
                .unwrap()
                .push_back(reply("read", json!({"target":p})))
        }
        q.lock().unwrap().push_back(done());
        let _ = json_chat(&w)
            .args(["--session", &id, "read"])
            .output()
            .await
            .unwrap();
        let citations=chat_receipts(&load()).iter().filter(|v|v["source_ref"].is_string()).map(|v|json!({"source_ref":v["source_ref"],"start_line":1,"end_line":v["range"]["end_line"]})).collect::<Vec<_>>();
        for mode in ["missing", "assigned", "conditional"] {
            let mut meta = json!({"id":"PLAN-CLASS","title":"Discussion","type":"delivery_plan","language":w.language().unwrap(),"doc_status":"draft","parents":[brd],"advisory_only":true});
            if mode == "assigned" {
                meta["owner"] = json!("Alice")
            }
            let content=note(meta,&format!("# Discussion\n\n{fact}\n\nAutomatic waitlist? Pending. [[{}]]\n\nDelivery order? Pending. [[{}]]",paths[0],paths[1])).unwrap();
            q.lock().unwrap().push_back(reply("write_draft",json!({"target":plan,"base_ref":null,"content":content,"citations":&citations[..if mode=="missing"{3}else{4}]})));
            if mode == "conditional" {
                let mut review = json!({"decision":"supported","checked_sources":sources,"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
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
            if let Some(preview) = load().draft_preview {
                assert_eq!(mode, "conditional");
                let _ = json_chat(&w)
                    .args(["--session", &id, "--apply-draft", &preview.id])
                    .output()
                    .await
                    .unwrap();
            }
            let result = chat_receipts(&load()).pop().unwrap();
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
                    let _ = json_chat(&w)
                        .args(["--session", &id, "--answer", &question, "Require number"])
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
                    q.lock().unwrap().extend([reply("write_draft",json!({"target":path,"base_ref":null,"content":old["content"],"citations":[{"source_ref":source,"start_line":1,"end_line":text.lines().count()}]})),reply("submit_grounding_review",json!({"decision":"supported","checked_sources":[src],"assessments":assessment_values(old["content"].as_str().unwrap(),src,&text),"findings":[],"question":"","body":""}))]);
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
                    let mut cmd = json_chat(&w);
                    cmd.args(["--session", &id]);
                    if fault == "receipt" {
                        cmd.args(["--reconcile", "Observed saved file"]);
                    }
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
