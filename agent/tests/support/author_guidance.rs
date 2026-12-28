use super::*;

fn configure_chat(w: &Workspace, url: String, protocol: &Protocol) {
    let profile = toml::to_string(&config(url, protocol.clone())).unwrap();
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        profile.as_bytes(),
    )
    .unwrap();
}

fn instructions(request: &Value) -> &str {
    request["instructions"]
        .as_str()
        .or_else(|| request["messages"][0]["content"].as_str())
        .unwrap()
}

// Fixed tool calls exercise the CLI, projection and persistence. They cannot
// establish whether a provider will choose the right disposition.
#[tokio::test]
async fn print_scope_and_publication_on_continue() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for both in [true, false] {
            let (_dir, w) = fixture();
            if !both {
                delivery_focus(&w);
            }
            customize_vault(&w);
            let target = "04_Requirements/BRD-PRINT.md";
            let question = "What should happen on initial print and reprint for missing numbers?";
            let ask = json!({"question":question,"body":"Number display changes receipt scope.",
                "decision_impact":"decision","blocking_scope":"records","affected_paths":[target]});
            let (url, queue, requests, server) = server(vec![fixture_reply(
                &protocol,
                "",
                vec![call(0, "ask", "ask_clarification", ask)],
            )])
            .await;
            configure_chat(&w, url, &protocol);
            // In the optional upgrade run, publish with the old binary.
            // Partial answers and all Continue requests use the current one.
            let current = std::ffi::OsStr::new(env!("CARGO_BIN_EXE_pm-agent"));
            let previous = std::env::var_os("PM_AGENT_029_CLI").filter(|_| both);
            let run = |binary: &std::ffi::OsStr, args: Vec<&str>| {
                let mut cmd = chat_command(binary, &w);
                cmd.args(args);
                async move {
                    let out = cmd.output().await.unwrap();
                    assert!(out.status.success(), "{out:?}");
                    String::from_utf8(out.stdout).unwrap()
                }
            };
            let cli = |args| run(previous.as_deref().unwrap_or(current), args);
            cli(vec!["Prepare printing scope.\nDeliverables: BRD -> PLAN"]).await;
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let q = load().questions[0].path.clone();
            let answer = if both {
                "For legacy bookings only, display Unnumbered on initial print and reprint."
            } else {
                "For legacy bookings only, display Unnumbered on print."
            };
            let disposition = if both { "decision" } else { "ambiguous" };
            let resolution = if both {
                answer
            } else {
                "Reprint remains unspecified."
            };
            queue.lock().unwrap().push_back(fixture_reply(
                &protocol,
                "",
                vec![call(
                    0,
                    "resolve",
                    "resolve_clarification",
                    json!({"path":q,"disposition":disposition,"resolution":resolution}),
                )],
            ));
            if !both {
                queue.lock().unwrap().push_back(fixture_reply(
                    &protocol,
                    "Reprint remains open.",
                    vec![],
                ));
            }
            cli(vec!["--session", &id, "--answer", &q, answer]).await;
            let outgoing = requests.lock().unwrap()[1].clone();
            let prompt = instructions(&outgoing);
            if previous.is_none() {
                assert!(prompt.contains("Compare every part of the Question"));
                assert!(prompt.contains("ambiguous for insufficient information"));
                check_plan(prompt, true);
                if !both {
                    check_delivery(prompt);
                }
            }
            assert!(outgoing.to_string().contains(answer));
            assert!(outgoing.to_string().contains(question));
            assert!(!load().questions[0].resolved);
            let receipts =
                || serde_json::to_value(load().clarification_receipts(&w).unwrap()).unwrap();
            if !both {
                assert_eq!(receipts()[0]["state"], "held");
                assert_eq!(receipts()[0]["disposition"], "Ambiguous");
                assert_eq!(load().questions.len(), 1);
                assert_eq!(
                    workspace::parse_note(&w.read(&q).unwrap()).unwrap().0["workflow_status"],
                    "open"
                );
            } else {
                let preview = cli(vec!["--session", &id, "--finish-grilling"]).await;
                assert!(preview.contains(answer));
                cli(vec![
                    "--session",
                    &id,
                    "--finish-grilling",
                    preview.split_whitespace().last().unwrap(),
                ])
                .await;
                let published = receipts();
                assert_eq!(published[0]["state"], "published");
                assert_eq!(published[0]["adoption"][0]["state"], "pending");
                assert_eq!(published[0]["adoption"][0]["path"], target);
                // A misleading zero-tool response must not change the next projection.
                for _ in 0..2 {
                    let count = requests.lock().unwrap().len();
                    queue.lock().unwrap().push_back(fixture_reply(
                        &protocol,
                        "Still staged. Publish again.",
                        vec![],
                    ));
                    run(current, vec!["--session", &id]).await;
                    let requests = requests.lock().unwrap();
                    assert_eq!(requests.len(), count + 1);
                    let projected = requests[count].to_string();
                    assert!(projected.contains("current_receipt"));
                    assert!(!projected.contains("staged_for_phase_review"));
                    let current = instructions(&requests[count]);
                    assert!(current.contains("Adoption pending"));
                    assert!(current.contains("Do not ask again or request /finish-grilling"));
                    assert!(
                        current.contains(
                            &serde_json::to_string(&load().clarification_receipts(&w).unwrap())
                                .unwrap()
                        )
                    );
                    assert_eq!(receipts(), published);
                }
            }
            assert!(!w.path(target).unwrap().exists());
            server.abort();
        }
    }
}

#[tokio::test]
async fn backlog_routes_and_current_gates() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for focused in [true, false] {
            let (_dir, w) = fixture();
            if focused {
                delivery_focus(&w);
            }
            customize_vault(&w);
            let (url, _, requests, server) = server(vec![context_reply(&protocol)]).await;
            configure_chat(&w, url, &protocol);
            let output = json_chat(&w)
                .args([
                    "--stage",
                    "backlog",
                    "Design cases for confirmed behavior. Effort is unknown.",
                ])
                .output()
                .await
                .unwrap();
            chat_json_output(output, 0, "completed");
            let requests = requests.lock().unwrap();
            let system = instructions(&requests[0]);
            for clause in [
                "design grounded AC and linked test cases while effort or scheduling remains unknown",
                "Cover confirmed normal and exception behavior",
                "Rerun `pm coverage` after saving",
                "source_review.frontier before dependent drafts or estimate publication",
                "Reconcile uncertain writes before retrying",
                "Target exact managed Markdown paths",
                "Never retry a denied action",
                "Omit version for BRD",
                "delivery_plan, omit version",
                "every requested artifact for applicability",
                "MCP remains blocked while questions are open",
            ] {
                assert!(system.contains(clause), "{clause}");
            }
            check_plan(system, false);
            if focused {
                check_delivery(system);
            }
            assert_eq!(system.contains("Check each saved sizing_check"), focused);
            assert!(!system.contains("Finish estimates and schedule notes"));
            server.abort();
        }
    }
}

#[tokio::test]
async fn pinned_read_routes_use_distinct_hash_fields() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let path = "04_Requirements/BRD-PIN.md";
        let text = note(json!({"id":"BRD-PIN","type":"brd","title":"Pinned read","doc_status":"draft","language":"en","version":1}),"# Pinned read\nABPassage only.").unwrap();
        atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap();
        let sha = hash(text.as_bytes());
        let cases = [
            (
                "bad-query",
                "query_context",
                json!({"query":path,"start_line":2,"start_column":3,"expected_sha256":sha}),
            ),
            (
                "passage",
                "query_context",
                json!({"query":path,"start_line":2,"start_column":3,"expect_sha256":sha}),
            ),
            (
                "bad-read",
                "read_document",
                json!({"path":path,"expect_sha256":sha}),
            ),
            (
                "whole",
                "read_document",
                json!({"path":path,"expected_sha256":sha}),
            ),
        ];
        let mut replies: Vec<_> = cases
            .iter()
            .map(|(id, name, args)| {
                fixture_reply(&protocol, "", vec![call(0, id, name, args.clone())])
            })
            .collect();
        replies.push(context_reply(&protocol));
        let (url, _, requests, server) = server(replies).await;
        configure_chat(&w, url, &protocol);
        let out = json_chat(&w)
            .arg("Inspect the pinned passage and its entire document.")
            .output()
            .await
            .unwrap();
        chat_json_output(out, 0, "completed");
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 5);
        let schema = |name: &str| {
            requests[0]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.get("function").unwrap_or(t))
                .find(|t| t["name"] == name)
                .unwrap()
        };
        let query = schema("query_context");
        let coordinates = &query["parameters"]["properties"];
        for key in ["start_line", "start_column"] {
            assert_eq!(coordinates[key]["minimum"], 1);
        }
        assert!(coordinates.get("end_line").is_none());
        let description = query["description"].as_str().unwrap();
        assert!(description.contains(
            "query_context using query=path, expect_sha256 and 1-based start_line and start_column"
        ));
        assert!(
            description.contains("whole document use read_document with path and expected_sha256")
        );
        for (name, valid, invalid) in [
            ("query_context", "expect_sha256", "expected_sha256"),
            ("read_document", "expected_sha256", "expect_sha256"),
        ] {
            let parameters = &schema(name)["parameters"];
            assert_eq!(parameters["additionalProperties"], false);
            assert_eq!(parameters["properties"][valid]["type"], "string");
            assert!(parameters["properties"].get(invalid).is_none());
        }
        let results: Vec<Value> = requests
            .iter()
            .skip(1)
            .map(|request| {
                let history = request.get("messages").unwrap_or(&request["input"]);
                let row = history
                    .as_array()
                    .unwrap()
                    .iter()
                    .rev()
                    .find(|r| r["role"] == "tool" || r["type"] == "function_call_output")
                    .unwrap();
                let raw = row
                    .get("output")
                    .unwrap_or(&row["content"])
                    .as_str()
                    .unwrap();
                serde_json::from_str(raw).unwrap()
            })
            .collect();
        for (index, key) in [(0, "expected_sha256"), (2, "expect_sha256")] {
            let error = results[index].to_string();
            assert!(
                error.contains("Additional properties") && error.contains(key),
                "{error}"
            );
        }
        let passage = &results[1]["documents"][0];
        assert_eq!(passage["sha256"], sha, "{}", results[1]);
        assert_eq!(passage["excerpt"]["text"], "Passage only.");
        assert_eq!(passage["excerpt"]["end"], 2);
        assert_eq!(results[3]["sha256"], sha, "{}", results[3]);
        assert_eq!(results[3]["content"], text);
        server.abort();
    }
}

// Complete serialized request and terminal context digests, in historical matrix order.
pub(super) const REQUESTS: &str = "ChatCompletions en full 63bbdaebe68dd1f824d94d2bba911dc45af0b21068e74bd36c760654b5212b03 c700f3d4d4c1c8f7ffa7141dde0eb9a9ecd3d1727c2624bd27c4680eef8defe1
ChatCompletions en delivery-focused a71ff9607559823acdff278ed00ec083883b1f018c5da734a389f67c6892b8d3 32472a8a63479385457ba527833dfd202a7ef7ed1579e9a83ed22193f36a1e5d
ChatCompletions zh-TW full f5707468a5a8f1b8f3bd9aa12eebdd9c4b69a582f1b2e80c3a3f8980cd079f2a b4eebd1e7a88a0ce49d12d07b98990b3b635d1f34e43a7dbadc4e7041a6198ed
ChatCompletions zh-TW delivery-focused 55d53a0a3dd4c3320aac55cf7abbaf5e19f446fbcbbeb2f67a04bc761cc6868f 4271cb24dfc8caddf2b86cd6fbb957407e9dc960e9e8460896a4057be65191b6
Responses en full 8bfd9e8c25cd5efcd4c12bccf9465a4062291209fb6b6843f57d721f3c1fc69b ab341b0b3e2616c9c5425a9299bab1284c6a3a52c4d7a27630b85206e0c668c0
Responses en delivery-focused f72e5b4bd06ee63fd1b7786138f8d8cc0d1f8e7ced0c996505cf2ed1c8e513d5 73acd655d3f5b601b013a05d12b686dd912fc5f219f96214009bbe92cd48548a
Responses zh-TW full a925086d65b33e41919a7abd967063e23d72505e9095361fe084579f3c1e1351 3c10fa33286564021caf174070ec6c13f3bafeddbc4da662635bc484456f4176
Responses zh-TW delivery-focused 0c97c7c1cf6af1e7da2ff59e28fc417c2d8d81040b31c04549043a2eb6302a13 37b37f8bd78cd200f7a76c3be06fba02bf96b584402fe7c562f62fc86cddcf75
";

// Run against actual selected PRD saves from this CLI and optional older CLIs.
pub(super) fn check_adoption_proof(session: &Session, w: &Workspace) {
    let original = serde_json::to_value(session).unwrap();
    for defect in [
        "authorization",
        "missing authorization",
        "duplicate reservation",
        "duplicate observation",
        "duplicate execution",
        "downgrade",
        "scopes",
        "reservation",
        "identity",
        "state",
        "response",
        "application",
        "terminal",
    ] {
        let mut changed = original.clone();
        let review = changed["draft_reviews"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap();
        let index = review["request_number"].as_u64().unwrap() as usize - 1;
        match defect {
            "duplicate observation" => {
                let rows = changed["draft_reviews"].as_array_mut().unwrap();
                rows.push(rows.last().unwrap().clone());
            }
            "duplicate reservation" => {
                let rows = changed["request_ledger"]["requests"]
                    .as_array_mut()
                    .unwrap();
                rows.push(rows[index].clone());
            }
            "duplicate execution" => {
                let id = review["execution_id"].clone();
                assert!(id.is_string());
                let owner = changed["tool_executions"]
                    .as_object_mut()
                    .unwrap()
                    .values_mut()
                    .find(|row| row.as_object().unwrap().values().any(|v| v == &id))
                    .unwrap();
                owner["other-wire"] = id;
            }
            "downgrade" => {
                review
                    .as_object_mut()
                    .unwrap()
                    .remove("authorization_sha256");
                review.as_object_mut().unwrap().remove("terminal");
                changed["request_ledger"]["requests"][index]
                    .as_object_mut()
                    .unwrap()
                    .remove("review");
            }
            "authorization" => review["authorization_sha256"] = json!("0".repeat(64)),
            "missing authorization" => review["authorization_sha256"] = Value::Null,
            "scopes" => review["execution_scopes"] = json!([{"kind":"unknown"}]),
            "reservation" => changed["request_ledger"]["requests"][index]["review"] = Value::Null,
            "identity" => {
                changed["request_ledger"]["requests"][index]["review"]["identity_sha256"] =
                    json!("0".repeat(64))
            }
            "state" => changed["request_ledger"]["requests"][index]["state"] = json!("failed"),
            "terminal" => review["terminal"] = Value::Null,
            "response" => review["response"] = Value::Null,
            "application" => {
                let args = &mut review["response"]["calls"][0]["arguments"];
                let mut raw: Value = serde_json::from_str(args.as_str().unwrap()).unwrap();
                assert!(
                    raw["assessments"][1]
                        .as_object_mut()
                        .unwrap()
                        .remove("applies_decisions")
                        .unwrap()
                        .is_array()
                );
                *args = json!(raw.to_string());
            }
            _ => unreachable!(),
        }
        let broken: Session = serde_json::from_value(changed).unwrap();
        assert!(
            broken.draft_options(w).unwrap().adopted.is_empty(),
            "{defect}"
        );
    }
}

fn customize_vault(w: &Workspace) {
    let path = "00_Governance/Schema.md";
    let text = format!("{}\nLocal review vocabulary.\n", w.read(path).unwrap());
    atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap();
}

fn check_plan(system: &str, pending: bool) {
    assert!(system.contains("Local review vocabulary."));
    for clause in [
        "delivery_plan, omit version, doc_status: draft",
        "compare low/high demand",
        "sole entry in parents",
        "capacity_observation:",
    ] {
        assert_eq!(system.matches(clause).count(), 1, "{clause}");
    }
    assert_eq!(
        system.contains("Link its exact held Question there"),
        pending
    );
}

fn check_delivery(system: &str) {
    assert!(system.contains("For design-only work, continue grounded AC and test cases without creating a delivery plan or asking for estimates"));
    assert!(system.contains("For requested delivery, save a separate conditional"));
    assert!(
        system.contains("For requested delivery, ask independently answerable sizing decisions")
    );
}

#[tokio::test]
async fn design_only_prd_and_continue_keep_delivery_conditional() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        delivery_focus(&w);
        let (url, _, requests, server) = server(vec![context_reply(&protocol); 2]).await;
        configure_chat(&w, url, &protocol);
        let output = json_chat(&w)
            .args([
                "--stage",
                "prd",
                "Design only. Document supported behavior.",
            ])
            .output()
            .await
            .unwrap();
        let start = chat_json_output(output, 0, "completed").pop().unwrap();
        let id = start["session_id"].as_str().unwrap();
        let output = json_chat(&w)
            .args(["--session", id])
            .output()
            .await
            .unwrap();
        chat_json_output(output, 0, "completed");
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        for request in requests.iter() {
            check_delivery(instructions(request));
            let wire = request.to_string();
            assert!(wire.contains("For revision_required, correct every finding and resubmit"));
            assert!(!wire.contains("unsupported assertions pause for clarification"));
        }
        let session: Session = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap())
            .unwrap()
            .load(id)
            .unwrap();
        assert!(session.questions.is_empty() && session.draft_reviews.is_empty());
        server.abort();
    }
}

const PRINT_REPLY: &str =
    "沒有案件編號的已成立舊單仍可列印；案件編號欄顯示『未編號』。不要回填資料，也不要阻擋列印。";
const WAIT_REPLY: &str = "首波包含登記候補與櫃台人工補位；不承諾自動遞補。未來是否採用自動遞補仍未定案。第二期可評估順位例外與候補保留時限，並未承諾實作。";

#[tokio::test]
async fn compound_reply_publishes_only_reviewed_part() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for (question, answer, scope, open) in [
            (
                "舊預約若沒有既有案件編號，紙本首印與重印應顯示什麼（例如指定提示文字或留空）？是否需要回填或採其他處理？請說明預期，或確認目前仍待決。",
                PRINT_REPLY,
                "紙本首印",
                "缺號重印",
            ),
            (
                "6 月兩門課試辦是否納入額滿候補及取消補位？若納入，採人工通知／補位還是自動補位？請自由說明，亦可確認維持待決。",
                WAIT_REPLY,
                "首波候補",
                "取消觸發與通知",
            ),
        ] {
            let (_dir, w) = fixture();
            delivery_focus(&w);
            let target = "04_Requirements/BRD-SCOPE.md";
            let src = "01_Sources/Assets/input.md";
            atomic_write(&w.path(src).unwrap(), b"Input").unwrap();
            let ask = json!({"question":question,"body":format!("See [[{src}]]."),"decision_impact":"decision","blocking_scope":"records","affected_paths":[target]});
            let (url, queue, requests, server) = server(vec![fixture_reply(
                &protocol,
                "",
                vec![call(0, "ask", "ask_clarification", ask)],
            )])
            .await;
            configure_chat(&w, url, &protocol);
            let cli = |args: Vec<&str>, ok: bool| {
                let mut cmd =
                    chat_command(std::ffi::OsStr::new(env!("CARGO_BIN_EXE_pm-agent")), &w);
                cmd.args(args);
                async move {
                    let out = cmd.output().await.unwrap();
                    assert_eq!(out.status.success(), ok, "{out:?}");
                    String::from_utf8(out.stdout).unwrap()
                }
            };
            cli(vec!["Prepare BRD scope."], true).await;
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            let q = load().questions[0].path.clone();
            let before = w.read(&q).unwrap();
            let resolution = format!("{scope}：{answer}");
            queue.lock().unwrap().extend([fixture_reply(&protocol,"",vec![call(0,"resolve","resolve_clarification",json!({"path":q,"disposition":"partial_decision","resolution":resolution,"unresolved":open}))]),fixture_reply(&protocol,"Held.",vec![])]);
            cli(vec!["--session", &id, "--answer", &q, answer], true).await;
            assert!(requests.lock().unwrap()[1].to_string().contains(answer));
            let preview = cli(vec!["--session", &id, "--finish-grilling"], true).await;
            assert!(
                preview.contains(&resolution) && preview.contains(open),
                "{preview}"
            );
            assert_eq!(load().questions.len(), 1);
            let confirm = || {
                vec![
                    "--session",
                    id.as_str(),
                    "--finish-grilling",
                    preview.split_whitespace().last().unwrap(),
                ]
            };
            atomic_write(&w.path(src).unwrap(), b"Changed").unwrap();
            cli(confirm(), false).await;
            atomic_write(&w.path(src).unwrap(), b"Input").unwrap();
            let saved = cli(confirm(), true).await;
            assert_eq!(cli(confirm(), true).await, saved);
            let s = load();
            assert_eq!(s.questions.len(), 2);
            assert_eq!(w.read(&q).unwrap(), before);
            let rows = serde_json::to_value(s.clarification_receipts(&w).unwrap()).unwrap();
            assert_eq!(rows[0]["state"], "held");
            assert_eq!(rows[1]["state"], "published", "{rows}");
            let child = pm_agent::records::read(&w, &s.questions[1].path).unwrap();
            assert_eq!(child.metadata["affected_paths"], json!([target]));
            assert_eq!(
                pm_agent::clarification::answer(&w, &child).unwrap(),
                resolution
            );
            let asset = w
                .read(child.metadata["answer_path"].as_str().unwrap())
                .unwrap();
            assert_eq!(asset.matches("<!-- decision:").count(), 1);
            assert!(asset.contains(&hash(b"Input")));
            server.abort();
        }
    }
}
