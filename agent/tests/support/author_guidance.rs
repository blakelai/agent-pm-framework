use super::*;

pub(super) fn chat_command(binary: &std::ffi::OsStr, w: &Workspace) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(binary);
    cmd.arg("--vault").arg(&w.root).arg("chat").env(
        "PM_AGENT_GLOBAL_CONFIG",
        w.root.join(".pm-agent/test-global.toml"),
    );
    cmd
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
            atomic_write(
                &w.path(".pm-agent/config.toml").unwrap(),
                toml::to_string(&config(url, protocol.clone()))
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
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
            atomic_write(
                &w.path(".pm-agent/config.toml").unwrap(),
                toml::to_string(&config(url, protocol.clone()))
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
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
            let tools = requests[0]["tools"].to_string();
            assert!(tools.contains("Reopen a passage with expected_sha256"));
            let schema = |name: &str| {
                requests[0]["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| t.get("function").unwrap_or(t))
                    .find(|t| t["name"] == name)
                    .unwrap()
            };
            assert!(
                schema("read_document")["parameters"]["properties"]["expected_sha256"].is_object()
            );
            assert!(
                !schema("query_context")["description"]
                    .as_str()
                    .unwrap()
                    .contains("expect_sha256")
            );
            server.abort();
        }
    }
}

// Complete serialized request and terminal context digests, in historical matrix order.
pub(super) const REQUESTS: &str = "ChatCompletions en full af244fd78f16245a5c853535c22a860528de52d45de92f16a8214c8a59300187 c700f3d4d4c1c8f7ffa7141dde0eb9a9ecd3d1727c2624bd27c4680eef8defe1
ChatCompletions en delivery-focused defc50f578f9c4e9a4f8e418d0ca39bb7af69553671037bc9e9568f3662ddc6c 75ba99bede2dd90e8cbccdecc52ac6b3457cb1797c531499399f562eef3f9a9a
ChatCompletions zh-TW full 6faf951440a0c97184de26399c309e3c96cfd9dcca1f0978df02cf6f141cee80 b4eebd1e7a88a0ce49d12d07b98990b3b635d1f34e43a7dbadc4e7041a6198ed
ChatCompletions zh-TW delivery-focused ad1487e69e9d14cd5aaca054c2b589528203e5dce063359ed03ad9f86060d60d 4f5184d7cc95fc9ad494dd4a623a266ad9224e379dd4eba8a13930909614a41a
Responses en full 1487e635242fc316d95041e491295f80b17c5fb5560ddbaf49c82216414d2639 ab341b0b3e2616c9c5425a9299bab1284c6a3a52c4d7a27630b85206e0c668c0
Responses en delivery-focused dc4e421d2e96aecac2a61cde4fec87ac5cbcef1ed75da98915b7c4e64bd0621f 7f57bf037cab3a46a24b235bdc2973d5d1696d0f635cc43f7708f5ef0617a007
Responses zh-TW full 49f4914a908de0b8673bc7d33dea9f2f58fb5fe922c481700e807c2d39aa7a44 3c10fa33286564021caf174070ec6c13f3bafeddbc4da662635bc484456f4176
Responses zh-TW delivery-focused d589f846b741037ff8cd7f02bd2a31dcd781d94a4a4f8fa50e337efbcee8f33c 374c5c002c52381e735ddfbb3d0c1eed4fe19b02902aba29002686787d03ffb6
";
