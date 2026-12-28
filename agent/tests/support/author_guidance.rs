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
pub(super) const REQUESTS: &str = "ChatCompletions en full cd902066960d7efc73f23c82b1e5cda83a7b319778f2c99ec2d085f23b4808bd 2d224956482d621f76cf2d9182b345ef08dc6940a7496c03fa32fa4bf7e4a351
ChatCompletions en delivery-focused e66ffecf3dc7117745cc015591aade6fcf68ae8be2de44827cdc6238a734037c 683a84010f62d6397edcec7bbf072c8e7c447e987ca5cbc8ee4e127ba9da9274
ChatCompletions zh-TW full 40dbbd99c7737545bf4a78e76e150a2ece5113a0acc47949e319c8a614f3afa5 fec53c4ff6db76df58edc3a4b3519acf7350fb751c5f29cbeba93d6c15bd7005
ChatCompletions zh-TW delivery-focused 96739839b7de7f5cde35513fc38bc8a263e3cf52efca502fa8a9d8b0ace6bc20 744b5eb79a3ccb997bd0c737e3984c8b00b4b3fde1c4a5f6da27ed5b191648e6
Responses en full 88ff2d0c0c77c7967bd52b744db135404c133a6093a045ffac95c24ccdfc377f 12cf18043723d4546b5aac31f2a5d3ca51c054d2d341445706058854fd22df82
Responses en delivery-focused 66d2a0061baa7309f2141c0fa963161e7ba6b38f23ce6eb59efaa397f8736d3b 6684f0ac24d41179b36288817f534a6c6dd87b806bb2b5c0f5ce28ae7c0a9d5b
Responses zh-TW full 650c48fc12dfc99cc2c853c7ee04100f6706383ce7ade59a143b5735d0917aa1 513b91980bf9ea815713d7b75ce14eb13239c75f1aea47a3db3c39ecff4a0fb2
Responses zh-TW delivery-focused 65a67ea920e90c7fba58ad655af910c22c26d8610e27052cb7e689e2e2e22b8b 8fdaa708185bc15e12c1111ee08c0575e0c9214d6acd261c07916697ecc17e18
";
