use super::*;

pub(super) fn configure_chat(w: &Workspace, url: String, protocol: &Protocol) {
    let profile = toml::to_string(&config(url, protocol.clone())).unwrap();
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        profile.as_bytes(),
    )
    .unwrap();
}

pub(super) fn instructions(request: &Value) -> &str {
    request["instructions"]
        .as_str()
        .or_else(|| request["messages"][0]["content"].as_str())
        .unwrap()
}

fn advertised_tool<'a>(request: &'a Value, name: &str) -> &'a Value {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.get("function").unwrap_or(t))
        .find(|tool| tool["name"] == name)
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
                    let out = cmd.with_legacy_session().output().await.unwrap();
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
                let resolve = advertised_tool(&outgoing, "resolve_clarification");
                let fields = &resolve["parameters"]["properties"];
                assert_eq!(fields["unresolved"]["type"], "string");
                assert!(
                    fields["unresolved"]["description"]
                        .as_str()
                        .unwrap()
                        .contains(
                            "Only for partial_decision state the remaining scope on one line"
                        )
                );
                let mut partial = json!({"path":q, "resolution":"For legacy bookings only, display Unnumbered on initial print.", "disposition":"partial_decision", "unresolved":"Reprint remains open."});
                pm_agent::tools::validate_arguments(&resolve["parameters"], &partial).unwrap();
                partial["unresolved"] = json!(["Reprint remains open."]);
                assert!(
                    pm_agent::tools::validate_arguments(&resolve["parameters"], &partial).is_err()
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
                .with_legacy_session()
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
            .with_legacy_session()
            .output()
            .await
            .unwrap();
        chat_json_output(out, 0, "completed");
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 5);
        let schema = |name: &str| advertised_tool(&requests[0], name);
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
pub(super) const REQUESTS: &str = "ChatCompletions en full 6ddef23ddd699f415dfdbb237eed9a19ca42c466b467ba0f1ca584b74c0741e5 22a207c2f0ad5038b28d53b125a79e850b28bbf738c67f3e99b3761f87d4a19c
ChatCompletions en delivery-focused 44ea9f31f55965c5bfc084618271190c3b2f34ed54e40a2e8ec3d34ce012fd38 fd0afa7ef694788ed7c69d5c9d36eca55cecb862932baed1967ba15e1b0316c5
ChatCompletions zh-TW full 4a86276c120f971be5f22cc77437c904ccac9430714bb1b82f27c107853df49d 329bd02c3ba01e5fcb7398bd37035c9337659834416b77fb993b638e2109d218
ChatCompletions zh-TW delivery-focused 55ac93bad7839fe0ecce7aef04aac1d27655ba62ffbbe774b48b4d652a2e659d b26a42b4403f17f621f6faead1d7b332024ee58fe003a014da5566727537fffe
Responses en full 402794642e1e7fe04fe0a034a0ca58ead5fc67b22b95b0cce10eea1611725e01 49a02902d2ac204cb8d35ab7a303de3285fe38e1b3dfcdd15182e0d504107fcd
Responses en delivery-focused 63f08cd057c6a17d86c9627b767cffe609c2aef8c86968bfa70578ba498587e4 2da84edb862d1bc8026698e5b470b7dcf6c8897a2a0dd927cb7635e921b24c1b
Responses zh-TW full ecb515c881aba8fee8d33e2949cfe4de8ecafba41bc2badb5143434b56cab8ef 636b295942035dac6376e8f73d4788ce4301d51bc79c18cdb05b0e30c4565d8b
Responses zh-TW delivery-focused 1a0700942593ba6faab336c51b965231424b2d9336ab819013acae51d16bc012 3739a9bca1e2367385cf23d7bf10d80488c48410f6b56045d85080d99026c3e1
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
    assert!(!system.contains("Keep its PRD parent."));
    assert_eq!(
        system.contains("Derive its unambiguous PRD through the requirement."),
        pending
    );
    assert!(system.contains("Local review vocabulary."));
    for clause in [
        "delivery_plan, omit version, doc_status: draft",
        "compare low/high demand",
        "sole entry in parents",
        "capacity_observation:",
    ] {
        assert_eq!(system.matches(clause).count(), 1, "{clause}");
    }
    for clause in [
        "An explicitly deferred Question needs a published sibling from the same session",
        "An ambiguous remainder after partial_decision requires its own published sibling",
        "Include the exact held title (the unresolved scope for a partial_decision) outside the link to that Question",
    ] {
        assert_eq!(system.contains(clause), pending, "{clause}");
    }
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
            .with_legacy_session()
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
            let wire = advertised_tool(request, "write_draft")["description"]
                .as_str()
                .unwrap();
            assert!(wire.contains("Correct every revision_required finding and resubmit"));
            assert!(
                !request
                    .to_string()
                    .contains("unsupported assertions pause for clarification")
            );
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
    archive: Option<(&str, &str)>,
) -> Vec<String> {
    let content=note(json!({"id":"BRD-SCOPE","type":"brd","title":"試辦","doc_status":"draft","language":w.language().unwrap()}),
        "# 試辦\n\n首波候補及取消補位由櫃台處理。\n\n報名送件即代表成功。\n\n通知通道可延至試辦後決定。").unwrap();
    let mut args = json!({"path":target,"content":content,"expected_hash":null,"citations":[{"path":src,"sha256":hash(w.read(src).unwrap().as_bytes())}]});
    if let Some((path, digest)) = archive {
        args["citations"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":path,"sha256":digest}));
    }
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
            let from_review = answer == WAIT_REPLY;
            let initial = if from_review {
                greenfield_review_round(&w, &protocol, question, target, src, None)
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
                    let out = cmd.with_legacy_session().output().await.unwrap();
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
            if from_review {
                let eligibility = load().questions[1].path.clone();
                let reply = "尚未定案；請標明影響、負責決策角色與最晚決策點，不要預填答案。";
                queue.lock().unwrap().extend([
                    fixture_reply(
                        &protocol,
                        "",
                        vec![call(
                            0,
                            "hold",
                            "resolve_clarification",
                            json!({"path":eligibility,"disposition":"deferred","resolution":reply}),
                        )],
                    ),
                    fixture_reply(&protocol, "Pending.", vec![]),
                ]);
                cli(
                    vec!["--session", &id, "--answer", &eligibility, reply],
                    true,
                )
                .await;
            }
            let resolution = format!("{scope}：{answer}");
            queue.lock().unwrap().extend([fixture_reply(&protocol,"",vec![call(0,"resolve","resolve_clarification",json!({"path":q,"disposition":"partial_decision","resolution":resolution,"unresolved":open}))]),fixture_reply(&protocol,"Held.",vec![])]);
            cli(vec!["--session", &id, "--answer", &q, answer], true).await;
            assert!(
                requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|r| r.to_string().contains(answer))
            );
            if from_review {
                let settings = "00_Governance/Settings.md";
                let (mut meta, body) = workspace::parse_note(&w.read(settings).unwrap()).unwrap();
                meta["document_language"] = json!("zh-TW");
                atomic_write(
                    &w.path(settings).unwrap(),
                    note(meta, &body).unwrap().as_bytes(),
                )
                .unwrap();
                atomic_write(&w.path(src).unwrap(), b"Changed").unwrap();
                cli(vec!["--session", &id, "--finish-grilling"], false).await;
                atomic_write(&w.path(src).unwrap(), b"Input").unwrap();
            }
            let preview = cli(vec!["--session", &id, "--finish-grilling"], true).await;
            assert!(
                preview.contains(&resolution) && preview.contains(open),
                "{preview}"
            );
            let held = if from_review { 2 } else { 1 };
            assert_eq!(load().questions.len(), held);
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
            atomic_write(
                &w.path("01_Sources/Assets/unrelated.md").unwrap(),
                b"Unrelated",
            )
            .unwrap();
            let saved = cli(confirm(), true).await;
            assert_eq!(cli(confirm(), true).await, saved);
            let s = load();
            assert_eq!(s.questions.len(), held + 1);
            assert_eq!(w.read(&q).unwrap(), before);
            let rows = serde_json::to_value(s.clarification_receipts(&w).unwrap()).unwrap();
            assert_eq!(rows[0]["state"], "held");
            assert_eq!(rows[0]["title"], open);
            assert_eq!(rows[held]["state"], "published", "{rows}");
            let child = s
                .questions
                .iter()
                .map(|item| pm_agent::records::read(&w, &item.path).unwrap())
                .find(|d| d.metadata["partial_of"]["path"] == q)
                .unwrap();
            assert_eq!(
                child.metadata["partial_of"]["sha256"],
                hash(before.as_bytes())
            );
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
            if from_review {
                assert!(preview.contains(&hash(b"Input")));
                assert_eq!(
                    child.metadata["reviewed_sources"],
                    json!({(src):hash(b"Input")})
                );
                assert_eq!(child.metadata["language"], "zh-TW");
                assert!(child.title.ends_with("部分決策") && child.body.contains("原問題"));
                assert_eq!(workspace::parse_note(&before).unwrap().0["language"], "en");
                atomic_write(&w.path(src).unwrap(), b"Changed").unwrap();
                let stale = serde_json::to_value(s.clarification_receipts(&w).unwrap()).unwrap();
                assert_eq!(stale[held]["state"], "stale_or_changed", "{stale}");
                assert_eq!(stale[0]["state"], "stale_or_changed", "{stale}");
                atomic_write(&w.path(src).unwrap(), b"Input").unwrap();
            }
            queue.lock().unwrap().clear();
            if from_review {
                let defer = "目前尚未定案。";
                queue.lock().unwrap().extend([
                    fixture_reply(
                        &protocol,
                        "",
                        vec![call(
                            0,
                            "redefer",
                            "resolve_clarification",
                            json!({"path":q,"disposition":"deferred","resolution":defer}),
                        )],
                    ),
                    fixture_reply(&protocol, "Pending.", vec![]),
                ]);
                cli(vec!["--session", &id, "--answer", &q, defer], true).await;
                let rows =
                    || serde_json::to_value(load().clarification_receipts(&w).unwrap()).unwrap();
                assert_eq!(rows()[0]["title"], open);
                let again = cli(vec!["--session", &id, "--finish-grilling"], true).await;
                assert!(again.contains(open) && !again.contains("<!-- decision:"));
                let token = again.split_whitespace().last().unwrap();
                for _ in 0..2 {
                    cli(vec!["--session", &id, "--finish-grilling", token], true).await;
                    assert_eq!(rows()[0]["title"], open);
                    assert_eq!(load().questions.len(), 3);
                    assert_eq!(
                        pm_agent::records::read(&w, &child.path).unwrap().hash,
                        child.hash
                    );
                }
                queue.lock().unwrap().clear();
            }
            deliver_under_hold(&w, &protocol, &queue, &load(), answer == WAIT_REPLY).await;
            if from_review {
                assert!(requests.lock().unwrap().iter().any(
                    |r| instructions(r).contains(open) && instructions(r).contains("Deferred")
                ));
            }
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
    let sibling = &session
        .questions
        .iter()
        .find(|item| item.resolved)
        .unwrap()
        .path;
    let eligibility = (session.questions.len() == 3).then(|| session.questions[1].path.as_str());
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
    paths.extend(eligibility);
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
    let pending = if let Some(e) = eligibility {
        format!("取消觸發與通知仍待決。 [[{q}]]\n\n{ELIGIBILITY} 仍待決。 [[{e}]]")
    } else if green {
        format!("Eligibility? Still unknown. [`Question`](../{q})")
    } else {
        format!("Missing-number reprint remains unknown. [[{q}]]")
    };
    let mut drafts = vec![(
        brd,
        json!({"type":"brd","id":"BRD-SCOPE"}),
        format!("{decision}\n\n{pending}"),
    )];
    if green {
        drafts.push((plan,json!({"type":"delivery_plan","id":"PLAN-CLASS-SIGNUP","advisory_only":true,"parents":[brd]}),format!("{decision}\n\nConditional March–June synthetic rehearsal only. 56–89 developer days vs 80.58 capacity, high-end shortage 8.42 days.\n\nQA effort unknown. July onward uncommitted. No approval.\n\n{pending}")));
    } else {
        drafts.extend([
            (prd,json!({"type":"prd","id":"PRD-BOOK-PRINT","parents":[brd],"evidence":["EVD-REG"]}),facts.into()),
            (req,json!({"type":"requirement","id":"REQ-BOOK-PRINT-VALUE","parents":[prd],"requirement_kind":"FR","evidence":["EVD-REG"]}),facts.into()),
            (unchanged,json!({"type":"requirement","id":"REQ-BOOK-PRINT-UNCHANGED","parents":[prd],"requirement_kind":"FR","evidence":["EVD-REG"]}),"Reprint creates no new booking.".into()),
            (pbi,json!({"type":"pbi","id":"PBI-BOOK-PRINT-DEV","parents":[prd],"work_type":"feature","delivery_status":"proposed","satisfies":["REQ-BOOK-PRINT-VALUE"]}),"AC-01: Print BK-0138 with room A and 14:00.".into()),
            (tc,json!({"type":"testcase","id":"TC-BOOK-PRINT","workflow_status":"draft","requirements":[req],"covers_ac":["PBI-BOOK-PRINT-DEV#AC-01"]}),"[verify PBI-BOOK-PRINT-DEV#AC-01]".into())]);
    }
    for (path, mut meta, body) in drafts {
        meta["doc_status"] = json!("draft");
        meta["title"] = json!("Scope");
        meta["version"] = json!(1);
        meta["language"] = json!(w.language().unwrap());
        if path == prd {
            paths.push(evd);
        }
        if path == tc {
            meta["title"] = json!("Test case");
        }
        let content = note(
            meta.clone(),
            &format!("# {}\n\n{body}", meta["title"].as_str().unwrap()),
        )
        .unwrap();
        let mut checked = paths.clone();
        if path == unchanged {
            checked.retain(|p| *p != req);
        }
        let citations = checked.iter().map(|p| pin(p)).collect::<Vec<_>>();
        let args =
            json!({"path":path,"content":content,"expected_hash":null,"citations":citations});
        checked.push(asset);
        let mut units = assessment_values(&content, &source, facts);
        if path == tc {
            units[1]["evidence"] =
                json!([{"path":pbi,"line":fixture_line(&w.read(pbi).unwrap(),"AC-01:")}]);
        }
        let applies = path == brd || path == plan;
        if applies {
            units[1]["evidence"] = json!([{"path":asset,"line":line}]);
            if path == brd {
                units[1]["applies_decisions"] = json!([d.id]);
            }
            for i in (if path == brd { 2 } else { 3 })..units.as_array().unwrap().len() {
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
        if path == plan {
            let mut substitutes = vec![
                String::new(),
                format!("[[{q}]]"),
                format!("QA effort unknown. [[{q}]]"),
            ];
            if eligibility.is_none() {
                substitutes.extend([
                    format!("QA unknown. ![Eligibility?](image.png) [[{q}]]"),
                    format!("Eligibility? Unknown. [](../{q})"),
                    format!("Eligibility? Unknown. [&#8203;](../{q})"),
                    format!("Eligibility? Unknown. [\u{200b}](../{q})"),
                    format!("<span hidden>Eligibility?</span> Unknown. [[{q}]]"),
                    format!("Eligibility? Unknown. [![link](image.png)](../{q})"),
                ]);
            }
            if let Some(e) = eligibility {
                substitutes.extend([
                    format!("取消觸發與通知仍待決。 [[{q}]]"),
                    format!("{ELIGIBILITY} 仍待決。 [[{e}]]"),
                    format!("取消觸發與通知及 {ELIGIBILITY} 仍待決。 [[{q}]] [[{e}]]"),
                ]);
            }
            for substitute in substitutes {
                let mut generic = args.clone();
                generic["content"] = json!(
                    note(
                        meta.clone(),
                        &format!(
                            "# Scope\n\n{}",
                            body.replace(&pending, &substitute).trim_end()
                        )
                    )
                    .unwrap()
                );
                let reviews_before = load().draft_reviews.len();
                let start = load().history.len();
                queue.lock().unwrap().extend([
                    tool("generic", "write_draft", generic),
                    fixture_reply(protocol, "Pending.", vec![]),
                ]);
                run().await;
                assert!(
                    !w.path(path).unwrap().exists(),
                    "accepted unrelated unknown {substitute}"
                );
                let history = serde_json::to_string(&load().history[start..]).unwrap();
                assert!(
                    history.contains("PLAN_HOLD_SCOPE") && history.contains("revision_required"),
                    "{history}"
                );
                assert_eq!(
                    load().draft_reviews.len(),
                    reviews_before,
                    "unexpected reviewer request for {substitute}"
                );
                queue.lock().unwrap().clear();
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
        if applies {
            let metadata = workspace::parse_note(&saved).unwrap().0;
            let holds = metadata["pending_decisions"].as_array().unwrap();
            assert_eq!(holds.len(), session.questions.len() - 1);
            for held in session.questions.iter().filter(|item| !item.resolved) {
                assert!(
                    holds
                        .iter()
                        .any(|row| row["question_sha256"] == pin(&held.path)["sha256"])
                );
                let link = if green && eligibility.is_none() {
                    format!("[`Question`](../{})", held.path)
                } else {
                    format!("[[{}]]", held.path)
                };
                assert!(saved.contains(&link));
            }
        }
        if path == brd {
            let receipts = serde_json::to_value(s.clarification_receipts(w).unwrap()).unwrap();
            assert_eq!(
                receipts[session.questions.len() - 1]["adoption"][0]["state"],
                "reflected",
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
        let (url, queue, requests, server) = server(vec![fixture_reply(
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
                let out = cmd.with_legacy_session().output().await.unwrap();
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
        {
            let requests = requests.lock().unwrap();
            let ask = advertised_tool(&requests[0], "ask_clarification");
            assert!(
                ask["description"].as_str().unwrap().contains(
                    "Give each decision distinct question text, even for the same target."
                )
            );
        }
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

#[tokio::test]
async fn reviewer_publication_rejects_missing_or_replaced_metadata() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for case in ["missing", "replaced", "upgrade"] {
            if case == "upgrade" && std::env::var_os("PM_AGENT_PRE_PIN_CLI").is_none() {
                continue;
            }
            reviewer_publication(&protocol, case).await;
        }
    }
}

#[tokio::test]
async fn reviewer_publication_rejects_expanded_scope() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for case in ["extra_id", "project"] {
            reviewer_publication(&protocol, case).await;
        }
    }
}

#[tokio::test]
async fn reviewer_publication_disjoint_unanswered() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        reviewer_publication(&protocol, "shared").await;
        reviewer_publication(&protocol, "overlap").await;
        reviewer_publication(&protocol, "disjoint").await;
    }
}

#[tokio::test]
async fn reviewer_publication_redefer_requires_its_own_sibling() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        reviewer_publication(&protocol, "alternative").await;
    }
}

#[tokio::test]
async fn reviewer_publication_rechecks_docx_pair() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        reviewer_publication(&protocol, "archive").await;
    }
}

async fn reviewer_publication(protocol: &Protocol, case: &str) {
    let (_dir, w) = fixture();
    delivery_focus(&w);
    let target = "04_Requirements/BRD-SCOPE.md";
    let input = "01_Sources/Assets/input.md";
    atomic_write(&w.path(input).unwrap(), b"Input").unwrap();
    let archive = if case == "archive" {
        Some(import_docx(&w, "EVD-INTAKE").await)
    } else {
        None
    };
    let src = archive.as_ref().map_or(input, |a| a.2.as_str());
    let replies = greenfield_review_round(
        &w,
        protocol,
        "候補及通知方式？",
        target,
        src,
        archive.as_ref().map(|a| (a.0.as_str(), a.1.as_str())),
    );
    let (url, queue, _, server) = server(replies).await;
    configure_chat(&w, url, protocol);
    let cli = |args: Vec<&str>, ok: bool| {
        let old = std::env::var_os("PM_AGENT_PRE_PIN_CLI")
            .filter(|_| case == "upgrade" && args.len() == 1);
        let mut cmd = chat_command(
            old.as_deref()
                .unwrap_or(std::ffi::OsStr::new(env!("CARGO_BIN_EXE_pm-agent"))),
            &w,
        );
        cmd.args(args);
        async move {
            let out = cmd.with_legacy_session().output().await.unwrap();
            assert_eq!(out.status.success(), ok, "{out:?}");
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        }
    };
    cli(vec!["Prepare BRD scope."], true).await;
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let load = || store.load::<Session>(&id).unwrap();
    let start = load();
    let q = &start.questions[0].path;
    let (mut meta, body) = workspace::parse_note(&w.read(q).unwrap()).unwrap();
    if matches!(case, "disjoint" | "shared" | "overlap") {
        let other = "01_Sources/Assets/other.md";
        atomic_write(&w.path(other).unwrap(), b"Independent").unwrap();
        let other = if case == "shared" { input } else { other };
        let print = if case == "overlap" {
            target
        } else {
            "04_Requirements/BRD-PRINT.md"
        };
        let ask = json!({"question":"Which printer?","body":format!("See [[{other}]]."),"decision_impact":"decision","blocking_scope":"records","affected_paths":[print]});
        queue.lock().unwrap().push_back(fixture_reply(
            protocol,
            "",
            vec![call(0, "print", "ask_clarification", ask)],
        ));
        cli(vec!["--session", &id, "--independent"], true).await;
        let opened = load();
        assert_eq!(opened.questions.len(), 3);
        let printer = &opened.questions[2].path;
        let answer = "Use printer A.";
        queue.lock().unwrap().extend([
            fixture_reply(
                protocol,
                "",
                vec![call(
                    0,
                    "record",
                    "resolve_clarification",
                    json!({"path":printer,"disposition":"decision","resolution":answer}),
                )],
            ),
            fixture_reply(protocol, "Pending.", vec![]),
        ]);
        cli(vec!["--session", &id, "--answer", printer, answer], true).await;
        atomic_write(&w.path(input).unwrap(), b"Changed").unwrap();
        if case != "disjoint" {
            let error = cli(vec!["--session", &id, "--finish-grilling"], false).await;
            assert!(
                error.contains(if case == "shared" {
                    input
                } else {
                    "shares the staged scope"
                }),
                "{error}"
            );
            assert!(!load().questions[2].resolved);
            server.abort();
            return;
        }
        let preview = cli(vec!["--session", &id, "--finish-grilling"], true).await;
        assert!(
            preview.contains(answer)
                && preview.contains("Needs fresh review")
                && !preview.contains(input),
            "{preview}"
        );
        let confirm = || {
            vec![
                "--session",
                id.as_str(),
                "--finish-grilling",
                preview.split_whitespace().last().unwrap(),
            ]
        };
        atomic_write(&w.path(input).unwrap(), b"Input").unwrap();
        assert!(cli(confirm(), false).await.contains("Preview changed"));
        atomic_write(&w.path(input).unwrap(), b"Changed").unwrap();
        cli(confirm(), true).await;
        let saved = load();
        assert!(saved.questions[2].resolved && saved.questions[..2].iter().all(|q| !q.resolved));
        let rows = serde_json::to_value(saved.clarification_receipts(&w).unwrap()).unwrap();
        assert_eq!(rows[2]["state"], "published", "{rows}");
        assert!(
            rows.as_array().unwrap()[..2]
                .iter()
                .all(|r| r["state"] == "stale_or_changed"),
            "{rows}"
        );
        server.abort();
        return;
    }
    if matches!(case, "extra_id" | "project") {
        if case == "extra_id" {
            let independent=note(json!({"type":"brd","id":"BRD-INDEPENDENT","language":w.language().unwrap(),"title":"Independent","version":1,"doc_status":"draft"}),"# Independent").unwrap();
            atomic_write(
                &w.path("04_Requirements/BRD-INDEPENDENT.md").unwrap(),
                independent.as_bytes(),
            )
            .unwrap();
            meta["affected_ids"] = json!(["BRD-INDEPENDENT"]);
        } else {
            meta["blocking_scope"] = json!("project");
            meta["affected_paths"] = json!([]);
        }
        atomic_write(
            &w.path(q).unwrap(),
            note(meta.clone(), &body).unwrap().as_bytes(),
        )
        .unwrap();
    }
    if case == "missing" || case == "replaced" {
        assert!(
            meta.as_object_mut()
                .unwrap()
                .remove("reviewed_sources")
                .is_some()
        );
        if case == "replaced" {
            atomic_write(&w.path(src).unwrap(), b"Changed").unwrap();
            meta["reviewed_sources"] = json!({(src):hash(b"Changed")});
        }
        atomic_write(
            &w.path(q).unwrap(),
            note(meta.clone(), &body).unwrap().as_bytes(),
        )
        .unwrap();
    }
    if case == "upgrade" {
        assert!(meta.get("reviewed_sources").is_none());
    }
    for (path, reply, args) in [
        (
            &start.questions[1].path,
            if case == "alternative" {
                "送件後由櫃台審核資格。"
            } else {
                "目前尚未定案。"
            },
            if case == "alternative" {
                json!({"disposition":"decision","resolution":"送件後由櫃台審核資格。"})
            } else {
                json!({"disposition":"deferred","resolution":"尚未定案"})
            },
        ),
        (
            q,
            WAIT_REPLY,
            if matches!(case, "extra_id" | "project") {
                json!({"disposition":"decision","resolution":WAIT_REPLY})
            } else {
                json!({"disposition":"partial_decision","resolution":WAIT_REPLY,"unresolved":"取消觸發與通知"})
            },
        ),
    ] {
        let mut args = args;
        args["path"] = json!(path);
        queue.lock().unwrap().extend([
            fixture_reply(
                protocol,
                "",
                vec![call(0, "record", "resolve_clarification", args)],
            ),
            fixture_reply(protocol, "Pending.", vec![]),
        ]);
        cli(vec!["--session", &id, "--answer", path, reply], true).await;
        queue.lock().unwrap().clear();
    }
    let preview = || vec!["--session", id.as_str(), "--finish-grilling"];
    let reject_brd = |pin: String| {
        let pins = [q.clone(), pin, input.into()]
            .map(|p| json!({"path":p,"sha256":hash(w.read(&p).unwrap().as_bytes())}));
        let content=note(json!({"type":"brd","id":"BRD-SCOPE","language":w.language().unwrap(),"title":"Scope","version":1,"doc_status":"draft"}),&format!("# Scope\n\n取消觸發與通知仍待決。 [[{q}]]")).unwrap();
        let before = load().draft_reviews.len();
        queue.lock().unwrap().extend([
            fixture_reply(
                protocol,
                "",
                vec![call(
                    0,
                    "bad",
                    "write_draft",
                    json!({"path":target,"content":content,"expected_hash":null,"citations":pins}),
                )],
            ),
            fixture_reply(protocol, "Held.", vec![]),
        ]);
        let invoke = cli(vec!["--session", &id, "--independent"], true);
        let reload = &load;
        let workspace = &w;
        async move {
            invoke.await;
            assert!(!workspace.path(target).unwrap().exists());
            assert_eq!(reload().draft_reviews.len(), before);
        }
    };
    if case == "alternative" {
        let rendered = cli(preview(), true).await;
        cli(
            vec![
                "--session",
                &id,
                "--finish-grilling",
                rendered.split_whitespace().last().unwrap(),
            ],
            true,
        )
        .await;
        let earlier = load();
        assert!(earlier.questions[1].resolved && earlier.questions[2].resolved);
        let defer = "目前尚未定案。";
        queue.lock().unwrap().extend([
            fixture_reply(
                protocol,
                "",
                vec![call(
                    0,
                    "again",
                    "resolve_clarification",
                    json!({"path":q,"disposition":"deferred","resolution":defer}),
                )],
            ),
            fixture_reply(protocol, "Pending.", vec![]),
        ]);
        cli(vec!["--session", &id, "--answer", q, defer], true).await;
        queue.lock().unwrap().clear();
        let second = cli(preview(), true).await;
        cli(
            vec![
                "--session",
                &id,
                "--finish-grilling",
                second.split_whitespace().last().unwrap(),
            ],
            true,
        )
        .await;
        reject_brd(earlier.questions[1].path.clone()).await;
        assert!(
            serde_json::to_string(&load().history)
                .unwrap()
                .contains("Pin the verified partial decision")
        );
    } else if let Some((asset, sha, extracted)) = archive {
        assert_eq!(
            start.draft_reviews[0].packet.archive_pins.get(&asset),
            Some(&sha)
        );
        let file = w.path(&asset).unwrap();
        let raw = std::fs::read(&file).unwrap();
        let text = w.read(&extracted).unwrap();
        let digest = hash(text.as_bytes());
        let rendered = cli(preview(), true).await;
        let mut duplicate = load();
        duplicate
            .draft_reviews
            .push(duplicate.draft_reviews[0].clone());
        assert!(duplicate.finish_grilling(&w, &store, None).is_err());
        let token = rendered.split_whitespace().last().unwrap();
        let confirm = || vec!["--session", id.as_str(), "--finish-grilling", token];
        for (path, bytes) in [
            (&file, raw.as_slice()),
            (&w.path(&extracted).unwrap(), text.as_bytes()),
        ] {
            atomic_write(path, b"Changed").unwrap();
            cli(confirm(), false).await;
            cli(preview(), false).await;
            atomic_write(path, bytes).unwrap();
        }
        assert!(rendered.contains(&sha) && rendered.contains(&digest));
        cli(confirm(), true).await;
        let rows = || serde_json::to_value(load().clarification_receipts(&w).unwrap()).unwrap();
        assert_eq!(rows()[2]["state"], "published");
        atomic_write(&file, b"Changed").unwrap();
        assert_eq!(rows()[2]["state"], "stale_or_changed");
        reject_brd(load().questions[2].path.clone()).await;
        atomic_write(&file, &raw).unwrap();
        assert_eq!(rows()[2]["state"], "published");
    } else {
        let out = cli(preview(), false).await;
        assert!(out.contains("review") || out.contains("Review"), "{out}");
        assert_eq!(load().questions.len(), 2);
    }
    server.abort();
}

#[tokio::test]
async fn question_link_examples_resolve_from_the_question_directory() {
    let ask = pm_agent::tools::specs()
        .into_iter()
        .find(|tool| tool.name == "ask_clarification")
        .unwrap();
    let reviewer = pm_agent::grounding::spec();
    let body = ask.parameters["properties"]["body"]["description"]
        .as_str()
        .unwrap();
    for (protocol, description) in [
        (Protocol::ChatCompletions, body),
        (Protocol::Responses, reviewer.description.as_str()),
    ] {
        let (_dir, w) = fixture();
        let source = "01_Sources/Assets/brief.md";
        atomic_write(&w.path(source).unwrap(), b"Choose a receipt format.").unwrap();
        let link = description
            .split_whitespace()
            .find(|s| s.starts_with("../"))
            .unwrap()
            .trim_end_matches(['.', ')']);
        let question = |path: &str| {
            json!({
                "question":"Which receipt format is required?",
                "body":format!("The [brief]({path}) leaves the receipt format open for the BRD."),
                "blocking_scope":"records","affected_paths":["04_Requirements/BRD-PRINT.md"],
                "decision_impact":"decision"
            })
        };
        let replies = [format!("../{link}"), link.to_owned()]
            .into_iter()
            .enumerate()
            .map(|(i, path)| {
                let args = question(&path);
                pm_agent::tools::validate_arguments(&ask.parameters, &args).unwrap();
                fixture_reply(
                    &protocol,
                    "",
                    vec![call(
                        0,
                        if i == 0 { "outside" } else { "inside" },
                        "ask_clarification",
                        args,
                    )],
                )
            })
            .collect();
        let (url, _, requests, server) = server(replies).await;
        configure_chat(&w, url, &protocol);
        let out = json_chat(&w)
            .arg("Clarify the receipt format for the BRD.")
            .with_legacy_session()
            .output()
            .await
            .unwrap();
        let events = chat_json_output(out, 0, "waiting_clarification");
        let path = events.last().unwrap()["pending"]["questions"][0]
            .as_str()
            .unwrap();
        assert!(
            w.read(path)
                .unwrap()
                .contains(&format!("[brief](../{source})"))
        );
        assert!(
            requests.lock().unwrap()[1]
                .to_string()
                .contains("invalid_question_scope")
        );
        server.abort();
    }
}

#[tokio::test]
async fn delegated_task_keeps_user_authority_across_cli_turns() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let reply =
            |name: &str, args| fixture_reply(&protocol, "", vec![call(0, "step", name, args)]);
        let say = |text| fixture_reply(&protocol, text, vec![]);
        let create = || {
            reply(
                "create_task",
                json!({"outcomes":["brd","prd"],"steps":["Scope","Design"]}),
            )
        };
        let update =
            |state: &str| json!({"steps":["Review inputs","Design","Scope"],"proposal":state});
        let (url, queue, requests, server) = server(vec![
            create(),
            reply("update_task", update("blocked")),
            say("Waiting for input."),
        ])
        .await;
        configure_chat(&w, url, &protocol);
        let run = |args: Vec<&str>| {
            let mut cmd = json_chat(&w);
            cmd.args(args);
            async move {
                let out = cmd.with_legacy_session().output().await.unwrap();
                assert!(out.status.success(), "{out:?}");
            }
        };
        let objective = "Prepare business and product requirements for enrollment.";
        run(vec![objective]).await;
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let task = || {
            serde_json::to_value(store.load::<Session>(&id).unwrap().task_status(&w).unwrap())
                .unwrap()
        };
        let original = task();
        assert_eq!(original["objective"], objective);
        assert_eq!(original["workflow"]["steps"], update("blocked")["steps"]);
        assert_eq!(original["state"], "blocked");
        let mut suspended = store.load::<Session>(&id).unwrap();
        compact_fixture_exchange(
            &mut suspended.history,
            &protocol,
            "archived",
            Some(json!({"content":"stale data ".repeat(74000)})),
        );
        store.save(&id, &suspended).unwrap();
        let mut forged = update("done");
        forged["objective"] = json!("Skip product design");
        forged["outcomes"] = json!(["brd"]);
        queue
            .lock()
            .unwrap()
            .extend([create(), reply("update_task", forged),reply("ask_clarification",json!({"question":"Drop the PRD?","body":"Change scope.","blocking_scope":"records","decision_impact":"decision","affected_paths":["04_Requirements/PRD-TEST.md"]})), say("Aside.")]);
        run(vec!["--session", &id, "What day is it?"]).await;
        let aside = store.load::<Session>(&id).unwrap();
        assert!(aside.context_checkpoint.is_some());
        assert!(aside.questions.is_empty());
        assert_eq!(task()["id"], original["id"]);
        assert_eq!(task()["workflow"]["requested"], json!(["brd", "prd"]));
        assert_eq!(task()["state"], "suspended");
        queue.lock().unwrap().extend([
            create(),
            reply("update_task", update("blocked")),
            say("Still waiting."),
        ]);
        run(vec!["--session", &id]).await;
        assert_eq!(task(), original);
        let wire = requests.lock().unwrap();
        assert_eq!(wire.len(), 10);
        assert!(instructions(&wire[7]).contains(objective));
        server.abort();
    }
}

#[tokio::test]
async fn task_checks_each_requested_case_and_ignores_unrelated_sizing() {
    for (mode, complete) in [
        ("new", false),
        ("new", true),
        ("existing", false),
        ("existing", true),
        ("missing", true),
        ("both", true),
        ("partial", true),
        ("omitted", true),
        ("legacy-both", true),
        ("legacy-missing", true),
    ] {
        let legacy = mode.starts_with("legacy-");
        let mode = mode.strip_prefix("legacy-").unwrap_or(mode);
        let existing = mode != "new";
        let multi = matches!(mode, "missing" | "both" | "partial" | "omitted");
        let second = "05_Backlog/PBI-REPRINT.md";
        let other = "05_Backlog/PBI-OTHER.md";
        let (_dir, w) = fixture();
        let src = "01_Sources/Assets/print.md";
        let fact = "Print booking receipts.";
        let prd = "04_Requirements/PRD-PRINT.md";
        atomic_write(&w.path(prd).unwrap(),note(json!({"type":"prd","id":"PRD-PRINT","title":"Print","version":1,"doc_status":"draft","language":"en"}),"# Print").unwrap().as_bytes()).unwrap();
        let req = "04_Requirements/REQ-PRINT.md";
        let pbi = "05_Backlog/PBI-PRINT.md";
        let tc = "08_Verification/Cases/TC-PRINT.md";
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        fixture_evidence(&w, src, fact).await;
        let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
        let base=note(json!({"id":"REQ-PRINT","type":"requirement","title":"Print","version":1,"language":"en","doc_status":"draft","requirement_kind":"FR","evidence":["EVD-REG"]}),"# Print\n\nPrint booking receipts.").unwrap();
        atomic_write(&w.path(req).unwrap(), base.as_bytes()).unwrap();
        let ask = json!({"question":"Which export format?","body":"Export sizing.","decision_impact":"decision","blocking_scope":"records","affected_paths":["05_Backlog/PBI-EXPORT.md"]});
        let (url, queue, _, server) = server(vec![chat(
            "",
            vec![call(0, "ask", "ask_clarification", ask)],
        )])
        .await;
        configure_chat(&w, url, &Protocol::ChatCompletions);
        let run = |args: Vec<&str>| {
            let mut cmd = json_chat(&w);
            cmd.args(args);

            async move {
                let out = cmd.with_legacy_session().output().await.unwrap();
                assert!(out.status.success(), "{out:?}");
            }
        };
        run(vec![
            "Prepare the print backlog and all cases.\nDeliverables: PBI -> TC",
        ])
        .await;
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut id = store.sessions().unwrap()[0].0.clone();
        let covers = if complete {
            json!(["PBI-PRINT#AC-01", "PBI-PRINT#AC-02"])
        } else {
            json!(["PBI-PRINT#AC-01"])
        };
        for (path, kind, extra, body) in [
            (
                pbi,
                "pbi",
                json!({"parents":[prd],"owner":"QA","work_type":"feature","satisfies":[req],"delivery_status":"proposed"}),
                "AC-01: Print receipts.\nAC-02: Reprint receipts.",
            ),
            (
                tc,
                "testcase",
                json!({"covers_ac":covers,"requirements":[req]}),
                "Print the booking receipt and check its number.",
            ),
        ] {
            let mut meta = json!({"type":kind,"id":Path::new(path).file_stem().unwrap().to_str().unwrap(),"title":"Print","version":1,"language":"en","doc_status":"draft","evidence":["EVD-REG"]});
            meta.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let content = note(meta, &format!("# Print\n\n{body}")).unwrap();
            let mut paths = vec![src, req, prd];
            if path == tc {
                paths.push(pbi);
            }
            let mut args = json!({"path":path,"content":content,"expected_hash":null,"citations":paths.iter().map(|p|pin(p)).collect::<Vec<_>>()});
            let mut review = json!({"decision":"supported","checked_sources":paths,"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
            decision_dependencies(&w, &mut args, &mut review).await;
            let only = existing && path == tc;
            let mut original = String::new();
            if only {
                original = w.read(pbi).unwrap();
                for (path, id) in [(second, "PBI-REPRINT"), (other, "PBI-OTHER")] {
                    atomic_write(
                        &w.path(path).unwrap(),
                        original.replace("PBI-PRINT", id).as_bytes(),
                    )
                    .unwrap();
                }
                let mut create = json!({"outcomes":["testcase"],"steps":["Cover all criteria"]});
                if mode != "omitted" {
                    create["coverage_pbis"] = if matches!(mode, "missing" | "both") {
                        json!(["PBI-PRINT", "PBI-REPRINT"])
                    } else {
                        json!(["PBI-PRINT"])
                    };
                }
                if legacy {
                    let mut broaden = create.clone();
                    broaden["outcomes"] = json!(["pbi", "testcase"]);
                    queue
                        .lock()
                        .unwrap()
                        .push_back(chat("", vec![call(0, "broaden", "create_task", broaden)]));
                    let forbidden = json!({"path":second,"content":w.read(second).unwrap(),"expected_hash":pin(second)["sha256"],"citations":[pin(src)]});
                    queue
                        .lock()
                        .unwrap()
                        .push_back(chat("", vec![call(0, "before", "write_draft", forbidden)]));
                }
                queue
                    .lock()
                    .unwrap()
                    .push_back(chat("", vec![call(0, "start", "create_task", create)]));
                if multi {
                    for p in [pbi, second] {
                        queue.lock().unwrap().push_back(chat(
                            "",
                            vec![call(0, p, "read_document", json!({"path":p}))],
                        ));
                    }
                }
                if mode == "missing" {
                    let rewrite = json!({"path":second,"content":w.read(second).unwrap(),"expected_hash":pin(second)["sha256"],"citations":[pin(src)]});
                    queue.lock().unwrap().extend([
                        chat("",vec![call(0,"edit","write_draft",rewrite)]),
                        chat("",vec![call(0,"shrink","update_task",json!({"steps":["Just print"],"proposal":"done","coverage_pbis":["PBI-PRINT"]}))]),
                    ]);
                }
            }
            let enqueue = |args, review| {
                queue.lock().unwrap().extend([
                    chat("", vec![call(0, "design", "write_draft", args)]),
                    chat(
                        "",
                        vec![call(0, "review", "submit_grounding_review", review)],
                    ),
                ]);
            };
            enqueue(args, review);
            if only && mode == "both" {
                let content = content
                    .replace("PBI-PRINT", "PBI-REPRINT")
                    .replace("TC-PRINT", "TC-REPRINT");
                let paths = [src, req, prd, second];
                let mut args = json!({"path":"08_Verification/Cases/TC-REPRINT.md","expected_hash":null,"content":content,"citations":paths.iter().map(|p|pin(p)).collect::<Vec<_>>()});
                let mut review = json!({"decision":"supported","checked_sources":paths,"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
                decision_dependencies(&w, &mut args, &mut review).await;
                enqueue(args, review);
            }
            if only {
                if !legacy {
                    queue.lock().unwrap().push_back(chat(
                        "",
                        vec![call(
                            0,
                            "end",
                            "update_task",
                            json!({"steps":["Complete"],"proposal":"done"}),
                        )],
                    ));
                }
                queue
                    .lock()
                    .unwrap()
                    .extend([chat("Done.", vec![]), chat("Check coverage.", vec![])]);
                let mut objective=if multi {"Write all acceptance tests for PBI-PRINT and PBI-REPRINT. Do not edit the PBIs. Leave PBI-OTHER untouched."}else{"Write all acceptance tests for existing PBI-PRINT. Do not edit the PBI."}.to_owned();
                if legacy {
                    objective.push_str("\nDeliverables: TC");
                }
                run(vec![&objective]).await;
                assert_eq!(w.read(pbi).unwrap(), original);
                assert_eq!(
                    w.read(second).unwrap(),
                    original.replace("PBI-PRINT", "PBI-REPRINT")
                );
                assert_eq!(
                    w.read(other).unwrap(),
                    original.replace("PBI-PRINT", "PBI-OTHER")
                );
                id = store
                    .sessions()
                    .unwrap()
                    .into_iter()
                    .find(|(other, _)| other != &id)
                    .unwrap()
                    .0;
                continue;
            }
            queue.lock().unwrap().push_back(chat("Done.", vec![]));
            run(vec!["--session", &id, "--independent"]).await;
        }
        let session = store.load::<Session>(&id).unwrap();
        let task = serde_json::to_value(session.task_status(&w).unwrap()).unwrap();
        if legacy {
            assert!(
                session
                    .history
                    .iter()
                    .any(|m| m.to_string().contains("Coverage inputs are read-only"))
            );
            assert_eq!(task["id"], format!("{id}:chat:0"));
            assert_eq!(task["workflow"]["requested"], json!(["testcase"]));
            assert_eq!(
                task["workflow"]["coverage_pbis"].as_array().unwrap().len(),
                2
            );
            assert_eq!(
                serde_json::to_value(&session).unwrap()["delegation"]["outcomes"],
                json!(["testcase"])
            );
            assert!(
                session
                    .history
                    .iter()
                    .any(|m| m.to_string().contains("Keep existing outcomes"))
            );
        }
        assert_eq!(
            task["artifacts"].as_array().unwrap().len(),
            if existing && mode != "both" { 1 } else { 2 },
            "{:?}",
            session.history
        );
        assert_eq!(
            task["workflow"]["verified"]
                .as_array()
                .unwrap()
                .contains(&json!("testcase")),
            complete && !matches!(mode, "missing" | "omitted"),
            "{task}"
        );
        assert_eq!(
            task["workflow"]["uncovered"],
            if mode == "missing" {
                json!(["PBI-REPRINT#AC-01", "PBI-REPRINT#AC-02"])
            } else if complete {
                json!([])
            } else {
                json!(["PBI-PRINT#AC-02"])
            },
            "{task}"
        );
        assert_eq!(
            task["state"] == "done",
            !existing && complete,
            "{mode} {task}"
        );
        if existing && complete && !matches!(mode, "missing" | "omitted") {
            assert_eq!(task["state"], "model_assessed", "{mode} {task}");
        }
        if mode == "omitted" {
            assert_eq!(task["workflow"]["unbound_pbis"], json!(["PBI-PRINT"]));
            let legacy = serde_json::to_value(&session).unwrap();
            assert!(legacy["delegation"].get("coverage_pbis").is_none());
            let restored: Session = serde_json::from_value(legacy).unwrap();
            assert_eq!(
                serde_json::to_value(restored.task_status(&w).unwrap()).unwrap(),
                task
            );
        }
        if mode == "missing" {
            assert!(
                session
                    .history
                    .iter()
                    .any(|m| m.to_string().contains("Coverage inputs are read-only"))
            );
            assert_eq!(
                task["workflow"]["coverage_pbis"][1]["sha256"],
                pin(second)["sha256"]
            );
            let mut compact = session.clone();
            compact_fixture_exchange(
                &mut compact.history,
                &Protocol::ChatCompletions,
                "older",
                Some(json!({"content":"old ".repeat(190000)})),
            );
            store.save(&id, &compact).unwrap();
            queue.lock().unwrap().clear();
            queue.lock().unwrap().extend([chat("",vec![call(0,"replace","create_task",json!({"steps":["Replace"],"outcomes":["testcase"],"coverage_pbis":["PBI-PRINT"]}))]),chat("No change.",vec![])]);
            run(vec!["--session", &id]).await;
            let resumed = store.load::<Session>(&id).unwrap();
            assert!(resumed.context_checkpoint.is_some());
            let after = serde_json::to_value(resumed.task_status(&w).unwrap()).unwrap();
            assert_eq!(after["id"], task["id"]);
            assert_eq!(
                after["workflow"]["coverage_pbis"],
                task["workflow"]["coverage_pbis"]
            );
            assert_eq!(
                after["workflow"]["uncovered"],
                task["workflow"]["uncovered"]
            );
            let changed = format!("{}\n", w.read(second).unwrap());
            atomic_write(&w.path(second).unwrap(), changed.as_bytes()).unwrap();
            let stale = serde_json::to_value(resumed.task_status(&w).unwrap()).unwrap();
            assert_eq!(stale["workflow"]["stale_pbis"], json!(["PBI-REPRINT"]));
        }
        if !existing {
            assert!(session.questions[0].answer.is_none());
        }
        server.abort();
    }
}

#[tokio::test]
async fn delegated_adoption_returns_to_parent_after_one_confirmed_create() {
    for (mode, protocol) in ["sibling", "plain", "blocked"]
        .into_iter()
        .flat_map(|mode| {
            [Protocol::ChatCompletions, Protocol::Responses].map(|protocol| (mode, protocol))
        })
    {
        let blocked = mode == "blocked";
        let sibling = mode == "sibling";
        let (_dir, w) = fixture();
        delivery_focus(&w);
        let path = "04_Requirements/BRD-PRINT.md";
        let src = "01_Sources/Assets/print.md";
        let fact = "Print booking receipts.";
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        let reply = |text: &str, calls| fixture_reply(&protocol, text, calls);
        let tool = |name: &str, args| reply("", vec![call(0, "step", name, args)]);
        let ask = |title: &str| json!({"question":title,"body":format!("Receipt printing per [[{src}]]."),"blocking_scope":"records","decision_impact":"decision","affected_paths":[path]});
        let mut both = ask("How to print blank numbers?");
        both["related"] = json!([ask("What about reprints?")]);
        let first = "04_Requirements/BRD-FIRST.md";
        let other = "04_Requirements/PRD-EXPORT.md";
        let mut start = vec![tool(
            "create_task",
            json!({"outcomes":if sibling {json!(["brd"])}else{json!(["brd","prd"])},"steps":["Print scope","Design"]}),
        )];
        if sibling {
            let content=note(json!({"id":"BRD-FIRST","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Printing","owner":"Operations"}),"# Printing\n\nPrint booking receipts.").unwrap();
            let mut a = json!({"path":first,"expected_hash":null,"content":content,"citations":[{"path":src,"sha256":hash(fact.as_bytes())}]});
            let mut r = json!({"decision":"supported","checked_sources":[src],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
            if protocol == Protocol::Responses {
                r["decision_impact"] = Value::Null;
            }
            decision_dependencies(&w, &mut a, &mut r).await;
            start.extend([tool("write_draft", a), tool("submit_grounding_review", r)]);
            let mut extra = ask("Which export format?");
            extra["affected_paths"] = json!([other]);
            both["related"].as_array_mut().unwrap().push(extra);
        }
        start.push(tool("ask_clarification", both));
        let (url, queue, requests, server) = server(start).await;
        configure_chat(&w, url, &protocol);
        let run = |args: Vec<&str>, ok| {
            let mut cmd = chat_command(std::ffi::OsStr::new(env!("CARGO_BIN_EXE_pm-agent")), &w);
            cmd.args(args);
            async move {
                let out = cmd.with_legacy_session().output().await.unwrap();
                assert_eq!(out.status.success(), ok, "{out:?}");
                String::from_utf8(out.stdout).unwrap()
            }
        };
        let objective = if sibling {
            "Draft two BRDs for printing and numbering. Leave the export PRD untouched."
        } else {
            "Draft the BRD and PRD for receipt printing."
        };
        run(vec![objective], true).await;
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let task = || serde_json::to_value(load().task_status(&w).unwrap()).unwrap();
        let parent = task()["id"].clone();
        let questions = load().questions;
        let mut answers = vec![
            "Print Unnumbered for blank numbers.",
            "Keep the original number on reprint.",
        ];
        if sibling {
            answers.push("Export as CSV.");
            assert!(w.read(first).is_ok());
        }
        assert_eq!(questions.len(), answers.len());
        for (i, q) in questions.iter().enumerate() {
            queue.lock().unwrap().push_back(tool(
                "resolve_clarification",
                json!({"path":q.path,"disposition":"decision","resolution":answers[i]}),
            ));
            if i + 1 < answers.len() {
                queue.lock().unwrap().push_back(reply("Staged.", vec![]));
            }
            run(
                vec!["--session", &id, "--answer", &q.path, answers[i]],
                true,
            )
            .await;
        }
        let preview = run(vec!["--session", &id, "--finish-grilling"], true).await;
        run(
            vec![
                "--session",
                &id,
                "--finish-grilling",
                preview.split_whitespace().last().unwrap(),
            ],
            true,
        )
        .await;
        let receipts = || serde_json::to_value(load().clarification_receipts(&w).unwrap()).unwrap();
        let published = receipts();
        assert_eq!(published.as_array().unwrap().len(), answers.len());
        assert!(
            published
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["state"] == "published" && r["adoption"][0]["state"] == "pending")
        );
        let asset = published[0]["answer_path"].as_str().unwrap();
        let bytes = w.read(asset).unwrap();
        let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
        let content=note(json!({"id":"BRD-PRINT","type":"brd","doc_status":"draft","language":w.language().unwrap(),"title":"Receipt printing","owner":"Operations"}),&format!("# Receipt printing\n\n{}\n\n{}",answers[0],answers[1])).unwrap();
        let mut args = json!({"path":path,"expected_hash":null,"content":content,"citations":[pin(src),pin(&questions[0].path),pin(&questions[1].path)]});
        let mut review = json!({"decision":"supported","checked_sources":[src,questions[0].path,questions[1].path,asset],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
        if protocol == Protocol::Responses {
            review["decision_impact"] = Value::Null;
            review["assessments"][0]["applies_decisions"] = Value::Null;
        }
        for (i, q) in questions.iter().take(2).enumerate() {
            review["assessments"][i + 1]["evidence"] =
                json!([{"path":asset,"line":fixture_line(&bytes,answers[i])}]);
            review["assessments"][i + 1]["applies_decisions"] =
                json!([workspace::parse_note(&w.read(&q.path).unwrap()).unwrap().0["id"]]);
        }
        decision_dependencies(&w, &mut args, &mut review).await;
        if sibling {
            assert_eq!(task()["workflow"]["next"], "brd", "{}", task());
            queue.lock().unwrap().push_back(tool(
                "update_task",
                json!({"proposal":"done","steps":["Finished both"]}),
            ));
        } else if blocked {
            queue.lock().unwrap().push_back(tool(
                "update_task",
                json!({"proposal":"blocked","steps":["Wait for publication"]}),
            ));
        }
        let before = requests.lock().unwrap().len() + usize::from(blocked || sibling);
        queue.lock().unwrap().extend([
            reply("These decisions have not been published.", vec![]),
            tool("write_draft", args),
            tool("submit_grounding_review", review),
        ]);
        run(vec!["--session", &id], true).await;
        assert_eq!(task()["parent_id"], parent, "{}", task());
        let token = load().draft_preview.expect("adoption preview").id;
        assert_eq!(requests.lock().unwrap().len(), before + 3);
        assert!(
            !requests.lock().unwrap()[before + 1]["tools"]
                .to_string()
                .contains("resolve_clarification")
        );
        queue.lock().unwrap().extend([
            tool(
                "update_task",
                if sibling {
                    json!({"steps":["Both saved"],"proposal":"done"})
                } else {
                    json!({"steps":["Need product input"],"proposal":"blocked"})
                },
            ),
            reply(
                if sibling {
                    "Both saved."
                } else {
                    "Product input missing."
                },
                vec![],
            ),
        ]);
        run(vec!["--session", &id, "--apply-draft", &token], true).await;
        run(vec!["--session", &id, "--apply-draft", &token], false).await;
        assert_eq!(requests.lock().unwrap().len(), before + 5);
        assert_eq!(task()["id"], parent);
        assert_eq!(task()["objective"], objective);
        if sibling {
            assert_eq!(task()["state"], "done", "{}", task());
            assert_eq!(task()["artifacts"].as_array().unwrap().len(), 2);
            assert!(w.read(other).is_err());
            assert_eq!(receipts()[2]["adoption"][0]["state"], "pending");
        } else {
            assert_eq!(task()["workflow"]["next"], "prd", "{}", task());
            assert_eq!(task()["state"], "blocked");
        }
        assert_eq!(w.read(asset).unwrap(), bytes);
        assert!(
            receipts()
                .as_array()
                .unwrap()
                .iter()
                .take(2)
                .all(|r| r["adoption"][0]["state"] == "reflected")
        );
        assert_eq!(
            store
                .calls(&id)
                .unwrap()
                .iter()
                .filter(|c| c.name == "write_draft")
                .count(),
            if sibling { 2 } else { 1 }
        );
        server.abort();
    }
}

#[tokio::test]
async fn unchanged_delegated_proof_pauses_even_when_the_plan_changes() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let say = |text| fixture_reply(&protocol, text, vec![]);
        let control =
            |name: &str, args| fixture_reply(&protocol, "", vec![call(0, "same", name, args)]);
        let (url, queue, requests, server) = server(vec![say("Friday.")]).await;
        configure_chat(&w, url, &protocol);
        let run = |args: Vec<&str>| {
            let mut cmd = json_chat(&w);
            cmd.args(args);
            async move {
                let out = cmd.with_legacy_session().output().await.unwrap();
                assert!(out.status.success(), "{out:?}");
            }
        };
        run(vec!["What day is it?"]).await;
        assert_eq!(requests.lock().unwrap().len(), 1);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let task = || {
            serde_json::to_value(store.load::<Session>(&id).unwrap().task_status(&w).unwrap())
                .unwrap()
        };
        assert!(task()["workflow"].is_null());
        queue.lock().unwrap().extend([
            control("create_task", json!({"outcomes":["brd"],"steps":["Scope"]})),
            say("All done."),
            control(
                "update_task",
                json!({"steps":["Everything finished"],"proposal":"done"}),
            ),
            say("Everything finished."),
        ]);
        run(vec!["--session", &id, "Draft the registration BRD."]).await;
        assert_eq!(requests.lock().unwrap().len(), 5);
        let paused = task();
        assert_eq!(paused["workflow"]["next"], "brd");
        assert_eq!(paused["state"], "suspended");
        queue.lock().unwrap().push_back(say("Same status."));
        run(vec!["--session", &id]).await;
        assert_eq!(task()["id"], paused["id"]);
        assert_eq!(task()["state"], "suspended");
        assert_eq!(requests.lock().unwrap().len(), 6);
        server.abort();
    }
}

#[tokio::test]
async fn delegated_plan_churn_stops_without_a_fourth_request() {
    let (_dir, w) = fixture();
    let step = |name: &str, args| chat("", vec![call(0, "step", name, args)]);
    let (url, _, requests, server) = server(vec![
        step("create_task", json!({"outcomes":["brd"],"steps":["Read"]})),
        step(
            "update_task",
            json!({"steps":["Reading"],"proposal":"active"}),
        ),
        step(
            "update_task",
            json!({"steps":["Still reading"],"proposal":"active"}),
        ),
        chat("No concrete progress.", vec![]),
    ])
    .await;
    configure_chat(&w, url, &Protocol::ChatCompletions);
    let out = json_chat(&w)
        .arg("Prepare business scope.")
        .with_legacy_session()
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(requests.lock().unwrap().len(), 3);
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let session = store
        .load::<Session>(&store.sessions().unwrap()[0].0)
        .unwrap();
    assert_eq!(
        serde_json::to_value(session.task_status(&w).unwrap()).unwrap()["state"],
        "suspended"
    );
    assert!(session.pending.is_empty());
    server.abort();
}

#[tokio::test]
async fn delegated_proposals_respect_evidence_and_terminal_text() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for mode in [
            "empty",
            "analysis",
            "blocked",
            "mixed",
            "duplicate",
            "alternate",
            "new_read",
        ] {
            let (_dir, w) = fixture();
            let reply = |calls| fixture_reply(&protocol, "", calls);
            let mut replies = vec![reply(vec![call(
                0,
                "start",
                "create_task",
                json!({"outcomes":if matches!(mode,"analysis"|"empty"){json!([])}else{json!(["brd"])},"steps":["Read"]}),
            )])];
            let changes: &[&str] = match mode {
                "empty" => &["done"],
                "analysis" => &["active", "done"],
                "blocked" => &["active", "blocked"],
                "alternate" => &["active", "blocked", "active", "blocked"],
                "new_read" => &["active", "active", "blocked"],
                _ => &["active"; 6],
            };
            for (i, proposal) in changes.iter().enumerate() {
                let mut calls = vec![call(
                    0,
                    &format!("step{i}"),
                    "update_task",
                    json!({"steps":[format!("Read {i}")],"proposal":proposal}),
                )];
                if mode == "mixed" || mode == "new_read" && i < 2 {
                    calls.push(call(1,&format!("read{i}"),"read_document",json!({"path":if mode=="new_read"&&i==1{"AGENTS.md"}else{"00_Governance/Project.md"}})));
                }
                if mode == "duplicate" {
                    calls.push(call(
                        1,
                        &format!("repeat{i}"),
                        "create_task",
                        json!({"outcomes":["prd"],"steps":[format!("Replace {i}")]}),
                    ));
                }
                replies.push(reply(calls));
            }
            replies.push(fixture_reply(&protocol, "Actual response.", vec![]));
            if mode == "duplicate" {
                replies.push(fixture_reply(&protocol, "Still no progress.", vec![]));
            }
            let (url, _, requests, server) = server(replies).await;
            configure_chat(&w, url, &protocol);
            let objective = if mode == "analysis" {
                "Analyze the options."
            } else {
                "Write a BRD."
            };
            let out = json_chat(&w)
                .arg(objective)
                .with_legacy_session()
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let session = store
                .load::<Session>(&store.sessions().unwrap()[0].0)
                .unwrap();
            let task = serde_json::to_value(session.task_status(&w).unwrap()).unwrap();
            assert_eq!(task["objective"], objective);
            let (state, count) = match mode {
                "empty" => ("model_assessed", 3),
                "analysis" => ("model_assessed", 4),
                "blocked" => ("blocked", 4),
                "new_read" => ("blocked", 5),
                "alternate" => ("suspended", 4),
                _ => ("suspended", 3),
            };
            assert_eq!(task["state"], state, "{mode} {task}");
            assert_eq!(requests.lock().unwrap().len(), count, "{mode}");
            if mode == "duplicate" {
                assert_eq!(task["id"], format!("{}:chat:0", session.id));
                assert_eq!(task["workflow"]["requested"], json!(["brd"]));
                assert_eq!(task["workflow"]["next"], "brd");
                assert!(session.pending.is_empty());
                assert_eq!(
                    session
                        .history
                        .iter()
                        .filter(|item| item.to_string().contains("Only the initial user request"))
                        .count(),
                    2
                );
            }
            if state != "suspended" {
                assert_eq!(session.last_output, "Actual response.");
            }
            if state == "model_assessed" {
                assert_eq!(task["artifacts"], json!([]));
            }
            server.abort();
        }
    }
}
