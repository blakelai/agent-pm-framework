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
                assert!(prompt.contains("omit version, doc_status: draft"));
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
pub(super) const REQUESTS: &str = "ChatCompletions en full f47a287fc3712e8bc7215e1b482fa2bbc9568a0a27938aab296ad3cce7346ed0 c700f3d4d4c1c8f7ffa7141dde0eb9a9ecd3d1727c2624bd27c4680eef8defe1
ChatCompletions en delivery-focused 67d8e693b8ede4d7d17919a14c007ec6be00edacca70c0ff1881551d97aaeb36 75ba99bede2dd90e8cbccdecc52ac6b3457cb1797c531499399f562eef3f9a9a
ChatCompletions zh-TW full 1bfe80465ac5f68cd9a949eeed1dfaf69964c547ff3611b34e0a7c3607968553 b4eebd1e7a88a0ce49d12d07b98990b3b635d1f34e43a7dbadc4e7041a6198ed
ChatCompletions zh-TW delivery-focused 3d1d91893fc896d188be5f9e4662f5e8133ac893b016a24e944314c7fb692d32 4f5184d7cc95fc9ad494dd4a623a266ad9224e379dd4eba8a13930909614a41a
Responses en full 8c5213616eb3a7877b13be211c377e259b7142b4a8e94515df2b7902e91db7fc ab341b0b3e2616c9c5425a9299bab1284c6a3a52c4d7a27630b85206e0c668c0
Responses en delivery-focused 2b59576d488a3102dcd8d4a87b827dae36bb569fb0bd557e73b9e69d12d2fcfa 7f57bf037cab3a46a24b235bdc2973d5d1696d0f635cc43f7708f5ef0617a007
Responses zh-TW full 72f708900f31c42bc086759c63939ea24a3c6ab37cf8b5c6086ba8bf4a8d13df 3c10fa33286564021caf174070ec6c13f3bafeddbc4da662635bc484456f4176
Responses zh-TW delivery-focused 9a9c575cbf4f5d78014a77ebf289d114ad731a7a234d8e1bbd6bf9c970756a22 374c5c002c52381e735ddfbb3d0c1eed4fe19b02902aba29002686787d03ffb6
";
