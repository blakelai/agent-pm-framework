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
                assert!(prompt.contains("each independently decidable matter"));
                assert!(
                    outgoing["tools"]
                        .to_string()
                        .contains("remaining scope in unresolved")
                );
                assert!(prompt.contains("one independently supported requirement in satisfies"));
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
pub(super) const REQUESTS: &str = "ChatCompletions en full d25597672c678835b281613fb11350afd5f492d56782fcf3dc7ebea927a3b6bc c8861bcbf3be2be3e5b709260e8d278b129c8b792fdd1f4d222aa87240cd77e6
ChatCompletions en delivery-focused f079544d35182aec61e7e22c506b8d80d4d87a695af7ae967583621d2b835161 eb6820905a532eaa591323912451fe3bbbc51045f69d268c302c6243b71a182f
ChatCompletions zh-TW full 07ed1cc9f2927dfd3ce22247cc6df9d0925a6e48cb54dd09ee2bb391bee9d138 8c7e1a6fe9af6bbbd5990140d68c49f24a74be15cffe2052bc3be1cb736ea33c
ChatCompletions zh-TW delivery-focused 7c85587b5cebe54e09db4ca090a8fb27022e814720d0c55d74fb961f3fd04767 4cf0a4004b3fc238e8c2b6017b482b54132db9c2a300e8cca0fdf2aba5bb19f5
Responses en full 69194292a69d73cf6c6954cf0d52457fc2b5a5b6ca1d0f67a35e6d756bfc6a4d 201db45de79601eae8697be572f565f3cec0c3864242c269a381c613237d1c7b
Responses en delivery-focused f030c6c414a7205b7d4d1e8db03de57af4010a1156fbf1cf0a8ca2d647a29e69 616240e12440fd2c4a74965e97bf4e3ab51825bc70fd5a305b89e2fdd1ba630b
Responses zh-TW full dc9b11ebc1f8fc032e0189c43fe1219052a1dc22ba8238bb9ca6140adb39e5df 3d70f43c1563b60fbcd142e1f35d4bef34d4f528a790a07dff529fc24f093e81
Responses zh-TW delivery-focused 65c61dec8770df125edd34aa32f88a9a98fa149d429a120a86f73478add4ba38 ee7c048dc659832fe8732130e0b48c9cdfa2db8c4889b4c3a56a4c5d7c937009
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

const ELIGIBILITY: &str = "請確認 6 月試辦對外如何區分送件、資格審核與報名成功，以及居民查狀態所需的身分辨識要求；可自由說明或確認維持待決。";

// Reduce ledger units 18, 19 and 21 to the three decision-bearing lines.
// A compound ready finding is forwarded intact. Only a later reply can split it.
fn greenfield_review_round(
    w: &Workspace,
    protocol: &Protocol,
    question: &str,
    target: &str,
    src: &str,
) -> Vec<String> {
    let content=note(json!({"id":"BRD-SCOPE","type":"brd","title":"試辦","doc_status":"draft","language":w.language().unwrap()}),
        "# 試辦\n\n首波候補及取消補位由櫃台處理。\n\n報名送件即代表成功。\n\n通知通道可延至試辦後決定。").unwrap();
    let args = json!({"path":target,"content":content,"expected_hash":null,"citations":[{"path":src,"sha256":hash(w.read(src).unwrap().as_bytes())}]});
    let mut review = json!({
        "decision":"needs_clarification","decision_impact":"decision","checked_sources":[src],
        "assessments":assessment_values(&content,src,"Input"),"question":question,"body":"候補方式影響試辦範圍。",
        "findings":[
            {"unit_id":2,"decision_impact":"decision","question":question,"reason":"候補方式改變首波範圍。"},
            {"unit_id":3,"decision_impact":"decision","question":ELIGIBILITY,"reason":"資格審核影響可見狀態。"},
            {"unit_id":4,"decision_impact":"decision","deferred_until":question,"reason":"通知通道未獲核准，須先決定是否納入候補。"}
        ]
    });
    for i in 1..4 {
        review["assessments"][i] = json!({"unit_id":i+1,"classification":"needs_clarification","rationale":"Unconfirmed pilot behavior.","evidence":[]});
    }
    if *protocol == Protocol::Responses {
        for item in review["findings"].as_array_mut().unwrap() {
            for field in ["question", "suggestion", "deferred_until"] {
                item.as_object_mut()
                    .unwrap()
                    .entry(field)
                    .or_insert(Value::Null);
            }
        }
    }
    vec![
        fixture_reply(protocol, "", vec![call(0, "brd", "write_draft", args)]),
        fixture_reply(
            protocol,
            "",
            vec![call(0, "review", "submit_grounding_review", review)],
        ),
    ]
}

#[tokio::test]
async fn compound_reply_publishes_only_reviewed_part() {
    replay_answers(false).await;
}

#[tokio::test]
async fn unconfirmed_compound_previews_are_not_authority() {
    replay_answers(true).await;
}

async fn replay_answers(original: bool) {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for (question, answer, scope, open) in [
            (
                "6 月兩門課試辦是否納入額滿候補及取消補位？若納入，採人工通知／補位還是自動補位？請自由說明，亦可確認維持待決。",
                WAIT_REPLY,
                "首波候補",
                "取消觸發與通知",
            ),
            (
                "舊預約若沒有既有案件編號，紙本首印與重印應顯示什麼（例如指定提示文字或留空）？是否需要回填或採其他處理？請說明預期，或確認目前仍待決。",
                PRINT_REPLY,
                "紙本首印",
                "缺號重印",
            ),
        ] {
            let (_dir, w) = fixture();
            delivery_focus(&w);
            let target = "04_Requirements/BRD-SCOPE.md";
            let src = "01_Sources/Assets/input.md";
            atomic_write(&w.path(src).unwrap(), b"Input").unwrap();
            let ask = json!({"question":question,"body":format!("See [[{src}]]."),"decision_impact":"decision","blocking_scope":"records","affected_paths":[target]});
            let from_review = original && answer == WAIT_REPLY;
            let initial = if from_review {
                greenfield_review_round(&w, &protocol, question, target, src)
            } else {
                vec![fixture_reply(
                    &protocol,
                    "",
                    vec![call(0, "ask", "ask_clarification", ask)],
                )]
            };
            let (url, queue, requests, server) = server(initial).await;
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
            if from_review {
                let round = load();
                assert_eq!(round.questions.len(), 2);
                assert_eq!(round.questions[0].question, question);
                assert_eq!(round.questions[1].question, ELIGIBILITY);
                assert_ne!(round.questions[1].path, q);
                for item in &round.questions {
                    let stored = pm_agent::records::read(&w, &item.path).unwrap();
                    assert_eq!(stored.title, item.question);
                    assert_eq!(stored.metadata["affected_paths"], json!([target]));
                    assert!(!stored.body.contains("通知通道未獲核准"));
                }
                assert!(!w.path(target).unwrap().exists());
            }
            let before = w.read(&q).unwrap();
            if original {
                let (kind, summary) = if answer == PRINT_REPLY {
                    (
                        "decision",
                        "主持人確認：已成立舊單沒有案件編號時仍可列印，案件編號欄顯示「未編號」；不回填資料、不阻擋列印。此答覆適用所問紙本首印與重印；不改變既有編號的要求。",
                    )
                } else {
                    (
                        "ambiguous",
                        "答覆明確選定首波登記候補與櫃台人工補位，不承諾自動遞補；未來自動遞補仍待決，第二期僅可評估順位例外及候補保留時限，未承諾實作。但原問題另問六月兩門課試辦的「取消補位」及人工通知／補位；答覆未明確確認取消觸發補位或首波通知要求，故僅部分回答，原問題維持未決，不推定其餘部分。",
                    )
                };
                queue.lock().unwrap().extend([
                    fixture_reply(
                        &protocol,
                        "",
                        vec![call(
                            0,
                            "original",
                            "resolve_clarification",
                            json!({"path":q,"disposition":kind,"resolution":summary}),
                        )],
                    ),
                    fixture_reply(&protocol, "Pending.", vec![]),
                ]);
                cli(vec!["--session", &id, "--answer", &q, answer], true).await;
                let preview = cli(vec!["--session", &id, "--finish-grilling"], true).await;
                assert_eq!(preview.contains("<!-- decision:"), kind == "decision");
                assert_eq!(preview.contains(summary), kind == "decision");
                assert_eq!(w.read(&q).unwrap(), before);
                assert!(!load().questions[0].resolved);
                server.abort();
                continue;
            }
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
            eprintln!("{protocol:?} {preview}");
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
            assert_eq!(rows[0]["title"], open);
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
            queue.lock().unwrap().clear();
            deliver_under_hold(&w, &protocol, &queue, &s, answer == WAIT_REPLY).await;
            server.abort();
        }
    }
}

async fn deliver_under_hold(
    w: &Workspace,
    protocol: &Protocol,
    queue: &Queue,
    session: &Session,
    green: bool,
) {
    let q = &session.questions[0].path;
    let sibling = &session.questions[1].path;
    let d = pm_agent::records::read(w, sibling).unwrap();
    let asset = d.metadata["answer_path"].as_str().unwrap();
    let decision = pm_agent::clarification::answer(w, &d).unwrap();
    let line = fixture_line(&w.read(asset).unwrap(), &decision);
    let brd = "04_Requirements/BRD-SCOPE.md";
    let prd = "04_Requirements/PRD-BOOK-PRINT.md";
    let req = "04_Requirements/REQ-BOOK-PRINT-VALUE.md";
    let unchanged = "04_Requirements/REQ-BOOK-PRINT-UNCHANGED.md";
    let pbi = "05_Backlog/PBI-BOOK-PRINT-DEV.md";
    let tc = "08_Verification/Cases/TC-BOOK-PRINT.md";
    let plan = "09_Operations/PLAN-CLASS-SIGNUP.md";
    let facts = if green {
        "Development 12–18 + 18–26 + 10–16 + 8–14 (manual) + 8–15 days. March–June 79 days, 2 developers × .75 × .8 × .85."
    } else {
        "Paper first print and reprint of numbered BK-0138 keep room A and 14:00. Reprinting creates no new booking."
    };
    let source = format!("01_Sources/Assets/{}.md", hash(facts.as_bytes()));
    atomic_write(&w.path(&source).unwrap(), facts.as_bytes()).unwrap();
    let evd = fixture_evidence(w, &source, facts).await;
    let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
    let mut paths = vec![
        source.as_str(),
        q.as_str(),
        sibling.as_str(),
        "01_Sources/Assets/input.md",
    ];
    let tool = |id, name, args| fixture_reply(protocol, "", vec![call(0, id, name, args)]);
    let run = || {
        let mut cmd = chat_command(std::ffi::OsStr::new(env!("CARGO_BIN_EXE_pm-agent")), w);
        cmd.args(["--session", &session.id, "--independent"]);
        async move {
            let out = cmd.output().await.unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        }
    };
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let load = || store.load::<Session>(&session.id).unwrap();
    let pending = if green {
        "Eligibility, cancellation trigger and notifications remain unknown."
    } else {
        "Missing-number reprint remains unknown."
    };
    let mut drafts = vec![(
        brd,
        json!({"type":"brd","id":"BRD-SCOPE"}),
        format!("{decision}\n\n{pending} [[{q}]]"),
    )];
    if green {
        drafts.push((plan,json!({"type":"delivery_plan","id":"PLAN-CLASS-SIGNUP","advisory_only":true,"parents":[brd]}),format!("{decision}\n\nConditional March–June synthetic rehearsal only. 56–89 developer days vs 80.58 capacity, high-end shortage 8.42 days.\n\nQA effort unknown. July onward uncommitted. No approval.\n\n{pending} [[{q}]]")));
    } else {
        drafts.extend([
            (prd,json!({"type":"prd","id":"PRD-BOOK-PRINT","parents":[brd]}),facts.into()),
            (req,json!({"type":"requirement","id":"REQ-BOOK-PRINT-VALUE","parents":[prd],"requirement_kind":"FR","evidence":["EVD-REG"]}),facts.into()),
            (unchanged,json!({"type":"requirement","id":"REQ-BOOK-PRINT-UNCHANGED","parents":[prd],"requirement_kind":"FR","evidence":["EVD-REG"]}),"Reprint creates no new booking.".into()),
            (pbi,json!({"type":"pbi","id":"PBI-BOOK-PRINT-DEV","parents":[prd],"work_type":"feature","delivery_status":"proposed","satisfies":["REQ-BOOK-PRINT-VALUE"]}),"AC-01: Print BK-0138 with room A and 14:00.".into()),
            (tc,json!({"type":"testcase","id":"TC-BOOK-PRINT","workflow_status":"draft","requirements":[req],"covers_ac":["PBI-BOOK-PRINT-DEV#AC-01"]}),"Print BK-0138 and verify BK-0138, room A and 14:00 remain unchanged.".into())]);
    }
    for (path, mut meta, body) in drafts {
        meta["doc_status"] = json!("draft");
        meta["title"] = json!("Scope");
        meta["version"] = json!(1);
        meta["language"] = json!(w.language().unwrap());
        if path == req {
            paths.push(evd);
        }
        let content = note(meta.clone(), &format!("# Scope\n\n{body}")).unwrap();
        let mut checked = paths.clone();
        if path == unchanged {
            checked.retain(|p| *p != req);
        }
        let citations = checked.iter().map(|p| pin(p)).collect::<Vec<_>>();
        let args =
            json!({"path":path,"content":content,"expected_hash":null,"citations":citations});
        checked.push(asset);
        let mut units = assessment_values(&content, &source, facts);
        let applies = path == brd || path == plan;
        if applies {
            units[1]["evidence"] = json!([{"path":asset,"line":line}]);
            if path == brd {
                units[1]["applies_decisions"] = json!([d.id]);
            }
            for i in if path == brd { 2..3 } else { 3..5 } {
                units[i] = json!({"unit_id":i+1,"classification":"unknown","rationale":"Explicitly pending.","evidence":[]});
            }
        }
        let mut review = json!({"decision":"supported","checked_sources":checked,"assessments":units,"findings":[],"question":"","body":""});
        if *protocol == Protocol::Responses {
            review["decision_impact"] = Value::Null;
            for a in review["assessments"].as_array_mut().unwrap() {
                a.as_object_mut()
                    .unwrap()
                    .entry("applies_decisions")
                    .or_insert(Value::Null);
            }
        }
        let count = load().draft_reviews.len();
        if path == pbi || path == plan {
            let history_start = load().history.len();
            let mut bad = args.clone();
            if path == pbi {
                meta["satisfies"] = json!(["REQ-BOOK-PRINT-VALUE", "REQ-BOOK-PRINT-UNCHANGED"]);
                bad["content"] = json!(note(meta, &format!("# Scope\n\n{body}")).unwrap());
                bad["citations"]
                    .as_array_mut()
                    .unwrap()
                    .push(pin(unchanged));
            } else {
                bad["citations"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|p| p["path"] != *sibling);
            }
            queue.lock().unwrap().extend([
                tool("blocked", "write_draft", bad),
                fixture_reply(protocol, "Blocked.", vec![]),
            ]);
            run().await;
            assert!(!w.path(path).unwrap().exists());
            let s = load();
            assert_eq!(s.draft_reviews.len(), count);
            assert!(
                serde_json::to_string(&s.history[history_start..])
                    .unwrap()
                    .contains(if path == pbi {
                        "Scoped design needs one explicit requirement in satisfies"
                    } else {
                        "blocked_by_clarification"
                    }),
                "{path} {:?}",
                s.history.iter().rev().take(4).collect::<Vec<_>>()
            );
        }
        queue.lock().unwrap().extend([
            tool("write", "write_draft", args),
            tool("check", "submit_grounding_review", review),
            fixture_reply(protocol, "Pending.", vec![]),
        ]);
        let out = run().await;
        let s = load();
        let saved = w.read(path).unwrap_or_else(|_| {
            panic!(
                "{path} {out} {:?}",
                s.history.iter().rev().take(4).collect::<Vec<_>>()
            )
        });
        assert_eq!(s.draft_reviews.len(), count + 1);
        assert_eq!(s.draft_reviews.last().unwrap().packet.candidate, saved);
        assert!(saved.contains(&body));
        if path == brd {
            let receipts = serde_json::to_value(s.clarification_receipts(w).unwrap()).unwrap();
            assert_eq!(
                receipts[1]["adoption"][0]["state"], "reflected",
                "{receipts}"
            );
        }
        if path != unchanged {
            paths.push(path);
        }
    }
}

#[tokio::test]
async fn atomic_round_keeps_one_held_choice_through_first_brd_and_plan() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        delivery_focus(&w);
        atomic_write(&w.path("01_Sources/Assets/input.md").unwrap(), b"Input").unwrap();
        let ask = |question| json!({"question":question,"body":"See [[01_Sources/Assets/input.md]].","decision_impact":"decision","blocking_scope":"records","affected_paths":["04_Requirements/BRD-SCOPE.md"]});
        let mut first = ask("Eligibility?");
        first["related"] = json!([ask("First wave waitlist scope?")]);
        let (url, queue, _, server) = server(vec![fixture_reply(
            &protocol,
            "",
            vec![call(0, "ask", "ask_clarification", first)],
        )])
        .await;
        configure_chat(&w, url, &protocol);
        let cli = |args: Vec<&str>| {
            let mut cmd = chat_command(std::ffi::OsStr::new(env!("CARGO_BIN_EXE_pm-agent")), &w);
            cmd.args(args);
            async move {
                let out = cmd.output().await.unwrap();
                assert!(out.status.success(), "{out:?}");
                String::from_utf8(out.stdout).unwrap()
            }
        };
        cli(vec!["Prepare BRD and conditional plan."]).await;
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let start = load();
        assert_eq!(start.questions.len(), 2);
        for (i, kind, reply) in [
            (
                0,
                "deferred",
                "尚未定案；請標明影響、負責決策角色與最晚決策點，不要預填答案。",
            ),
            (1, "decision", WAIT_REPLY),
        ] {
            let path = &start.questions[i].path;
            queue.lock().unwrap().push_back(fixture_reply(
                &protocol,
                "",
                vec![call(
                    0,
                    kind,
                    "resolve_clarification",
                    json!({"path":path,"disposition":kind,"resolution":reply}),
                )],
            ));
            if i == 0 {
                queue
                    .lock()
                    .unwrap()
                    .push_back(fixture_reply(&protocol, "Pending.", vec![]));
            }
            cli(vec!["--session", &id, "--answer", path, reply]).await;
        }
        let preview = cli(vec!["--session", &id, "--finish-grilling"]).await;
        cli(vec![
            "--session",
            &id,
            "--finish-grilling",
            preview.split_whitespace().last().unwrap(),
        ])
        .await;
        deliver_under_hold(&w, &protocol, &queue, &load(), true).await;
        server.abort();
    }
}
