#[path = "support/session_contract.rs"]
mod session_contract;
use axum::{Json, Router, extract::State, http::StatusCode, response::IntoResponse, routing::post};
use pm_agent::{
    config::{self, Config, McpConfig, Protocol},
    mcp::Mcp,
    provider::{Call, Event, Provider},
    runtime::{self, Runtime, Session, Status},
    store, tools,
    workspace::{self, Workspace, atomic_write, hash, note},
};
use serde_json::{Value, json};
use session_contract::{config, fixture};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

type Queue = Arc<Mutex<VecDeque<String>>>;

fn confirm_phase(w: &Workspace, store: &store::Store, s: &mut Session) {
    let preview = s.finish_grilling(w, store, None).unwrap();
    let digest = preview.split_whitespace().last().unwrap();
    s.finish_grilling(w, store, Some(digest)).unwrap();
}

#[tokio::test]
async fn missing_governance_failure_names_the_file_before_any_model_request() {
    let (_dir, w) = fixture();
    let missing = "90_Agent/Evidence-and-Clarification-Policy.md";
    std::fs::remove_file(w.path(missing).unwrap()).unwrap();
    let cfg = config("http://127.0.0.1:9/v1".into(), Protocol::ChatCompletions);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut s, "Synthetic legacy workspace diagnosis")
        .unwrap();
    let (tx, mut rx) = events();
    rt.run(&mut s, None, &tx, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Failed);
    assert!(s.request_ledger.as_ref().unwrap().requests.is_empty());
    let error = s.error.as_deref().unwrap();
    assert!(
        error.contains(missing),
        "File path is missing from diagnostic: {error}"
    );
    assert!(
        error.contains(w.root.to_str().unwrap()),
        "Vault root is missing: {error}"
    );
    assert!(
        error.contains("os error 2"),
        "Underlying cause is missing: {error}"
    );
    let saved: Session = rt.store.load(&s.id).unwrap();
    assert_eq!(saved.error, s.error);
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|event| matches!(event, Event::Notice(text) if text.contains(missing) && text.contains("os error 2"))));
}

#[tokio::test]
async fn image_inputs_roundtrip_both_protocols_and_resume_without_persisting_base64() {
    use base64::Engine;
    use pm_agent::chat_images;
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let response = match protocol {
            Protocol::ChatCompletions => chat("Synthetic image receipt", vec![]),
            Protocol::Responses => format!(
                "data: {}\n\n",
                json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Synthetic image receipt"}]}]}})
            ),
        };
        let (url, _, requests, server) = server(vec![response.clone(), response]).await;
        let cfg = config(url, protocol.clone());
        let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
        let mut session = Session::new(&cfg, "workflow").unwrap();
        let pixels = [255, 0, 0, 255, 0, 255, 0, 255];
        let path = "Reference image.png";
        image::save_buffer(w.root.join(path), &pixels, 2, 1, image::ColorType::Rgba8).unwrap();
        let image = chat_images::Image::from_file(&w, path).unwrap();
        rt.input_with_images(&mut session, "", &[image]).unwrap();
        let stored = session.history[0].clone();
        assert_eq!(chat_images::labels(&stored), ["[Image 1 · 2×1 PNG]"]);
        assert!(!stored.to_string().contains("base64"));
        let reference = &stored["content"][1]["image"];
        let source =
            pm_agent::records::read(&w, reference["source_note"].as_str().unwrap()).unwrap();
        assert_eq!(source.metadata["review_status"], "pending");
        assert_eq!(source.metadata["asset_representation"], "normalized_png");
        assert_eq!(reference["selected_file_name"], path);
        assert!(source.metadata["original_name"].is_null());
        rt.run(&mut session, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(session.status, Status::Completed, "{:?}", session.error);
        let mut resumed: Session = rt.store.load(&session.id).unwrap();
        assert_eq!(resumed.history[0], stored);
        rt.input(&mut resumed, "Retain the image in the next request")
            .unwrap();
        rt.run(&mut resumed, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(resumed.status, Status::Completed);
        for request in requests.lock().unwrap().iter() {
            assert!(!request.to_string().contains("pm_image"));
            let field = if protocol == Protocol::Responses {
                "input"
            } else {
                "messages"
            };
            let user = request[field]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["role"] == "user")
                .unwrap();
            let url = if protocol == Protocol::Responses {
                assert_eq!(user["content"][0]["type"], "input_text");
                assert_eq!(user["content"][1]["type"], "input_image");
                user["content"][1]["image_url"].as_str().unwrap()
            } else {
                assert_eq!(user["content"][0]["type"], "text");
                assert_eq!(user["content"][1]["type"], "image_url");
                user["content"][1]["image_url"]["url"].as_str().unwrap()
            };
            let png = base64::engine::general_purpose::STANDARD
                .decode(url.strip_prefix("data:image/png;base64,").unwrap())
                .unwrap();
            assert_eq!(
                image::load_from_memory(&png).unwrap().to_rgba8().as_raw(),
                &pixels
            );
        }
        assert_eq!(requests.lock().unwrap().len(), 2);
        // Missing assets stop before a new attempt; no silent text-only fallback.
        std::fs::remove_file(w.path(reference["path"].as_str().unwrap()).unwrap()).unwrap();
        rt.input(&mut resumed, "Missing image must block sending")
            .unwrap();
        rt.run(&mut resumed, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(resumed.status, Status::Failed);
        assert_eq!(resumed.request_ledger.unwrap().requests.len(), 2);
        assert_eq!(requests.lock().unwrap().len(), 2);
        assert!(resumed.error.unwrap().contains("Image unavailable"));
        server.abort();
    }
}

#[test]
fn image_references_reject_tampering_escape_and_oversize_without_changing_history() {
    use pm_agent::chat_images;
    let (_dir, w) = fixture();
    let image = chat_images::Image::from_rgba(1, 1, &[255; 4]).unwrap();
    let saved = chat_images::save(&w, std::slice::from_ref(&image)).unwrap();
    assert_eq!(
        chat_images::save(&w, std::slice::from_ref(&image)).unwrap()[0].path,
        saved[0].path
    );
    assert!(chat_images::save(&w, &vec![image; 5]).is_err());
    let original = chat_images::message("Test".into(), &saved);
    for (field, bad) in [
        ("path", json!("01_Sources/Assets/../../secret.png")),
        ("path", json!("00_Governance/Project.md")),
        ("sha256", json!("bad")),
        ("width", json!(100)),
        ("bytes", json!(chat_images::MAX_IMAGE_BYTES + 1)),
    ] {
        let mut altered = original.clone();
        altered["content"][1]["image"][field] = bad;
        assert!(chat_images::hydrate(&w, &[altered], &Protocol::Responses).is_err());
    }
    let path = w.path(&saved[0].path).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let mut altered = bytes.clone();
    *altered.last_mut().unwrap() ^= 1;
    std::fs::write(&path, altered).unwrap();
    assert!(
        chat_images::hydrate(
            &w,
            std::slice::from_ref(&original),
            &Protocol::ChatCompletions
        )
        .is_err()
    );
    std::fs::remove_file(&path).unwrap();
    #[cfg(unix)]
    {
        let external = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(external.path(), bytes).unwrap();
        std::os::unix::fs::symlink(external.path(), &path).unwrap();
        assert!(
            chat_images::hydrate(&w, std::slice::from_ref(&original), &Protocol::Responses)
                .is_err()
        );
    }
    assert_eq!(original, chat_images::message("Test".into(), &saved));
}

#[tokio::test]
async fn image_clarification_answer_records_receipt_without_resolving_or_approving() {
    use pm_agent::chat_images;
    let (_dir, w) = fixture();
    let (url, _, _, server) = server(vec![chat("", vec![call(0, "ask", "ask_clarification", json!({"question":"Which workflow is required?","body":"Provide the workflow diagram."}))])]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut s, "Synthetic clarification fixture").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingClarification);
    let question = s.questions[0].path.clone();
    let image = chat_images::Image::from_rgba(1, 1, &[255; 4]).unwrap();
    rt.answer_with_images(&mut s, &question, "", &[image])
        .unwrap();
    assert!(!s.questions[0].resolved);
    assert!(s.questions[0].answer.is_none());
    assert!(
        s.history
            .last()
            .unwrap()
            .to_string()
            .contains("attachment does not establish source review")
    );
    assert_eq!(s.status, Status::Ready);
    assert!(s.pending.is_empty());
    let saved: Session = rt.store.load(&s.id).unwrap();
    assert_eq!(chat_images::labels(saved.history.last().unwrap()).len(), 1);
    server.abort();
}

#[tokio::test]
async fn chat_activity_streams_preserve_service_reasoning_and_actual_tool_results() {
    let (_dir, w) = fixture();
    let reason = format!(
        "data: {}\n\n",
        json!({"choices":[{"delta":{"reasoning_content":"SERVICE_REASONING"}}]})
    );
    let first = format!(
        "{reason}{}",
        chat(
            "Checking the project.",
            vec![call(0, "inspect-call", "list_documents", json!({}))]
        )
    );
    let (url, _, requests, server) = server(vec![first, chat("Final reply.", vec![])]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open(w, cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut s, "Synthetic activity fixture").unwrap();
    let (tx, mut rx) = events();
    rt.run(&mut s, None, &tx, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed);
    let entries = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
    let phases = entries
        .iter()
        .filter_map(|e| {
            if let Event::Progress { message, .. } = e {
                Some(message.as_str())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        phases,
        [
            "Preparing conversation and active Skills",
            "Waiting for model response",
            "Waiting for model response"
        ]
    );
    assert!(
        entries
            .iter()
            .any(|e| matches!(e, Event::Reasoning(text) if text == "SERVICE_REASONING"))
    );
    assert!(
        !entries
            .iter()
            .any(|e| matches!(e, Event::Text(text) if text.contains("SERVICE_REASONING")))
    );
    assert!(entries.iter().any(|e| matches!(e, Event::Tool { call, state: pm_agent::execution::ToolState::Running, result: None } if call.id == "inspect-call")));
    assert!(entries.iter().any(
        |e| matches!(e, Event::Tool { call, result: Some(_), .. } if call.id == "inspect-call")
    ));
    let saved: Session = rt.store.load(&s.id).unwrap();
    assert_eq!(
        saved.reasoning_summaries.values().collect::<Vec<_>>(),
        vec!["SERVICE_REASONING"]
    );
    assert!(saved.history.iter().any(|i| i["role"] == "tool"));
    assert!(
        !serde_json::to_string(&saved.history)
            .unwrap()
            .contains("Waiting for model response")
    );
    // Display-only compatible fields do not alter the next request's wire contract.
    assert!(
        !requests.lock().unwrap()[1]
            .to_string()
            .contains("SERVICE_REASONING")
    );
    server.abort();
}

#[tokio::test]
async fn responses_public_summary_stream_is_separate_from_opaque_continuation_items() {
    let data = [
        json!({"type":"response.reasoning_summary_text.delta","output_index":0,"summary_index":0,"delta":"PUBLIC_SUMMARY"}),
        json!({"type":"response.output_text.delta","delta":"Reply"}),
        json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"reasoning","id":"r1","encrypted_content":"OPAQUE","summary":[{"type":"summary_text","text":"PUBLIC_SUMMARY"}]},{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Reply"}]}]}}),
    ].iter().map(|v| format!("data: {v}\n\n")).collect::<String>();
    let (url, _, _, server) = server(vec![data]).await;
    let cfg = config(url, Protocol::Responses);
    let provider = Provider::new(cfg.active().unwrap().clone()).unwrap();
    let (tx, mut rx) = events();
    let completion = provider
        .complete("Synthetic", &[], &[], &tx, &CancellationToken::new())
        .await
        .unwrap();
    let entries = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
    assert_eq!(
        entries
            .iter()
            .filter(|e| matches!(e, Event::Reasoning(_)))
            .count(),
        1
    );
    assert!(
        entries
            .iter()
            .any(|e| matches!(e, Event::Text(t) if t == "Reply"))
    );
    assert!(!entries.iter().any(|e| format!("{e:?}").contains("OPAQUE")));
    let mut history = vec![];
    provider.append_completion(&mut history, &completion);
    assert_eq!(history[0]["encrypted_content"], "OPAQUE");
    server.abort();
}

fn budget_chat(text: &str, calls: Vec<Value>, usage: Value) -> String {
    chat(text, calls).replace(
        "data: [DONE]",
        &format!(
            "data: {}\n\ndata: [DONE]",
            json!({"choices":[],"usage":usage})
        ),
    )
}

#[tokio::test]
async fn budget_attempt_is_durable_before_dispatch_and_cancellation_keeps_unknown_usage() {
    let (_dir, w) = fixture();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = config(
        format!("http://{}/v1", listener.local_addr().unwrap()),
        Protocol::ChatCompletions,
    );
    cfg.session_limits.max_total_tokens = Some(100);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Cancellation fixture").unwrap();
    let seen = Arc::new(tokio::sync::Notify::new());
    let state = (
        w.path(".pm-agent/runtime.sqlite3").unwrap(),
        s.id.clone(),
        seen.clone(),
    );
    async fn handler(
        State((path, id, seen)): State<(std::path::PathBuf, String, Arc<tokio::sync::Notify>)>,
    ) -> impl IntoResponse {
        let store = pm_agent::store::Store::open(&path).unwrap();
        let s: Session = store.load(&id).unwrap();
        let attempts = &s.request_ledger.unwrap().requests;
        assert_eq!(attempts.len(), 1);
        assert!(matches!(
            attempts[0].state,
            pm_agent::budget::State::Started
        ));
        assert!(attempts[0].finished_at.is_none());
        seen.notify_one();
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        (
            [("content-type", "text/event-stream")],
            chat("late", vec![]),
        )
    }
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/v1/chat/completions", post(handler))
                .with_state(state),
        )
        .await
        .unwrap()
    });
    let cancel = CancellationToken::new();
    let (tx, _) = events();
    let (result, _) = tokio::join!(rt.run(&mut s, None, &tx, &cancel), async {
        tokio::time::timeout(std::time::Duration::from_secs(5), seen.notified())
            .await
            .unwrap();
        cancel.cancel();
    });
    result.unwrap();
    assert_eq!(s.status, Status::Cancelled);
    let mut s: Session = rt.store.load(&s.id).unwrap();
    assert!(matches!(
        s.request_ledger.as_ref().unwrap().requests[0].state,
        pm_agent::budget::State::Cancelled
    ));
    assert_eq!(
        pm_agent::budget::summary(s.request_ledger.as_ref()).complete_total_tokens,
        None
    );
    s.request_continue();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::LimitReached);
    assert_eq!(s.request_ledger.unwrap().requests.len(), 1);
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn budget_cli_ignores_legacy_request_cap_and_query_remains_local() {
    let (_dir, w) = fixture();
    let (url, _, requests, server) = server(vec![chat("Done.", vec![])]).await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    cfg.session_limits.max_requests = Some(0);
    let path = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .args([
            "--vault",
            w.root.to_str().unwrap(),
            "chat",
            "Synthetic zero limit",
        ])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(requests.lock().unwrap().len(), 1);
    let store =
        pm_agent::store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let s: Session = store.load(&id).unwrap();
    assert_eq!(s.status, Status::Completed);
    assert_eq!(s.request_ledger.unwrap().requests.len(), 1);
    cfg.providers.get_mut("fixture").unwrap().model.clear();
    cfg.mcp.insert(
        "not-started".into(),
        McpConfig::Stdio {
            command: "this-command-must-not-run".into(),
            args: vec![],
            env_names: vec![],
            allowed_tools: Some(vec![]),
        },
    );
    atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .args([
            "--vault",
            w.root.to_str().unwrap(),
            "budget",
            "--session",
            &id,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["limits"]["max_requests"].is_null());
    assert_eq!(report["observations"]["recorded_attempts"], 1);
    assert!(report["observations"]["complete_total_tokens"].is_null());
    assert!(report["pause_reason"].is_null());
    assert_eq!(requests.lock().unwrap().len(), 1);
    server.abort();
}

#[tokio::test]
async fn interactive_execution_ignores_legacy_caps_beyond_one_hundred_requests() {
    let (_dir, w) = fixture();
    let mut script = (0..105)
        .map(|i| {
            chat(
                "",
                vec![call(
                    0,
                    &format!("read-{i}"),
                    "read_document",
                    json!({"path":"00_Governance/Settings.md"}),
                )],
            )
        })
        .collect::<Vec<_>>();
    script.push(chat("Completed after 105 tool rounds.", vec![]));
    script.push(chat("Continued.", vec![]));
    let (url, _, requests, server) = server(script).await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    cfg.max_steps = 1;
    cfg.session_limits.max_requests = Some(0);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Exercise continued work").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert_eq!(requests.lock().unwrap().len(), 106);
    assert!(s.pending.is_empty());
    assert_eq!(rt.store.calls(&s.id).unwrap().len(), 105);
    let id = s.id.clone();
    drop(rt);
    let rt = Runtime::open(w, cfg).await.unwrap();
    let mut s: Session = rt.store.load(&id).unwrap();
    rt.input(&mut s, "Continue this saved session").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed);
    assert_eq!(requests.lock().unwrap().len(), 107);
    assert_eq!(s.request_ledger.unwrap().requests.len(), 107);
    server.abort();
}

#[tokio::test]
async fn manual_cancellation_stops_long_running_chat_and_preserves_completed_tools() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (_dir, w) = fixture();
    let count = Arc::new(AtomicUsize::new(0));
    let (progress, mut requests) = tokio::sync::watch::channel(0usize);
    async fn handler(
        State((count, progress)): State<(Arc<AtomicUsize>, tokio::sync::watch::Sender<usize>)>,
    ) -> impl IntoResponse {
        let n = count.fetch_add(1, Ordering::SeqCst) + 1;
        progress.send_replace(n);
        if n == 41 {
            std::future::pending::<()>().await;
        }
        (
            [("content-type", "text/event-stream")],
            chat(
                "",
                vec![call(
                    0,
                    &format!("read-{n}"),
                    "read_document",
                    json!({"path":"00_Governance/Settings.md"}),
                )],
            ),
        )
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = config(
        format!("http://{}/v1", listener.local_addr().unwrap()),
        Protocol::ChatCompletions,
    );
    let state = (count.clone(), progress);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/v1/chat/completions", post(handler))
                .with_state(state),
        )
        .await
        .unwrap()
    });
    let rt = Runtime::open(w, cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Continue until cancelled").unwrap();
    let cancel = CancellationToken::new();
    let (tx, _) = events();
    let (result, ()) = tokio::join!(
        async {
            let run = rt.run(&mut s, None, &tx, &cancel);
            tokio::pin!(run);
            tokio::select! {
                result = &mut run => result,
                () = cancel.cancelled() => tokio::time::timeout(std::time::Duration::from_secs(10), run)
                    .await.expect("Runtime did not stop within 10 seconds after cancellation"),
            }
        },
        async {
            // Bound inactivity, not the cumulative duration of 40 persisted
            // tool turns on a shared runner. Only request 41 hangs on purpose.
            loop {
                let seen = *requests.borrow_and_update();
                if seen == 41 {
                    break;
                }
                assert!(seen < 41);
                tokio::time::timeout(std::time::Duration::from_secs(10), requests.changed())
                    .await
                    .unwrap_or_else(|_| panic!("No fixture progress after request {seen}"))
                    .expect("Fixture stopped before the cancellation point");
            }
            cancel.cancel();
        }
    );
    result.unwrap();
    assert_eq!(s.status, Status::Cancelled);
    assert_eq!(count.load(Ordering::SeqCst), 41);
    let saved: Session = rt.store.load(&s.id).unwrap();
    assert_eq!(saved.status, Status::Cancelled);
    assert_eq!(rt.store.calls(&s.id).unwrap().len(), 40);
    assert_eq!(
        serde_json::to_value(saved.turn_result()).unwrap(),
        "interrupted"
    );
    assert_eq!(
        serde_json::to_value(saved.task_status(&rt.workspace).unwrap()).unwrap()["state"],
        "suspended"
    );
    let ledger = saved.request_ledger.unwrap();
    assert_eq!(ledger.requests.len(), 41);
    assert!(matches!(
        ledger.requests.last().unwrap().state,
        pm_agent::budget::State::Cancelled
    ));
    server.abort();
}

fn submit_correction(turn: &pm_agent::steering::Turn, text: &str) {
    turn.submit(pm_agent::steering::Input {
        turn_id: turn.id().into(),
        text: text.into(),
    })
    .unwrap();
}

#[tokio::test]
async fn steering_replaces_a_confirmed_preview_before_dispatch_and_requires_new_review() {
    let (_dir, w) = fixture();
    let quoted = "Integer durations from 1 through 7 are valid.";
    let args = grounding_args(&w, quoted);
    let path = args["path"].as_str().unwrap().to_owned();
    let review = supported_review(
        "01_Sources/Assets/grounding.txt",
        args["content"].as_str().unwrap(),
        &format!("「{quoted}」"),
    );
    let (url, _, requests, server) = server(vec![
        chat(
            "",
            vec![call(0, "old-preview", "write_draft", args.clone())],
        ),
        review.clone(),
        chat("", vec![call(0, "old-preview", "write_draft", args)]),
        review,
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "[preview-drafts] Propose the PRD.")
        .unwrap();
    let (tx, mut rx) = events();
    let cancel = CancellationToken::new();
    rt.run(&mut s, None, &tx, &cancel).await.unwrap();
    assert_eq!(s.status, Status::WaitingDraftReview);
    let old = s.draft_preview.as_ref().unwrap().id.clone();
    rt.confirm_draft(&mut s, &old).unwrap();
    let turn = pm_agent::steering::Turn::default();
    submit_correction(&turn, "Reconsider the proposal before writing.");
    rt.run_with_turn(&mut s, None, &tx, &cancel, &turn)
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingDraftReview, "{:?}", s.error);
    assert_ne!(s.draft_preview.as_ref().unwrap().id, old);
    assert_eq!(s.draft_reviews.len(), 2);
    assert!(rt.confirm_draft(&mut s, &old).is_err());
    assert!(!w.path(&path).unwrap().exists());
    assert!(rt.store.calls(&s.id).unwrap().is_empty());
    let saved: Session = rt.store.load(&s.id).unwrap();
    let receipt = &saved.steering[0];
    assert_eq!(receipt.superseded_preview.as_deref(), Some(old.as_str()));
    assert_eq!(receipt.superseded_calls, ["old-preview"]);
    assert!(receipt.source.is_none());
    assert_eq!(
        receipt.sha256,
        hash(b"Reconsider the proposal before writing.")
    );
    assert!(saved.history.iter().any(|item| {
        item["content"]
            .as_str()
            .is_some_and(|text| text.ends_with("Reconsider the proposal before writing."))
    }));
    assert!(!w.path(&s.run_path()).unwrap().exists());
    let request = requests.lock().unwrap()[2].to_string();
    assert!(request.contains("superseded_by_correction"));
    assert!(request.contains("Reconsider the proposal"));
    assert!(!request.contains("draft_saved"));
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|event| matches!(event,
        Event::Tool { state: pm_agent::execution::ToolState::Superseded, call, .. } if call.id == "old-preview")));
    server.abort();
}

#[tokio::test]
async fn steering_during_dispatched_tool_is_saved_until_reconciliation_and_never_replays_it() {
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    type StateData = (Arc<AtomicUsize>, Arc<tokio::sync::Notify>);
    async fn handler(
        State((calls, sent)): State<StateData>,
        Json(message): Json<Value>,
    ) -> axum::response::Response {
        if message.get("id").is_none() {
            return StatusCode::ACCEPTED.into_response();
        }
        let result = match message["method"].as_str().unwrap() {
            "initialize" => {
                json!({"protocolVersion":message["params"]["protocolVersion"],"capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}})
            }
            "tools/list" => {
                json!({"tools":[{"name":"echo","inputSchema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}}]})
            }
            "tools/call" => {
                calls.fetch_add(1, Ordering::SeqCst);
                sent.notify_one();
                std::future::pending().await
            }
            _ => unreachable!(),
        };
        Json(json!({"jsonrpc":"2.0","id":message["id"],"result":result})).into_response()
    }
    let (_dir, w) = fixture();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mcp_url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let sent = Arc::new(tokio::sync::Notify::new());
    let app = Router::new()
        .route("/mcp", post(handler))
        .with_state((calls.clone(), sent.clone()));
    let mcp_server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let (url, _, requests, model_server) = server(vec![
        chat(
            "",
            vec![
                call(
                    0,
                    "unknown",
                    "mcp_fixture_echo",
                    json!({"text":"Synthetic action"}),
                ),
                call(
                    1,
                    "later",
                    "read_document",
                    json!({"path":"00_Governance/Settings.md"}),
                ),
            ],
        ),
        chat("Continued with corrected scope.", vec![]),
    ])
    .await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    cfg.mcp.insert(
        "fixture".into(),
        McpConfig::Http {
            url: mcp_url,
            bearer_token_env: None,
            allowed_tools: None,
        },
    );
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut s, "Use the local synthetic MCP fixture.")
        .unwrap();
    let (tx, mut rx) = events();
    let cancel = CancellationToken::new();
    rt.run(&mut s, None, &tx, &cancel).await.unwrap();
    assert_eq!(s.status, Status::WaitingApproval);
    let approved = s.pending[0].local_id().to_owned();
    rt.decision(&mut s, true).unwrap();
    let turn = pm_agent::steering::Turn::default();
    let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(
            rt.run_with_turn(&mut s, Some(approved), &tx, &cancel, &turn),
            async {
                sent.notified().await;
                submit_correction(&turn, "Continue with local analysis only.");
            }
        )
    })
    .await
    .unwrap();
    result.unwrap();
    assert_eq!(s.status, Status::NeedsReconciliation);
    assert_eq!(rt.store.calls(&s.id).unwrap()[0].status, "started");
    assert!(s.steering.is_empty());
    let correction_id = s.deferred_steering.as_ref().unwrap().id.clone();
    let paused = chat_json_output(
        json_chat(&w)
            .args(["--session", &s.id])
            .output()
            .await
            .unwrap(),
        2,
        "needs_reconciliation",
    );
    assert_eq!(
        paused.last().unwrap()["pending"]["deferred_correction_id"],
        correction_id
    );
    assert_eq!(requests.lock().unwrap().len(), 1);
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|event| matches!(event,
        Event::Steering(pm_agent::steering::Feedback::Deferred { correction_id: id, .. }) if id == correction_id)));
    drop(rt);
    let rt = Runtime::open(w.clone(), cfg).await.unwrap();
    let mut s: Session = rt.store.load(&s.id).unwrap();
    rt.reconcile(&mut s, "Fixture service confirms receipt.")
        .unwrap();
    rt.run(&mut s, None, &tx, &cancel).await.unwrap();
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(rt.store.calls(&s.id).unwrap()[0].status, "reconciled");
    assert_eq!(rt.store.calls(&s.id).unwrap().len(), 1);
    assert!(s.deferred_steering.is_none());
    assert_eq!(s.steering[0].correction_id, correction_id);
    assert_eq!(s.steering[0].turn_id, turn.id());
    assert_eq!(s.steering[0].superseded_calls, ["later"]);
    let request = requests.lock().unwrap()[1].to_string();
    assert!(request.contains("Fixture service confirms receipt"));
    assert!(request.contains("Continue with local analysis only"));
    assert!(request.contains("superseded_by_correction"));
    model_server.abort();
    mcp_server.abort();
}

#[tokio::test]
async fn steering_interrupts_read_only_grounding_without_reconciliation_or_draft_write() {
    use std::time::Duration;
    let (_dir, w) = fixture();
    let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let path = args["path"].as_str().unwrap().to_owned();
    let reviewing = Arc::new(tokio::sync::Notify::new());
    async fn handler(
        State((args, reviewing)): State<(Value, Arc<tokio::sync::Notify>)>,
        Json(request): Json<Value>,
    ) -> impl IntoResponse {
        if request["tools"][0]["function"]["name"] == "submit_grounding_review" {
            reviewing.notify_one();
            std::future::pending::<()>().await;
        }
        let response = if request["messages"]
            .to_string()
            .contains("Pause drafting and summarize.")
        {
            chat("Drafting paused.", vec![])
        } else {
            chat("", vec![call(0, "obsolete-draft", "write_draft", args)])
        };
        ([("content-type", "text/event-stream")], response)
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = config(
        format!("http://{}/v1", listener.local_addr().unwrap()),
        Protocol::ChatCompletions,
    );
    let app = Router::new()
        .route("/v1/chat/completions", post(handler))
        .with_state((args, reviewing.clone()));
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Create a draft.").unwrap();
    let turn = pm_agent::steering::Turn::default();
    let (tx, _rx) = events();
    let cancel = CancellationToken::new();
    let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(rt.run_with_turn(&mut s, None, &tx, &cancel, &turn), async {
            reviewing.notified().await;
            submit_correction(&turn, "Pause drafting and summarize.");
        })
    })
    .await
    .unwrap();
    result.unwrap();
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert_eq!(s.draft_reviews[0].state, "superseded");
    assert!(!w.path(&path).unwrap().exists());
    assert!(s.draft_preview.is_none() && s.deferred_steering.is_none());
    assert_eq!(s.steering[0].superseded_calls, ["obsolete-draft"]);
    assert!(rt.store.calls(&s.id).unwrap().is_empty());
    assert!(matches!(
        s.request_ledger.unwrap().requests[1].state,
        pm_agent::budget::State::Cancelled
    ));
    server.abort();
}

#[tokio::test]
async fn budget_reported_threshold_uses_exact_totals_and_allows_completed_final_text() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let usage = json!({"input_tokens":10,"output_tokens":2,"prompt_tokens":10,"completion_tokens":2,"total_tokens":150});
        let response = if protocol == Protocol::Responses {
            format!(
                "data: {}\n\ndata: {}\n\n",
                json!({"type":"response.output_text.delta","delta":"Done."}),
                json!({"type":"response.completed","response":{"status":"completed","output":[],"usage":usage}})
            )
        } else {
            budget_chat("Done.", vec![], usage)
        };
        let (url, _, requests, server) = server(vec![response]).await;
        let mut cfg = config(url, protocol);
        cfg.session_limits.max_total_tokens = Some(100);
        let rt = Runtime::open(w, cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "prd").unwrap();
        rt.input(&mut s, "Synthetic task").unwrap();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(s.status, Status::Completed);
        assert_eq!(s.last_output, "Done.");
        assert_eq!(
            pm_agent::budget::summary(s.request_ledger.as_ref()).complete_total_tokens,
            Some(150)
        );
        assert_eq!(s.usage.as_ref().unwrap().total_tokens, Some(150));
        rt.input(&mut s, "Next turn").unwrap();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(s.status, Status::LimitReached);
        assert_eq!(requests.lock().unwrap().len(), 1);
        server.abort();
    }
}

#[tokio::test]
async fn budget_missing_totals_block_pending_tools_until_operator_disables_guard() {
    let (_dir, w) = fixture();
    let (url, _, requests, server) = server(vec![
        budget_chat(
            "",
            vec![call(0, "list", "list_documents", json!({}))],
            json!({"prompt_tokens":44,"completion_tokens":5}),
        ),
        budget_chat("Read.", vec![], json!({"total_tokens":0})),
    ])
    .await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    cfg.session_limits.max_total_tokens = Some(100);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Inspect").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::LimitReached);
    assert!(rt.store.call_result(&s.id, "list").unwrap().is_none());
    assert_eq!(s.usage.as_ref().unwrap().total_tokens, None);
    drop(rt);
    cfg.session_limits.max_total_tokens = Some(100000);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    s.request_continue();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::LimitReached);
    assert_eq!(requests.lock().unwrap().len(), 1);
    drop(rt);
    cfg.session_limits.max_total_tokens = None;
    let rt = Runtime::open(w.clone(), cfg).await.unwrap();
    s.request_continue();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed);
    let summary = pm_agent::budget::summary(s.request_ledger.as_ref());
    assert_eq!(summary.complete_total_tokens, None);
    assert_eq!(summary.reported_total_sum, Some(0));
    assert_eq!(requests.lock().unwrap().len(), 2);
    server.abort();
}

#[tokio::test]
async fn budget_failed_requests_remain_counted_without_automatic_retry() {
    let (_dir, w) = fixture();
    let (url, _, requests, server) = server(vec![
        "data: invalid-json\n\n".into(),
        chat("Explicitly resumed.", vec![]),
    ])
    .await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    cfg.session_limits.max_requests = Some(1);
    let rt = Runtime::open(w, cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Inspect").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Failed);
    let mut s: Session = rt.store.load(&s.id).unwrap();
    let attempt = &s.request_ledger.as_ref().unwrap().requests[0];
    assert!(matches!(attempt.state, pm_agent::budget::State::Failed));
    assert!(attempt.finished_at.is_some());
    assert_eq!(attempt.usage, None);
    assert_eq!(requests.lock().unwrap().len(), 1);
    s.request_continue();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed);
    assert_eq!(requests.lock().unwrap().len(), 2);
    server.abort();
}

#[tokio::test]
async fn budget_legacy_sessions_keep_unknown_history_and_disabled_limits_work() {
    let (_dir, w) = fixture();
    let (url, _, requests, server) = server(vec![budget_chat(
        "Done.",
        vec![],
        json!({"total_tokens":7}),
    )])
    .await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    cfg.session_limits.max_requests = Some(10);
    let mut value = serde_json::to_value(Session::new(&cfg, "prd").unwrap()).unwrap();
    value.as_object_mut().unwrap().remove("request_ledger");
    let mut s: Session = serde_json::from_value(value).unwrap();
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    rt.input(&mut s, "Legacy fixture").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed);
    let summary = pm_agent::budget::summary(s.request_ledger.as_ref());
    assert_eq!(requests.lock().unwrap().len(), 1);
    assert!(summary.prior_requests_unknown);
    assert_eq!(summary.reported_total_sum, Some(7));
    assert_eq!(summary.complete_total_tokens, None);
    server.abort();
}

#[tokio::test]
async fn bounded_tool_guidance_reduces_total_provider_input() {
    let framework =
        Workspace::open(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()).unwrap();
    let eval = tempfile::tempdir().unwrap();
    let root = pm_agent::evaluation::prepare(&framework, "wiki-code-conflict", eval.path(), "en")
        .await
        .unwrap();
    let w = Workspace::open(&root.join("vault")).unwrap();
    let path = "tools/README.md";
    let manual = w.read(path).unwrap();
    let section = "Document-first system research";
    for (name, prompt, bounded_tool, bounded_args) in [
        (
            "command",
            "Check the arguments for pm inspect.",
            "pm",
            json!({"command":"inspect","args":["--help"]}),
        ),
        (
            "research",
            "Find the documented duration and locate the captured implementation.",
            "read_document",
            json!({"path":path,"section":section,"expected_sha256":hash(manual.as_bytes())}),
        ),
    ] {
        let mut sizes = Vec::new();
        for (tool, args) in [
            ("read_document", json!({"path": path})),
            (bounded_tool, bounded_args),
        ] {
            let mut steps = Vec::new();
            if name == "research" {
                steps.push(chat(
                    "",
                    vec![call(
                        0,
                        "context",
                        "system_context",
                        json!({"query":"duration","repo":"EVAL"}),
                    )],
                ));
            }
            steps.push(chat("", vec![call(0, "guidance", tool, args)]));
            if name == "research" {
                steps.push(chat(
                    "",
                    vec![call(
                        0,
                        "files",
                        "list_source_files",
                        json!({"source_id":"REPO-EVAL","prefix":"src/"}),
                    )],
                ));
            }
            steps.push(chat("The requested guidance is available.", vec![]));
            let count = steps.len();
            let (url, _, requests, server) = server(steps).await;
            let cfg = config(url, Protocol::ChatCompletions);
            let runtime = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
            let mut session = Session::new(&cfg, "workflow").unwrap();
            runtime.input(&mut session, prompt).unwrap();
            runtime
                .run(&mut session, None, &events().0, &CancellationToken::new())
                .await
                .unwrap();
            assert_eq!(session.status, Status::Completed, "{:?}", session.error);
            let requests = requests.lock().unwrap();
            assert_eq!(requests.len(), count);
            let system = requests[0]["messages"][0]["content"].as_str().unwrap();
            assert!(system.contains(path));
            assert!(!system.contains(&manual));
            let reply = requests[count - 1]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|message| message["tool_call_id"] == "guidance")
                .unwrap();
            let receipt: Value = serde_json::from_str(reply["content"].as_str().unwrap()).unwrap();
            if sizes.is_empty() {
                assert_eq!(receipt["content"], manual);
            } else if name == "command" {
                assert!(
                    receipt["stdout"]
                        .as_str()
                        .unwrap()
                        .contains("Usage: pm inspect")
                );
                assert_eq!(receipt["reports"], json!([]));
            } else {
                assert_eq!(receipt["section"], section);
                assert_eq!(receipt["sha256"], hash(manual.as_bytes()));
                let text = receipt["content"].as_str().unwrap();
                assert!(text.starts_with("## Document-first system research"));
                assert!(text.contains("delegate_research"));
                assert!(!text.contains("## Native PM commands"));
            }
            sizes.push(
                requests
                    .iter()
                    .map(|request| serde_json::to_vec(request).unwrap().len())
                    .sum::<usize>(),
            );
            server.abort();
        }
        println!(
            "{name}: {} -> {} total provider request bytes",
            sizes[0], sizes[1]
        );
        assert!(sizes[1] < sizes[0], "{name}: {sizes:?}");
    }
}

#[test]
fn discarding_tools_preserves_completed_results_and_requires_reconciliation() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let cfg = config("http://127.0.0.1:9/v1".into(), protocol.clone());
        let pending = |id: &str| Call {
            execution_id: None,
            id: id.into(),
            name: "pm".into(),
            arguments: r#"{"command":"validate","args":[]}"#.into(),
        };
        let first = pending("recorded");
        let second = pending("queued");
        let history = if protocol == Protocol::Responses {
            vec![
                json!({"type":"function_call","call_id":first.id,"name":first.name,"arguments":first.arguments}),
                json!({"type":"function_call","call_id":second.id,"name":second.name,"arguments":second.arguments}),
            ]
        } else {
            vec![json!({"role":"assistant","tool_calls":[
                {"id":first.id,"type":"function","function":{"name":first.name,"arguments":first.arguments}},
                {"id":second.id,"type":"function","function":{"name":second.name,"arguments":second.arguments}}
            ]})]
        };
        for completed in [false, true] {
            let mut session = Session::new(&cfg, "workflow").unwrap();
            session.status = Status::Failed;
            session.history = history.clone();
            session.pending = vec![first.clone(), second.clone()];
            store
                .begin_call(&session.id, &first.id, &first.name, &first.arguments)
                .unwrap();
            let actual = r#"{"observed":"completed before restart"}"#;
            if completed {
                store
                    .finish_call(&session.id, &first.id, "completed", actual)
                    .unwrap();
            }
            pm_agent::approval::discard_pending(&w, &store, &mut session).unwrap();
            let mut saved: Session = store.load(&session.id).unwrap();
            assert_eq!(store.calls(&session.id).unwrap().len(), 1);
            if completed {
                assert_eq!(saved.status, Status::Cancelled);
                assert!(saved.pending.is_empty());
                let (result_id, output) = if protocol == Protocol::Responses {
                    ("call_id", "output")
                } else {
                    ("tool_call_id", "content")
                };
                assert_eq!(saved.history[history.len()][result_id], first.id);
                assert_eq!(saved.history[history.len()][output], actual);
                assert_eq!(saved.history[history.len() + 1][result_id], second.id);
                assert!(
                    saved.history[history.len() + 1][output]
                        .as_str()
                        .unwrap()
                        .contains("discarded_before_dispatch")
                );
            } else {
                assert_eq!(saved.status, Status::NeedsReconciliation);
                assert_eq!(saved.pending, [first.clone(), second.clone()]);
                assert_eq!(saved.history, history);
                assert_eq!(store.calls(&session.id).unwrap()[0].status, "started");
                assert_eq!(
                    saved.discard_after_reconcile.as_deref(),
                    Some(first.id.as_str())
                );
                pm_agent::approval::reconcile_before_discard(&w, &store, &mut saved, actual)
                    .unwrap();
                let saved: Session = store.load(&session.id).unwrap();
                assert_eq!(saved.status, Status::Cancelled);
                assert!(saved.pending.is_empty());
                assert!(saved.discard_after_reconcile.is_none());
                let (result_id, output) = if protocol == Protocol::Responses {
                    ("call_id", "output")
                } else {
                    ("tool_call_id", "content")
                };
                let first_output = &saved.history[history.len()];
                assert_eq!(first_output[result_id], first.id);
                let first_result: Value =
                    serde_json::from_str(first_output[output].as_str().unwrap()).unwrap();
                assert_eq!(first_result["observed_result"], actual);
                let next_output = &saved.history[history.len() + 1];
                assert_eq!(next_output[result_id], second.id);
                assert!(
                    next_output[output]
                        .as_str()
                        .unwrap()
                        .contains("discarded_before_dispatch")
                );
                assert_eq!(store.calls(&session.id).unwrap()[0].status, "reconciled");
                assert!(
                    store
                        .call_result(&session.id, &second.id)
                        .unwrap()
                        .is_none()
                );
            }
        }
    }
}

#[tokio::test]
async fn explicit_custom_skill_is_injected_audited_and_usage_is_service_reported() {
    let (_dir, w) = fixture();
    let skill = ".agents/skills/risk-review/SKILL.md";
    let reference = ".agents/skills/risk-review/references/check.md";
    pm_agent::workspace::atomic_write(&w.path(skill).unwrap(),b"---\nname: risk-review\ndescription: Review supplied risk evidence\npm_agent:\n  version: '1.0'\n  references: [references/check.md]\n---\n# Risk review\nCUSTOM_SKILL_SENTINEL. Ask for absent evidence.").unwrap();
    pm_agent::workspace::atomic_write(&w.path(reference).unwrap(), b"REFERENCE_SENTINEL").unwrap();
    let response=concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Inspected.\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":44,\"completion_tokens\":5,\"total_tokens\":49}}\n\n",
        "data: [DONE]\n\n"
    ).to_string();
    let (url, _, requests, server) =
        server(vec![response, chat("No usage supplied.", vec![])]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    let runtime = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    runtime
        .input(&mut s, "$risk-review Review the supplied risks.")
        .unwrap();
    let (tx, _) = events();
    runtime
        .run(&mut s, None, &tx, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed);
    let request = requests.lock().unwrap()[0].clone();
    assert_eq!(request["stream_options"]["include_usage"], true);
    assert!(
        request["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("CUSTOM_SKILL_SENTINEL")
    );
    assert!(
        request["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("REFERENCE_SENTINEL")
    );
    assert_eq!(s.usage.as_ref().unwrap().input_tokens, Some(44));
    assert_eq!(s.selected_skills, ["risk-review"]);
    let loaded: Session = runtime.store.load(&s.id).unwrap();
    let stamp = loaded.skill_history[0]
        .skills
        .iter()
        .find(|skill| skill.name == "risk-review")
        .unwrap();
    assert_eq!(stamp.version.as_deref(), Some("1.0"));
    assert_eq!(stamp.files[1].sha256, hash(b"REFERENCE_SENTINEL"));
    assert!(!w.path(&s.run_path()).unwrap().exists());
    assert!(
        !std::fs::read_dir(w.path("01_Sources/Assets").unwrap())
            .unwrap()
            .any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("USER-")
            })
    );
    assert_eq!(
        loaded.history[0]["content"],
        "$risk-review Review the supplied risks."
    );
    runtime
        .input(&mut s, "Continue with evidence only.")
        .unwrap();
    runtime
        .run(&mut s, None, &tx, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.usage, None);
    server.abort();
}

#[tokio::test]
async fn changed_skill_blocks_pending_tool_until_the_operator_discards_it() {
    let (_dir, w) = fixture();
    let (url, _, requests, server) = server(vec![
        chat(
            "",
            vec![call(
                0,
                "change-language",
                "pm",
                json!({"command":"settings","args":["--document-language","zh-TW"]}),
            )],
        ),
        chat("Replanned with the updated guidance.", vec![]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let runtime = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    assert!(runtime.input(&mut s, "$does-not-exist Review").is_err());
    assert!(requests.lock().unwrap().is_empty());
    runtime
        .input(&mut s, "Inspect the current project.")
        .unwrap();
    let (tx, _) = events();
    runtime
        .run(&mut s, None, &tx, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingApproval);
    let path = ".agents/skills/pm-prd/SKILL.md";
    let mut text = w.read(path).unwrap();
    text.push_str("\nChanged instructions.\n");
    pm_agent::workspace::atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap();
    let approved = s.pending[0].local_id().to_owned();
    runtime.decision(&mut s, true).unwrap();
    runtime
        .run(&mut s, Some(approved), &tx, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Failed);
    assert!(s.error.as_ref().unwrap().contains("Skills changed"));
    assert_eq!(requests.lock().unwrap().len(), 1);
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .args(["chat", "--session", &s.id, "--discard-pending"])
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut s: Session = runtime.store.load(&s.id).unwrap();
    assert_eq!(s.status, Status::Cancelled);
    assert!(s.pending.is_empty());
    assert!(s.pending_approval.is_none());
    assert_eq!(requests.lock().unwrap().len(), 1);
    s.request_continue();
    runtime
        .run(&mut s, None, &tx, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert_eq!(w.language().unwrap(), "en");
    assert!(runtime.store.calls(&s.id).unwrap().is_empty());
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let messages = requests[1]["messages"].as_array().unwrap();
    assert!(
        messages[0]["content"]
            .as_str()
            .unwrap()
            .contains("Changed instructions.")
    );
    assert!(messages.iter().any(|message| {
        message["tool_call_id"] == "change-language"
            && message["content"]
                .as_str()
                .unwrap()
                .contains("discarded_before_dispatch")
    }));
    server.abort();
}

#[test]
fn invalid_skill_is_visible_without_breaking_document_browsing() {
    let (_dir, w) = fixture();
    pm_agent::workspace::atomic_write(
        &w.path(".agents/skills/broken/SKILL.md").unwrap(),
        b"missing metadata",
    )
    .unwrap();
    assert!(
        w.documents()
            .unwrap()
            .iter()
            .any(|d| d.kind == "Invalid Skill")
    );
    let c = pm_agent::skills::Catalog::discover(&w).unwrap();
    assert!(c.errors.contains_key("broken"));
    assert!(c.resolve(&["pm-brd".into()]).is_ok());
}

type Requests = Arc<Mutex<Vec<Value>>>;
async fn server(responses: Vec<String>) -> (String, Queue, Requests, tokio::task::JoinHandle<()>) {
    server_with_hook(responses, |_| {}).await
}

async fn server_with_hook(
    responses: Vec<String>,
    before_response: impl Fn(&str) + Send + Sync + 'static,
) -> (String, Queue, Requests, tokio::task::JoinHandle<()>) {
    type Hook = Arc<dyn Fn(&str) + Send + Sync>;
    let hook: Hook = Arc::new(before_response);
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
    let requests = Arc::new(Mutex::new(vec![]));
    async fn handler(
        State((q, r, hook)): State<(Queue, Requests, Hook)>,
        body: axum::body::Bytes,
    ) -> impl IntoResponse {
        let input: Value = serde_json::from_slice(&body).unwrap();
        if std::env::var_os("PM_AGENT_MEASURE_FIXTURE_BYTES").is_some() {
            let instructions = input["instructions"]
                .as_str()
                .or_else(|| input["messages"][0]["content"].as_str())
                .unwrap_or("");
            eprintln!(
                "WIRE {} {} {} {}",
                body.len(),
                instructions.len(),
                input["tools"].to_string().len(),
                input["messages"].is_null()
            );
        }
        r.lock().unwrap().push(input);
        let data = q
            .lock()
            .unwrap()
            .pop_front()
            .expect("Unexpected provider request");
        hook(&data);
        ([("content-type", "text/event-stream")], data)
    }
    let app = Router::new()
        .route("/v1/chat/completions", post(handler))
        .route("/v1/responses", post(handler))
        .with_state((queue.clone(), requests.clone(), hook));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}/v1"), queue, requests, task)
}
fn chat(text: &str, calls: Vec<Value>) -> String {
    let reason = if calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{"content":text,"tool_calls":calls},"finish_reason":reason}]})
    )
}
// Test scripts describe citations by path; encode the sorted fixture roster
// exactly as an independent provider would see it in a prepared packet.
fn fixture_line(content: &str, text: &str) -> usize {
    content.lines().position(|l| l.contains(text)).unwrap() + 1
}
fn review_wire(mut args: Value) -> Value {
    let Some(paths) = args["checked_sources"].as_array() else {
        return args;
    };
    if paths.iter().any(|p| !p.is_string()) {
        return args;
    }
    let mut paths = paths.clone();
    paths.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    for a in args["assessments"].as_array_mut().into_iter().flatten() {
        for e in a["evidence"].as_array_mut().into_iter().flatten() {
            let path = e.as_object_mut().unwrap().remove("path").unwrap();
            if let Some(line) = e.as_object_mut().unwrap().remove("line") {
                e["start_line"] = line.clone();
                e["end_line"] = line;
            }
            e["source_id"] = json!(paths.iter().position(|p| *p == path).map_or(0, |i| i + 1));
        }
    }
    args["checked_sources"] = json!((1..=paths.len()).collect::<Vec<_>>());
    args
}
fn call(index: usize, id: &str, name: &str, args: Value) -> Value {
    let args = if name == "submit_grounding_review" {
        review_wire(args)
    } else {
        args
    };
    json!({"index":index,"id":id,"function":{"name":name,"arguments":args.to_string()}})
}
fn compact_fixture_exchange(
    history: &mut Vec<Value>,
    protocol: &Protocol,
    id: &str,
    output: Option<Value>,
) {
    let arguments =
        json!({"path":"03_Systems/Snapshots/fixture-snapshot/files/requirements v2.md"})
            .to_string();
    match protocol {
        Protocol::ChatCompletions => {
            history.push(json!({"role":"assistant","content":"","tool_calls":[
                {"id":id,"type":"function","function":{"name":"read_document","arguments":arguments}}]}));
            if let Some(output) = output {
                history.push(json!({"role":"tool","tool_call_id":id,"content":output.to_string()}));
            }
        }
        Protocol::Responses => {
            history.push(
                json!({"type":"reasoning","encrypted_content":format!("opaque-{id}"),"summary":[]}),
            );
            history.push(json!({"type":"function_call","call_id":id,"name":"read_document","arguments":arguments}));
            if let Some(output) = output {
                history.push(
                    json!({"type":"function_call_output","call_id":id,"output":output.to_string()}),
                );
            }
        }
    }
}

fn context_reply(protocol: &Protocol) -> String {
    match protocol {
        Protocol::ChatCompletions => chat("Scoped review continues.", vec![]),
        Protocol::Responses => format!(
            "data: {}\n\n",
            json!({"type":"response.completed","response":{"status":"completed","output":[
                {"type":"message","role":"assistant","content":[{"type":"output_text","text":"Scoped review continues."}]}]}})
        ),
    }
}

#[tokio::test]
async fn context_compaction_replays_long_sessions_in_both_protocols_and_preserves_history() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let reply = context_reply(&protocol);
        let (url, _, requests, server) = server(vec![reply.clone(), reply.clone(), reply]).await;
        let cfg = config(url, protocol.clone());
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&cfg).unwrap().as_bytes(),
        )
        .unwrap();
        let store =
            pm_agent::store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut session = Session::new(&cfg, "workflow").unwrap();
        let objective = "Review this exact scope across turns. 保留原始目標。";
        Runtime::open(w.clone(), cfg.clone())
            .await
            .unwrap()
            .input(&mut session, objective)
            .unwrap();
        let question = "07_Decisions/QUESTION-COMPACTION.md";
        let question_text = "Who owns the approval policy?";
        let text = note(json!({"id":"QUESTION-COMPACTION","type":"question","title":question_text,"blocking_scope":"records",
            "affected_ids":["REQ-EXPIRY"],"workflow_status":"open","language":"en"}), question_text).unwrap();
        atomic_write(&w.path(question).unwrap(), text.as_bytes()).unwrap();
        session.questions.push(pm_agent::runtime::Question {
            path: question.into(),
            question: question_text.into(),
            answer: None,
            resolved: false,
            withdrawn: false,
        });
        let snapshot_path = "03_Systems/Snapshots/fixture-snapshot/files/requirements v2.md";
        let source_sha256 = "a".repeat(64);
        let baseline_sha256 = "b".repeat(64);
        let image_sha256 = "c".repeat(64);
        let baseline_path = "00_Governance/Baselines/BASE-APPROVAL/manifest.json";
        let old_content = format!(
            "---\r\ntype: evidence\r\nrepo_id: fixture\r\nsnapshot_id: fixture-snapshot\r\nsource_sha256: {source_sha256}\r\nlocator: L5-L7\r\n---\r\n\r\nSTART {} END",
            "obsolete transcript data ".repeat(32_000)
        );
        session.history.push(json!({"role":"user","content":[{"type":"text","text":"Read the captured approval policy."},
            {"type":"pm_image","image":{"path":"01_Sources/Assets/older-fixture.png","sha256":image_sha256,"bytes":125}}]}));
        compact_fixture_exchange(
            &mut session.history,
            &protocol,
            "archived-call",
            Some(json!({
                "path":snapshot_path,"sha256":source_sha256,"content":old_content,
                "baseline":{"baseline_id":"BASE-APPROVAL","manifest":baseline_path,"manifest_sha256":baseline_sha256},
            })),
        );
        let archived = session.history.len();
        session.history.push(json!({"role":"user","content":"Keep the approval owner open and continue independent review."}));
        compact_fixture_exchange(
            &mut session.history,
            &protocol,
            "recent-call",
            Some(json!({"exact_result":"Keep this tool result verbatim"})),
        );
        let original = session.history.clone();
        assert!(serde_json::to_vec(&original).unwrap().len() > 700_000);
        store.save(&session.id, &session).unwrap();

        let invoke = |independent| {
            let mut command = json_chat(&w);
            command.args(["--session", &session.id]);
            if independent {
                command.arg("--independent");
            }
            command
        };
        let first = chat_json_output(
            invoke(false).output().await.unwrap(),
            0,
            "waiting_clarification",
        );
        let task = &first.last().unwrap()["task"];
        assert_eq!(task["objective"], objective);
        let event = first
            .iter()
            .find(|event| event["type"] == "context.compacted")
            .unwrap();
        assert_eq!(event["archived_items"], archived);
        assert!(event["previous_bytes"].as_u64().unwrap() >= 700_000);
        assert!(event["compacted_bytes"].as_u64().unwrap() < 160_000);
        assert_eq!(
            event["archive_sha256"],
            hash(&serde_json::to_vec(&original[..archived]).unwrap())
        );
        let saved: Session = store.load(&session.id).unwrap();
        assert_eq!(&saved.history[..original.len()], original);
        assert!(saved.context_checkpoint.is_some());
        assert!(
            w.read(&saved.run_path())
                .unwrap()
                .contains("Context compaction")
        );

        let resumed = chat_json_output(
            invoke(true).output().await.unwrap(),
            0,
            "waiting_clarification",
        );
        assert!(
            !resumed
                .iter()
                .any(|event| event["type"] == "context.compacted")
        );
        let mut saved: Session = store.load(&session.id).unwrap();
        assert_eq!(&saved.history[..original.len()], original);
        assert!(saved.questions[0].answer.is_none() && !saved.questions[0].resolved);
        compact_fixture_exchange(
            &mut saved.history,
            &protocol,
            "long-new-call",
            Some(json!({
                "snapshot_id":"fixture-snapshot-2","source_sha256":"d".repeat(64),"content":"later historical data ".repeat(40_000),
            })),
        );
        store.save(&saved.id, &saved).unwrap();
        let extended = chat_json_output(
            invoke(true).output().await.unwrap(),
            0,
            "waiting_clarification",
        );
        assert!(
            extended
                .iter()
                .any(|event| event["type"] == "context.compacted"
                    && event["archived_items"].as_u64().unwrap() > archived as u64)
        );
        assert_eq!(resumed.last().unwrap()["task"], *task);
        assert_eq!(extended.last().unwrap()["task"], *task);
        let saved: Session = store.load(&session.id).unwrap();
        assert_eq!(&saved.history[..original.len()], original);
        assert_eq!(saved.request_ledger.unwrap().requests.len(), 3);
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        let (field, digest_index) = match protocol {
            Protocol::ChatCompletions => ("messages", 1),
            Protocol::Responses => ("input", 0),
        };
        for (index, request) in requests.iter().enumerate() {
            let items = request[field].as_array().unwrap();
            let system = request["instructions"]
                .as_str()
                .or_else(|| items[0]["content"].as_str())
                .unwrap();
            assert!(system.contains(objective) && system.contains(task["id"].as_str().unwrap()));
            assert!(
                !system.contains("Keep the approval owner open and continue independent review.")
            );
            let content = items[digest_index]["content"].as_str().unwrap();
            let (_, data) = content.split_once('\n').unwrap();
            let digest: Value = serde_json::from_str(data).unwrap();
            let refs = digest["references"].as_array().unwrap();
            assert!(
                refs.iter()
                    .any(|pin| pin["snapshot_id"] == "fixture-snapshot"
                        && pin["path"] == snapshot_path
                        && pin["source_sha256"] == source_sha256
                        && pin["locator"] == "L5-L7")
            );
            assert!(refs.iter().any(|pin| pin["baseline_id"] == "BASE-APPROVAL"
                && pin["manifest"] == baseline_path
                && pin["manifest_sha256"] == baseline_sha256));
            assert!(
                refs.iter()
                    .any(|pin| pin["path"] == "01_Sources/Assets/older-fixture.png"
                        && pin["sha256"] == image_sha256)
            );
            assert_eq!(
                digest["continuation"]["unresolved_questions"][0]["question"],
                question_text
            );
            assert_eq!(
                digest["continuation"]["unresolved_questions"][0]["affected_ids"][0],
                "REQ-EXPIRY"
            );
            assert_eq!(digest["continuation"]["pending_operations"], json!([]));
            let wire = serde_json::to_string(items).unwrap();
            assert!(
                !wire.contains("obsolete transcript data")
                    && !wire.contains("opaque-archived-call")
            );
            if index == 0 {
                assert!(
                    wire.contains("Keep this tool result verbatim") && wire.contains("recent-call")
                );
                if protocol == Protocol::Responses {
                    assert!(wire.contains("opaque-recent-call"));
                }
            } else if index == 2 {
                assert!(
                    refs.iter()
                        .any(|pin| pin["snapshot_id"] == "fixture-snapshot-2")
                );
            }
        }
        server.abort();
    }
}

#[tokio::test]
async fn context_compaction_requires_reconciliation_and_retains_the_exact_observed_outcome() {
    let (_dir, w) = fixture();
    let protocol = Protocol::ChatCompletions;
    let (url, _, requests, server) = server(vec![context_reply(&protocol)]).await;
    let cfg = config(url, protocol.clone());
    let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut s, "Check the pending operation without repeating it.")
        .unwrap();
    compact_fixture_exchange(
        &mut s.history,
        &protocol,
        "archived",
        Some(json!({"content":"past ".repeat(144_000)})),
    );
    compact_fixture_exchange(&mut s.history, &protocol, "unknown-operation", None);
    let call = pm_agent::provider::Call {
        execution_id: None,
        id: "unknown-operation".into(),
        name: "read_document".into(),
        arguments: json!({"path":"03_Systems/Snapshots/fixture-snapshot/files/requirements v2.md"})
            .to_string(),
    };
    s.pending.push(call.clone());
    rt.store
        .begin_call(&s.id, &call.id, &call.name, &call.arguments)
        .unwrap();
    rt.save(&s).unwrap();
    let local_history = s.history.clone();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::NeedsReconciliation);
    assert_eq!(s.pending, [call]);
    assert_eq!(s.history, local_history);
    assert!(s.context_checkpoint.is_none() && requests.lock().unwrap().is_empty());

    let result = format!(
        "Operator located the completed operation. {}",
        "observed ".repeat(18_000)
    );
    rt.reconcile(&mut s, &result).unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert_eq!(&s.history[..local_history.len()], local_history);
    let calls = rt.store.calls(&s.id).unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].status, "reconciled");
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let content = requests[0]["messages"][1]["content"].as_str().unwrap();
    let digest: Value = serde_json::from_str(content.split_once('\n').unwrap().1).unwrap();
    assert!(
        digest["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|record| record["call_id"] == "unknown-operation"
                && record["status"] == "reconciled_by_user"
                && record["observed_result"] == result
                && record["operation"]["name"] == "read_document"
                && record["operation"]["arguments"]
                    == local_history.last().unwrap()["tool_calls"][0]["function"]["arguments"])
    );
    server.abort();
}
fn events() -> (
    tokio::sync::mpsc::UnboundedSender<Event>,
    tokio::sync::mpsc::UnboundedReceiver<Event>,
) {
    tokio::sync::mpsc::unbounded_channel()
}

fn json_chat(w: &Workspace) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
    command
        .arg("--vault")
        .arg(&w.root)
        .args(["chat", "--json"])
        .env(
            "PM_AGENT_GLOBAL_CONFIG",
            w.root.join(".pm-agent/test-global.toml"),
        );
    command
}

#[tokio::test]
async fn chat_cli_sends_local_png_and_jpeg_without_a_prompt_and_rejects_corrupt_files() {
    use base64::Engine;
    use image::ImageEncoder;
    let (dir, w) = fixture();
    let png = "Reference image.png";
    image::save_buffer(
        w.root.join(png),
        &[1, 2, 3, 255],
        1,
        1,
        image::ColorType::Rgba8,
    )
    .unwrap();
    let jpeg = dir.path().join("Second image.jpg");
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&jpeg).unwrap());
    // Little-endian TIFF with one EXIF orientation entry (rotate 90 degrees clockwise).
    encoder
        .set_exif_metadata(
            b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
        )
        .unwrap();
    encoder
        .write_image(&[100; 6], 2, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    let alias = dir.path().join("Same image.jpg");
    std::fs::copy(&jpeg, &alias).unwrap();
    let broken = "broken.png";
    std::fs::write(w.root.join(broken), b"\x89PNG\r\n\x1a\n").unwrap();
    let (url, _, requests, server) = server(vec![chat("Fixture image analysis", vec![])]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&cfg).unwrap().as_bytes(),
    )
    .unwrap();

    let error = chat_json_output(
        json_chat(&w)
            .args(["--image", png, "--image", broken])
            .output()
            .await
            .unwrap(),
        1,
        "failed",
    );
    let diagnostic = error.last().unwrap()["diagnostic"].as_str().unwrap();
    assert!(diagnostic.contains(broken), "{diagnostic}");
    assert!(
        diagnostic.contains("Could not read image header"),
        "{diagnostic}"
    );
    assert!(requests.lock().unwrap().is_empty());

    let lines = chat_json_output(
        json_chat(&w)
            .args(["--image", png, "--image"])
            .arg(&jpeg)
            .arg("--image")
            .arg(&alias)
            .output()
            .await
            .unwrap(),
        0,
        "completed",
    );
    assert!(
        lines
            .iter()
            .any(|line| line["text"] == "Fixture image analysis")
    );
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let session: Session = store
        .load(lines[0]["session_id"].as_str().unwrap())
        .unwrap();
    let parts = session.history[0]["content"].as_array().unwrap();
    let attached_jpeg = &parts[2]["image"];
    let attached_alias = &parts[3]["image"];
    assert_eq!(attached_jpeg["selected_file_name"], "Second image.jpg");
    assert_eq!(attached_alias["selected_file_name"], "Same image.jpg");
    assert_eq!(attached_jpeg["path"], attached_alias["path"]);
    assert_eq!(attached_jpeg["source_note"], attached_alias["source_note"]);
    let source =
        pm_agent::records::read(&w, attached_jpeg["source_note"].as_str().unwrap()).unwrap();
    assert_eq!(source.metadata["asset_representation"], "normalized_png");
    assert!(source.metadata["original_name"].is_null());
    assert!(source.title.ends_with("Second image.jpg"));
    let asset_path = source.metadata["asset"].as_str().unwrap();
    let png_hash = hash(&std::fs::read(w.path(asset_path).unwrap()).unwrap());
    assert_eq!(source.metadata["sha256"], png_hash);
    assert_ne!(png_hash, hash(&std::fs::read(&jpeg).unwrap()));
    let report = pm_agent::materials::inspect(&w, source.id.as_deref().unwrap()).unwrap();
    assert!(report.asset_matches);
    assert_eq!(
        report.selected_file_names,
        ["Same image.jpg", "Second image.jpg"]
    );
    let overview = report.overview();
    assert!(overview.contains("Vault asset (normalized PNG)"));
    assert!(overview.contains(&format!("Recorded asset SHA-256: {png_hash}")));
    assert!(overview.contains("Second image.jpg"));

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let user = requests[0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "user")
        .unwrap();
    let content = user["content"].as_array().unwrap();
    assert_eq!(content.len(), 4);
    assert_eq!(content[2], content[3]);
    for (part, dimensions) in content[1..].iter().zip([(1, 1), (1, 2), (1, 2)]) {
        assert_eq!(part["type"], "image_url");
        let data = part["image_url"]["url"]
            .as_str()
            .unwrap()
            .strip_prefix("data:image/png;base64,")
            .unwrap();
        let pixels = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        let decoded = image::load_from_memory(&pixels).unwrap();
        assert_eq!((decoded.width(), decoded.height()), dimensions);
        assert_eq!(
            decoded.to_rgba8().get_pixel(0, 0).0,
            if dimensions == (1, 1) {
                [1, 2, 3, 255]
            } else {
                [100, 100, 100, 255]
            }
        );
    }
    drop(requests);
    server.abort();
}

fn chat_json_output(output: std::process::Output, code: i32, status: &str) -> Vec<Value> {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    parse_chat_json(&String::from_utf8(output.stdout).unwrap(), status)
}

fn parse_chat_json(stdout: &str, status: &str) -> Vec<Value> {
    assert!(stdout.ends_with('\n'));
    let lines = stdout
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect(line))
        .collect::<Vec<_>>();
    assert!(lines.len() >= 2);
    let first = &lines[0];
    assert_eq!(first["type"], "turn.started");
    assert!(uuid::Uuid::parse_str(first["turn_id"].as_str().unwrap()).is_ok());
    for (index, line) in lines.iter().enumerate() {
        assert_eq!(line["schema_version"], 2);
        assert_eq!(line["sequence"], index + 1);
        assert_eq!(line["session_id"], first["session_id"]);
        assert_eq!(line["turn_id"], first["turn_id"]);
    }
    assert_eq!(lines.last().unwrap()["type"], "turn.finished");
    assert_eq!(lines.last().unwrap()["status"], status);
    assert_eq!(
        lines
            .iter()
            .filter(|line| line["type"] == "turn.finished")
            .count(),
        1
    );
    lines
}

fn goal_command(w: &Workspace) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
    command.arg("--vault").arg(&w.root).arg("goal");
    command
}

async fn goal_output(command: &mut tokio::process::Command) -> Value {
    let output = command.output().await.unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[tokio::test]
async fn persistent_goal_completes_from_current_draft_and_later_native_validation() {
    let (_dir, w) = fixture();
    let source = "01_Sources/Assets/goal.txt";
    let source_text = "The supplied reference describes the fixture review process.";
    atomic_write(&w.path(source).unwrap(), source_text.as_bytes()).unwrap();
    let target = "04_Requirements/GOAL-REFERENCE.md";
    let outside = "04_Requirements/OUTSIDE-GOAL.md";
    let draft = note(json!({"type":"Reference","id":"GOAL-REFERENCE","title":"Fixture review","language":"en","doc_status":"draft"}), "# Fixture review\n\nThe supplied reference describes the fixture review process.").unwrap();
    let arguments = |path: &str| json!({"path": path,"content":draft,"expected_hash":null,"citations":[{"path":source,"sha256":hash(source_text.as_bytes())}]});
    let (url, _, requests, task) = server(vec![
        chat("I declare the goal complete.", vec![]),
        chat(
            "",
            vec![
                call(0, "outside", "write_draft", arguments(outside)),
                call(
                    1,
                    "early-check",
                    "pm",
                    json!({"command":"validate","args":[]}),
                ),
                call(2, "goal-draft", "write_draft", arguments(target)),
            ],
        ),
        supported_review(source, &draft, source_text),
        chat("Draft written.", vec![]),
        chat(
            "",
            vec![call(
                0,
                "failed-check",
                "pm",
                json!({"command":"validate","args":[]}),
            )],
        ),
        chat("Validation found a fixture error.", vec![]),
        chat(
            "",
            vec![call(
                0,
                "after-draft-check",
                "pm",
                json!({"command":"validate","args":[]}),
            )],
        ),
        chat("Validation performed.", vec![]),
    ])
    .await;
    let config_path = w.path(".pm-agent/config.toml").unwrap();
    let cfg = config(url, Protocol::ChatCompletions);
    let config_text = toml::to_string(&cfg).unwrap();
    atomic_write(&config_path, config_text.as_bytes()).unwrap();
    let set = goal_output(goal_command(&w).args([
        "set",
        "--stage",
        "review",
        "--objective",
        "Record the fixture review and validate it.",
        "--draft",
        target,
        "--validate",
        "--json",
    ]))
    .await;
    let id = set["session_id"].as_str().unwrap();
    assert_eq!(set["goal"]["status"], "active");
    assert_eq!(set["task"]["id"], set["goal"]["id"]);
    assert_eq!(set["task"]["state"], "active");
    assert!(requests.lock().unwrap().is_empty());

    let first = chat_json_output(
        json_chat(&w)
            .args(["--session", id])
            .output()
            .await
            .unwrap(),
        0,
        "completed",
    );
    assert_eq!(first.last().unwrap()["goal"]["status"], "active");
    assert_eq!(first.last().unwrap()["task"], set["task"]);
    assert_eq!(first.last().unwrap()["turn_result"], "reply");
    assert!(!w.path(target).unwrap().exists());
    let second = chat_json_output(
        json_chat(&w)
            .args(["--session", id])
            .output()
            .await
            .unwrap(),
        0,
        "completed",
    );
    let saved = &second.last().unwrap()["continuation"]["saved_drafts"];
    assert_eq!(saved.as_array().unwrap().len(), 1);
    assert_eq!(saved[0]["path"], target);
    assert_eq!(saved[0]["sha256"], hash(w.read(target).unwrap().as_bytes()));
    assert_eq!(
        saved[0]["execution_id"],
        second
            .iter()
            .find(|e| e["call_id"] == "goal-draft")
            .unwrap()["execution_id"]
    );
    let progress = &second.last().unwrap()["goal"];
    assert_eq!(progress["status"], "active");
    assert_eq!(progress["drafts"][0]["receipt"]["call_id"], "goal-draft");
    assert_eq!(progress["drafts"][0]["current"], true);
    assert_eq!(progress["validation"], Value::Null);
    assert!(!w.path(outside).unwrap().exists());

    std::fs::remove_file(&config_path).unwrap();
    let offline = goal_output(goal_command(&w).args(["status", "--session", id, "--json"])).await;
    assert_eq!(&offline["goal"], progress);
    assert_eq!(offline["task"], second.last().unwrap()["task"]);
    assert_eq!(offline["task"]["id"], set["goal"]["id"]);
    assert_eq!(offline["task"]["state"], "active");
    assert_eq!(offline["task"]["artifacts"][0]["state"], "saved");
    atomic_write(&config_path, config_text.as_bytes()).unwrap();
    let bad = w.path("04_Requirements/INVALID-GOAL-FIXTURE.md").unwrap();
    atomic_write(&bad, note(json!({"type":"prd","id":"INVALID-GOAL-FIXTURE","title":"An incomplete fixture","language":"en","version":1,"doc_status":"draft"}), "# An incomplete fixture").unwrap().as_bytes()).unwrap();
    let failure = chat_json_output(
        json_chat(&w)
            .args(["--session", id])
            .output()
            .await
            .unwrap(),
        0,
        "completed",
    );
    assert_eq!(
        failure.last().unwrap()["continuation"]["saved_drafts"],
        json!([])
    );
    let failed_check = &failure.last().unwrap()["goal"];
    assert_eq!(failed_check["status"], "active");
    assert_eq!(
        failed_check["validation"]["report"]["call_id"],
        "failed-check"
    );
    assert_eq!(failed_check["validation"]["exit_code"], 1);
    std::fs::remove_file(bad).unwrap();
    let third = chat_json_output(
        json_chat(&w)
            .args(["--session", id])
            .output()
            .await
            .unwrap(),
        0,
        "completed",
    );
    let complete = &third.last().unwrap()["goal"];
    assert_eq!(third.last().unwrap()["task"]["state"], "done");
    assert_eq!(
        third.last().unwrap()["task"]["objective"],
        "Record the fixture review and validate it."
    );
    assert_eq!(complete["status"], "completed", "{complete}");
    assert_eq!(
        complete["validation"]["report"]["call_id"],
        "after-draft-check"
    );
    assert_eq!(complete["validation"]["exit_code"], 0);
    assert_eq!(
        complete["validation"]["drafts"][0]["sha256"],
        hash(w.read(target).unwrap().as_bytes())
    );
    let report = w
        .read(third.last().unwrap()["run"].as_str().unwrap())
        .unwrap();
    assert!(
        report.contains("Persistent task goal")
            && report.contains("after-draft-check")
            && report.contains("goal-draft")
    );
    {
        let req = requests.lock().unwrap();
        assert!(
            req[0]["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("Record the fixture review and validate it.")
        );
        let instructions = req[4]["messages"][0]["content"].as_str().unwrap();
        assert!(
            instructions.contains("Current application task")
                && instructions.contains(set["task"]["id"].as_str().unwrap())
        );
        assert!(
            req[3]["messages"]
                .to_string()
                .contains("blocked_by_goal_scope")
        );
        assert!(
            req[4]["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("goal-draft")
        );
    }

    let changed = format!("{}\nExternal edit.\n", w.read(target).unwrap());
    atomic_write(&w.path(target).unwrap(), changed.as_bytes()).unwrap();
    let stale = goal_output(goal_command(&w).args(["status", "--session", id, "--json"])).await;
    assert_eq!(stale["goal"]["status"], "stale");
    assert_eq!(stale["task"]["state"], "blocked");
    assert_eq!(stale["task"]["artifacts"][0]["state"], "stale");
    assert_eq!(stale["goal"]["completed_at"], complete["completed_at"]);
    assert_eq!(stale["goal"]["validation_current"], false);
    let cleared = goal_output(goal_command(&w).args(["clear", "--session", id, "--json"])).await;
    assert_eq!(cleared["goal"], Value::Null);
    let replacement = goal_output(goal_command(&w).args([
        "set",
        "--session",
        id,
        "--objective",
        "Recheck the revised fixture.",
        "--draft",
        target,
        "--json",
    ]))
    .await;
    assert_ne!(replacement["goal"]["id"], complete["id"]);
    assert_eq!(replacement["goal"]["drafts"][0]["receipt"], Value::Null);
    task.abort();
}

#[tokio::test]
async fn persistent_prd_goal_respects_tool_approval_clarification_and_draft_confirmation() {
    let (_dir, w) = fixture();
    let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let target = args["path"].as_str().unwrap().to_owned();
    let source = args["citations"][0]["path"].as_str().unwrap();
    let decision = "The user's answer confirms the integer range from 1 through 7.";
    let (url, queue, requests, task) = server(vec![
        chat("",vec![call(0,"permission","pm",json!({"command":"settings","args":["--document-language","zh-TW"]}))]),
        chat("",vec![call(0,"question","ask_clarification",json!({"question":"Which documented duration range applies?","body":"Confirm the applicable range before drafting.","blocking_scope":"records","affected_paths":[target]}))]),
        chat("",vec![call(0,"blocked-draft","write_draft",args.clone())]),
        chat("The draft depends on the open question.",vec![]),
    ]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&cfg).unwrap().as_bytes(),
    )
    .unwrap();
    let set = goal_output(goal_command(&w).args([
        "set",
        "--stage",
        "prd",
        "--objective",
        "[preview-drafts] Draft the confirmed duration behavior.",
        "--draft",
        &target,
        "--json",
    ]))
    .await;
    let id = set["session_id"].as_str().unwrap();
    let pause = chat_json_output(
        json_chat(&w)
            .args(["--session", id])
            .output()
            .await
            .unwrap(),
        0,
        "waiting_approval",
    );
    assert_eq!(pause.last().unwrap()["goal"]["status"], "active");
    let refused = goal_command(&w)
        .args(["clear", "--session", id])
        .output()
        .await
        .unwrap();
    assert!(!refused.status.success());
    let denied = chat_json_output(
        json_chat(&w)
            .args(["--session", id, "--deny"])
            .output()
            .await
            .unwrap(),
        0,
        "cancelled",
    );
    assert_eq!(denied.last().unwrap()["goal"]["status"], "active");
    assert_eq!(w.language().unwrap(), "en");

    let blocked = chat_json_output(
        json_chat(&w)
            .args(["--session", id])
            .output()
            .await
            .unwrap(),
        0,
        "waiting_clarification",
    );
    let question = blocked.last().unwrap()["pending"]["questions"][0]
        .as_str()
        .unwrap();
    assert_eq!(
        blocked.last().unwrap()["task"]["state"],
        "waiting_for_answer"
    );
    let independent = chat_json_output(
        json_chat(&w)
            .args(["--session", id, "--independent"])
            .output()
            .await
            .unwrap(),
        0,
        "waiting_clarification",
    );
    assert_eq!(
        independent.last().unwrap()["goal"]["drafts"][0]["receipt"],
        Value::Null
    );
    assert!(!w.path(&target).unwrap().exists());

    queue.lock().unwrap().extend([
        chat(
            "",
            vec![call(
                0,
                "resolve",
                "resolve_clarification",
                json!({"path":question,"disposition":"decision","resolution":decision}),
            )],
        ),
        chat("Review the clarification conclusion.", vec![]),
    ]);
    let answered = json_chat(&w)
        .args([
            "--session",
            id,
            "--answer",
            question,
            "The documented range is 1 through 7.",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        answered.status.success(),
        "{}",
        String::from_utf8_lossy(&answered.stderr)
    );
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let mut session: Session = store.load(id).unwrap();
    confirm_phase(&w, &store, &mut session);
    let path = &session.questions[0].path;
    let bytes = w.read(path).unwrap();
    let meta = workspace::parse_note(&bytes).unwrap().0;
    let asset = meta["answer_path"].as_str().unwrap();
    let mut units = assessment_values(
        args["content"].as_str().unwrap(),
        source,
        &w.read(source).unwrap(),
    );
    units[1]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":asset,"line":fixture_line(&w.read(asset).unwrap(),decision)}));
    units[1]["applies_decisions"] = json!([meta["id"]]);
    let review = chat(
        "",
        vec![call(
            0,
            "review",
            "submit_grounding_review",
            json!({
                "decision":"supported","checked_sources":[source,path,asset],"assessments":units,"findings":[],"question":"","body":""
            }),
        )],
    );
    let mut args = args;
    args["citations"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":path,"sha256":hash(bytes.as_bytes())}));
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "confirmed-draft", "write_draft", args)]),
        review,
        chat("Draft applied.", vec![]),
    ]);
    let preview = chat_json_output(
        json_chat(&w)
            .args(["--session", id])
            .output()
            .await
            .unwrap(),
        0,
        "waiting_draft_review",
    );

    let before = preview.last().unwrap();
    assert_eq!(before["goal"]["status"], "active");
    assert_eq!(before["task"]["state"], "waiting_for_confirmation");
    assert_eq!(before["goal"]["drafts"][0]["receipt"], Value::Null);
    assert!(!w.path(&target).unwrap().exists());
    let preview_id = before["pending"]["preview_id"].as_str().unwrap();
    let after = chat_json_output(
        json_chat(&w)
            .args(["--session", id, "--apply-draft", preview_id])
            .output()
            .await
            .unwrap(),
        0,
        "completed",
    );
    assert_eq!(
        after.last().unwrap()["clarification_receipts"][0]["adoption"][0]["state"],
        "reflected"
    );
    assert_eq!(
        w.read(&target).unwrap(),
        store
            .load::<Session>(id)
            .unwrap()
            .draft_reviews
            .last()
            .unwrap()
            .packet
            .candidate
    );
    assert_eq!(after.last().unwrap()["goal"]["status"], "completed");
    assert_eq!(
        after.last().unwrap()["goal"]["drafts"][0]["receipt"]["call_id"],
        "confirmed-draft"
    );
    assert_eq!(requests.lock().unwrap().len(), 9);
    task.abort();
}

#[tokio::test]
async fn chat_json_correlates_tool_progress_provider_usage_and_written_reports() {
    let (_dir, w) = fixture();
    let source = "01_Sources/Assets/stream-fixture.txt";
    atomic_write(&w.path(source).unwrap(), b"PRIVATE_SOURCE_FIXTURE").unwrap();
    let text_response = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({
            "choices": [{"delta":{"content":"檢查完成。\nReceipt.","reasoning_content":"PRIVATE_REASONING_FIXTURE"},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":15,"completion_tokens":8,"total_tokens":23}
        })
    );
    let (url, _, _, task) = server(vec![
        chat(
            "",
            vec![
                call(0, "read", "read_document", json!({"path":source})),
                call(1, "check", "pm", json!({"command":"validate","args":[]})),
            ],
        ),
        text_response,
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&cfg).unwrap().as_bytes(),
    )
    .unwrap();
    let output = json_chat(&w)
        .arg("Check the test Vault.")
        .output()
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("PRIVATE_SOURCE_FIXTURE") && !stdout.contains("PRIVATE_REASONING_FIXTURE")
    );
    let lines = chat_json_output(output, 0, "completed");
    assert_eq!(lines[0]["stage"], "workflow");
    assert!(lines[0]["session_id"].is_string());
    assert!(
        lines
            .iter()
            .any(|e| e["type"] == "turn.state_changed" && e["status"] == "running")
    );
    assert!(
        lines
            .iter()
            .any(|e| e["type"] == "turn.progress" && e["phase"] == "waiting_for_model")
    );
    assert!(
        lines
            .iter()
            .any(|e| e["type"] == "assistant.text.delta" && e["text"] == "檢查完成。\nReceipt.")
    );
    assert!(
        lines
            .iter()
            .any(|e| e["type"] == "usage.updated" && e["usage"]["total_tokens"] == 23)
    );
    let states = lines
        .iter()
        .filter(|e| e["type"] == "tool.updated" && e["call_id"] == "check")
        .map(|e| e["state"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(states, ["requested", "running", "result_recorded"]);
    let finish = lines.last().unwrap();
    assert_eq!(finish["run"], Value::Null);
    assert_eq!(finish["pending"], Value::Null);
    let report = &finish["artifacts"][0];
    assert_eq!(report["kind"], "report");
    assert_eq!(
        report["sha256"],
        hash(w.read(report["path"].as_str().unwrap()).unwrap().as_bytes())
    );
    task.abort();
}

#[tokio::test]
async fn chat_json_surfaces_clarification_approval_and_offline_denial() {
    let (_dir, w) = fixture();
    let (url, _, req, task) = server(vec![
        chat(
            "",
            vec![call(
                0,
                "ask",
                "ask_clarification",
                json!({"question":"Who owns review?","body":"A named reviewer is required."}),
            )],
        ),
        chat(
            "",
            vec![call(
                0,
                "settings",
                "pm",
                json!({"command":"settings","args":["--document-language","zh-TW"]}),
            )],
        ),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let config_path = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(&config_path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();

    let question = chat_json_output(
        json_chat(&w)
            .arg("Ask about the missing owner.")
            .output()
            .await
            .unwrap(),
        0,
        "waiting_clarification",
    );
    let end = question.last().unwrap();
    assert_eq!(end["continuation"]["outcome"], "waiting_for_user");
    assert_eq!(end["pending"]["kind"], "clarification");
    let question_path = end["pending"]["questions"][0].as_str().unwrap();
    assert_eq!(end["artifacts"][0]["kind"], "question");
    assert_eq!(end["artifacts"][0]["path"], question_path);
    let original = w.read(question_path).unwrap();
    assert!(original.contains("Who owns review?"));
    let (meta, body) = workspace::parse_note(&original).unwrap();
    let id = end["session_id"].as_str().unwrap();
    for (field, value) in [
        ("session_id", "someone-else"),
        ("type", "Reference"),
        ("workflow_status", "withdrawn"),
        ("workflow_status", "resolved"),
        ("blocking_scope", "invalid"),
    ] {
        let mut changed = meta.clone();
        changed[field] = json!(value);
        atomic_write(
            &w.path(question_path).unwrap(),
            note(changed, &body).unwrap().as_bytes(),
        )
        .unwrap();
        let inspected = chat_json_output(
            json_chat(&w)
                .args(["--session", id])
                .output()
                .await
                .unwrap(),
            0,
            "waiting_clarification",
        );
        assert_eq!(
            inspected.last().unwrap()["continuation"]["outcome"],
            "clarification_pending",
            "{field}={value}"
        );
    }
    atomic_write(&w.path(question_path).unwrap(), original.as_bytes()).unwrap();
    let inspected = chat_json_output(
        json_chat(&w)
            .args(["--session", id])
            .output()
            .await
            .unwrap(),
        0,
        "waiting_clarification",
    );
    assert_eq!(
        inspected.last().unwrap()["continuation"]["outcome"],
        "waiting_for_user"
    );

    let approval = chat_json_output(
        json_chat(&w)
            .arg("Change the staged workspace language.")
            .output()
            .await
            .unwrap(),
        0,
        "waiting_approval",
    );
    let end = approval.last().unwrap();
    let session = end["session_id"].as_str().unwrap();
    assert_eq!(end["pending"]["kind"], "approval");
    assert_eq!(end["pending"]["call"]["call_id"], "settings");
    assert!(approval.iter().any(|e| e["state"] == "approval_required"));
    assert!(!approval.iter().any(|e| e.to_string().contains("zh-TW")));
    std::fs::remove_file(config_path).unwrap();
    let inspected = chat_json_output(
        json_chat(&w)
            .args(["--session", session])
            .output()
            .await
            .unwrap(),
        0,
        "waiting_approval",
    );
    assert_eq!(inspected.len(), 2);
    assert_eq!(inspected[0]["session_id"], end["session_id"]);
    assert_ne!(inspected[0]["turn_id"], end["turn_id"]);
    let denied = chat_json_output(
        json_chat(&w)
            .args(["--session", session, "--deny"])
            .output()
            .await
            .unwrap(),
        0,
        "cancelled",
    );
    assert_eq!(denied.last().unwrap()["run"], end["run"]);
    assert_eq!(w.language().unwrap(), "en");
    assert_eq!(req.lock().unwrap().len(), 2);
    task.abort();
}

#[tokio::test]
async fn chat_json_distinguishes_preflight_failure_provider_failure_limits_and_reconciliation() {
    let (_dir, w) = fixture();
    let config_path = w.path(".pm-agent/config.toml").unwrap();
    let failed = chat_json_output(
        json_chat(&w)
            .arg("Check missing configuration.")
            .output()
            .await
            .unwrap(),
        1,
        "failed",
    );
    assert_eq!(failed[0]["session_id"], Value::Null);
    assert!(
        failed[1]["diagnostic"]
            .as_str()
            .unwrap()
            .contains("config.toml")
    );
    assert_eq!(failed[1]["run"], Value::Null);

    let (url, _, req, task) = server(vec!["data: [DONE]\n\n".to_owned()]).await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    let save_config = |cfg: &Config| {
        atomic_write(&config_path, toml::to_string(cfg).unwrap().as_bytes()).unwrap()
    };
    save_config(&cfg);
    let failure = chat_json_output(
        json_chat(&w)
            .arg("Check the truncated response.")
            .output()
            .await
            .unwrap(),
        2,
        "failed",
    );
    assert_eq!(failure.last().unwrap()["continuation"]["outcome"], "failed");
    assert_eq!(failure.last().unwrap()["turn_result"], "error");
    assert_eq!(failure.last().unwrap()["task"]["state"], "recoverable");
    assert_eq!(failure.last().unwrap()["run"], Value::Null);

    cfg.session_limits.max_total_tokens = Some(0);
    save_config(&cfg);
    let limited = chat_json_output(
        json_chat(&w)
            .arg("Check the configured guard.")
            .output()
            .await
            .unwrap(),
        2,
        "limit_reached",
    );
    assert!(
        limited.last().unwrap()["diagnostic"]
            .as_str()
            .unwrap()
            .contains("limit")
    );

    cfg.session_limits.max_total_tokens = None;
    save_config(&cfg);
    let store =
        pm_agent::store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let interrupted =
        session_contract::seed_interrupted(&store, &runtime::fingerprint(&cfg).unwrap());
    let paused = chat_json_output(
        json_chat(&w)
            .args(["--session", &interrupted.id])
            .output()
            .await
            .unwrap(),
        2,
        "needs_reconciliation",
    );
    assert_eq!(paused.last().unwrap()["pending"]["kind"], "reconciliation");
    assert!(paused.last().unwrap().get("task").is_none());
    assert_eq!(
        paused.last().unwrap()["pending"]["call"]["call_id"],
        "interrupted"
    );
    session_contract::assert_awaiting_reconciliation(&w, &store);
    let reopened = chat_json_output(
        json_chat(&w)
            .args(["--session", &interrupted.id])
            .output()
            .await
            .unwrap(),
        2,
        "needs_reconciliation",
    );
    assert_eq!(
        reopened.last().unwrap()["pending"],
        paused.last().unwrap()["pending"]
    );
    session_contract::assert_awaiting_reconciliation(&w, &store);
    assert_eq!(req.lock().unwrap().len(), 1);
    task.abort();
}

#[tokio::test]
async fn chat_json_flushes_text_before_provider_finishes_and_records_interrupt() {
    use futures_util::StreamExt;
    use std::{io, process::Stdio, time::Duration};
    use tokio::io::{AsyncBufReadExt, BufReader};

    let (_dir, w) = fixture();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let app = Router::new().route("/v1/chat/completions", post(|| async {
            let chunk = format!("data: {}\n\n",json!({"choices":[{"delta":{"content":"Before interrupt"},"finish_reason":null}]}));
            let body = axum::body::Body::from_stream(futures_util::stream::once(async { Ok::<_,io::Error>(chunk) }).chain(futures_util::stream::pending()));
            ([("content-type","text/event-stream")],body)
        }));
        axum::serve(listener, app).await.unwrap();
    });
    let mut cfg = config(format!("http://{addr}/v1"), Protocol::ChatCompletions);
    cfg.providers.get_mut("fixture").unwrap().timeout_seconds = 20;
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&cfg).unwrap().as_bytes(),
    )
    .unwrap();
    let mut child = json_chat(&w)
        .arg("Start a streaming reply.")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut output = String::new();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let line = reader.next_line().await.unwrap().unwrap();
            output.push_str(&line);
            output.push('\n');
            if serde_json::from_str::<Value>(&line).unwrap()["type"] == "assistant.text.delta" {
                break;
            }
        }
    })
    .await
    .expect("JSONL should be flushed while the SSE response is open");
    let pid = child.id().unwrap().to_string();
    assert!(
        tokio::process::Command::new("kill")
            .args(["-INT", &pid])
            .status()
            .await
            .unwrap()
            .success()
    );
    let code = tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(line) = reader.next_line().await.unwrap() {
            output.push_str(&line);
            output.push('\n');
        }
        child.wait().await.unwrap().code()
    })
    .await
    .unwrap();
    assert_eq!(code, Some(2));
    let lines = parse_chat_json(&output, "cancelled");
    assert!(lines.iter().any(|e| e["text"] == "Before interrupt"));
    assert_eq!(lines.last().unwrap()["run"], Value::Null);
    task.abort();
}

#[tokio::test]
async fn chat_json_steering_rejects_stale_ids_and_replaces_streams_for_both_protocols() {
    use futures_util::StreamExt;
    use std::{io, process::Stdio, time::Duration};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    type StateData = (Protocol, Requests);
    const CORRECTION: &str = "Use the corrected scope.";

    async fn handler(
        State((protocol, requests)): State<StateData>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        let first = {
            let mut requests = requests.lock().unwrap();
            requests.push(body);
            requests.len() == 1
        };
        let body = if first {
            let partial = match protocol {
                Protocol::ChatCompletions => {
                    json!({"choices":[{"delta":{"content":"Obsolete stream"},"finish_reason":null}]})
                }
                Protocol::Responses => {
                    json!({"type":"response.output_text.delta","delta":"Obsolete stream"})
                }
            };
            let chunk = format!("data: {partial}\n\n");
            axum::body::Body::from_stream(
                futures_util::stream::once(async { Ok::<_, io::Error>(chunk) })
                    .chain(futures_util::stream::pending()),
            )
        } else {
            let completed = match protocol {
                Protocol::ChatCompletions => chat("Corrected response.", vec![]),
                Protocol::Responses => format!(
                    "data: {}\n\ndata: {}\n\n",
                    json!({"type":"response.output_text.delta","delta":"Corrected response."}),
                    json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Corrected response."}]}]}})
                ),
            };
            axum::body::Body::from(completed)
        };
        ([("content-type", "text/event-stream")], body)
    }

    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let requests = Arc::new(Mutex::new(vec![]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = config(
            format!("http://{}/v1", listener.local_addr().unwrap()),
            protocol.clone(),
        );
        let app = Router::new()
            .route("/v1/chat/completions", post(handler))
            .route("/v1/responses", post(handler))
            .with_state((protocol, requests.clone()));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&cfg).unwrap().as_bytes(),
        )
        .unwrap();
        let mut child = json_chat(&w)
            .args(["--steer-stdin", "Start the original task."])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap()).lines();
        let output = tokio::time::timeout(Duration::from_secs(10), async {
            let mut output = String::new();
            let mut turn_id = None;
            while let Some(line) = reader.next_line().await.unwrap() {
                let value = serde_json::from_str::<Value>(&line).unwrap();
                output.push_str(&line);
                output.push('\n');
                if value["type"] == "turn.started" {
                    turn_id = value["turn_id"].as_str().map(String::from);
                }
                if value["text"] == "Obsolete stream" {
                    stdin.write_all(b"{\"turn_id\":\"stale-turn\",\"text\":\"Ignore this stale correction\"}\n").await.unwrap();
                }
                if value["type"] == "turn.steering" && value["state"] == "rejected" {
                    assert!(value["reason"].as_str().unwrap().contains("Stale turn ID"));
                    let frame = json!({"turn_id":turn_id,"text":CORRECTION});
                    stdin.write_all(format!("{frame}\n").as_bytes()).await.unwrap();
                }
            }
            assert!(child.wait().await.unwrap().success(), "{output}");
            output
        }).await.expect("Steered Chat should finish while stdin and the original SSE response remain open");
        let lines = parse_chat_json(&output, "completed");
        let receipt = &lines
            .iter()
            .find(|line| line["type"] == "turn.steering" && line["state"] == "applied")
            .unwrap()["receipt"];
        assert_eq!(receipt["turn_id"], lines[0]["turn_id"]);
        assert!(
            lines
                .iter()
                .any(|line| line["text"] == "Corrected response.")
        );
        let store =
            pm_agent::store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let saved: Session = store
            .load(lines[0]["session_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(saved.steering.len(), 1);
        let applied = &saved.steering[0];
        let history_index = saved
            .history
            .iter()
            .position(|item| {
                item["role"] == "user"
                    && item["content"]
                        .as_str()
                        .is_some_and(|text| text.ends_with(CORRECTION))
            })
            .unwrap();
        assert_eq!(applied.history_index, Some(history_index));
        assert_eq!(
            receipt,
            &json!({
                "correction_id": applied.correction_id,
                "turn_id": lines[0]["turn_id"],
                "received_at": applied.received_at,
                "history_index": history_index,
                "sha256": hash(CORRECTION.as_bytes()),
                "requests_before_correction": 1,
                "superseded_calls": [],
                "superseded_preview": null,
            }),
        );
        assert!(
            !std::fs::read_dir(w.path("01_Sources/Assets").unwrap())
                .unwrap()
                .any(|entry| entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("USER-"))
        );
        let history = serde_json::to_string(&saved.history).unwrap();
        assert!(history.contains(CORRECTION));
        assert!(
            !history.contains("Obsolete stream")
                && !history.contains("Ignore this stale correction")
        );
        assert_eq!(saved.request_ledger.unwrap().requests.len(), 2);
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].to_string().contains(CORRECTION));
        server.abort();
    }
}

#[tokio::test]
async fn clarification_prevents_parallel_write_and_resumes_after_actual_answer() {
    let (_dir, w) = fixture();
    let (url,q,_,server)=server(vec![chat("",vec![call(0,"write","write_draft",json!({})),call(1,"ask","ask_clarification",json!({"question":"Which approval owner is responsible?","body":"The source does not name an owner. Provide the owner before generating the PRD."}))])]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    let runtime = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut session = Session::new(&cfg, "prd").unwrap();
    runtime
        .input(&mut session, "Create a PRD from the project charter.")
        .unwrap();
    let (tx, mut rx) = events();
    runtime
        .run(&mut session, None, &tx, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(session.status, Status::WaitingClarification);
    assert_eq!(session.questions.len(), 1);
    assert!(session.pending.is_empty());
    let displayed = std::iter::from_fn(|| rx.try_recv().ok())
        .any(|e| matches!(e,Event::Notice(t) if t.contains("Which approval owner")));
    assert!(displayed);
    let question = session.questions[0].path.clone();
    let id = session.id.clone();
    drop(runtime);
    let runtime = Runtime::open(w.clone(), cfg).await.unwrap();
    let mut session: Session = runtime.store.load(&id).unwrap();
    runtime
        .answer(
            &mut session,
            &question,
            "The approval owner is the designated service manager; no individual has been named.",
        )
        .unwrap();
    q.lock().unwrap().push_back(chat("",vec![call(0,"resolve","resolve_clarification",json!({"path":question,"disposition":"decision","resolution":"The user identified the responsible role; the individual's name remains unspecified."}))]));
    q.lock().unwrap().push_back(chat(
        "The responsible role was recorded; no individual was invented.",
        vec![],
    ));
    runtime
        .run(&mut session, None, &tx, &CancellationToken::new())
        .await
        .unwrap();
    assert!(!session.questions[0].resolved);
    confirm_phase(&w, &runtime.store, &mut session);
    assert!(session.questions[0].resolved);
    assert!(w.read(&question).unwrap().contains("answer_source"));
    server.abort();
}

#[tokio::test]
async fn tool_roundtrip_creates_a_sourced_draft_and_preserves_hashes() {
    let (_dir, w) = fixture();
    let source = w.read("00_Governance/Project.md").unwrap();
    let draft = note(
        json!({"id":"PRD-TEST","type":"prd","title":"Draft","doc_status":"draft","language":"en"}),
        "# Draft\n\nThe charter requires confirmed project inputs.",
    )
    .unwrap();
    let (url,_,requests,server)=server(vec![chat("",vec![call(0,"read","read_document",json!({"path":"00_Governance/Project.md"}))]),chat("",vec![call(0,"write","write_draft",json!({"path":"04_Requirements/PRD/PRD-TEST.md","content":draft,"expected_hash":null,"citations":[{"path":"00_Governance/Project.md","sha256":hash(source.as_bytes())}]}))]),supported_review("00_Governance/Project.md", &draft, &source),chat("Draft saved; semantic review remains necessary.",vec![])]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    let runtime = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    runtime
        .input(
            &mut s,
            "[preview-drafts] Create a draft grounded in the charter.",
        )
        .unwrap();
    runtime
        .run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    let path = "04_Requirements/PRD/PRD-TEST.md";
    assert_eq!(s.status, Status::WaitingDraftReview);
    assert!(!w.path(path).unwrap().exists());
    assert_eq!(requests.lock().unwrap().len(), 3);
    let preview = s.draft_preview.as_ref().unwrap();
    assert!(preview.text.contains("+ "));
    assert!(
        preview
            .text
            .contains("The charter requires confirmed project inputs.")
    );
    assert!(preview.text.contains(&hash(source.as_bytes())));
    assert!(preview.text.contains("Open questions\nNone recorded."));
    let preview_id = preview.id.clone();
    drop(runtime);
    let runtime = Runtime::open_chat(w.clone(), cfg).await.unwrap();
    let mut s: Session = runtime.store.load(&s.id).unwrap();
    assert!(runtime.decision(&mut s, true).is_err());
    assert!(runtime.confirm_draft(&mut s, "older-preview").is_err());
    assert!(!w.path(path).unwrap().exists());
    runtime.confirm_draft(&mut s, &preview_id).unwrap();
    let mut s: Session = runtime.store.load(&s.id).unwrap();
    runtime
        .run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert!(s.draft_preview.is_none());
    assert!(
        w.read("04_Requirements/PRD/PRD-TEST.md")
            .unwrap()
            .contains("evidence_paths")
    );
    let req = requests.lock().unwrap();
    assert_eq!(req.len(), 4);
    assert!(
        req[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "tool" && m["tool_call_id"] == "read")
    );
    let run = w.read(&format!("90_Agent/Runs/RUN-{}.md", s.id)).unwrap();
    assert!(run.contains("## Applied draft previews"));
    assert!(run.contains(&preview_id));
    assert!(run.contains(&hash(w.read(path).unwrap().as_bytes())));
    server.abort();
}

#[tokio::test]
async fn chat_draft_preview_rejects_changes_to_the_original_source_or_baseline() {
    use pm_agent::{baselines, records::Records};

    for changed in ["original", "source", "baseline", "baseline_decision"] {
        let (_dir, w) = fixture();
        let mut args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
        let path = args["path"].as_str().unwrap().to_owned();
        let source = args["citations"][0]["path"].as_str().unwrap().to_owned();
        let original = note(json!({"id":"PRD-GROUND","type":"prd","title":"Grounding fixture","version":1,"doc_status":"draft","language":"en"}), "# Grounding fixture\n\nPrevious text.").unwrap();
        atomic_write(&w.path(&path).unwrap(), original.as_bytes()).unwrap();
        args["expected_hash"] = json!(hash(original.as_bytes()));
        let baseline = baselines::capture(
            &Records::load(&w).unwrap(),
            "BL-PREVIEW",
            &["PRD-GROUND".into()],
        )
        .unwrap();
        let manifest = baseline["manifest"].as_str().unwrap();
        let review = supported_review(
            &source,
            args["content"].as_str().unwrap(),
            &w.read(&source).unwrap(),
        );
        let (url, _, requests, server) = server(vec![
            chat("", vec![call(0, "draft", "write_draft", args)]),
            review,
        ])
        .await;
        let cfg = config(url, Protocol::ChatCompletions);
        let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "prd").unwrap();
        rt.input(&mut s, "[preview-drafts] Propose the updated PRD.")
            .unwrap();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(s.status, Status::WaitingDraftReview, "{:?}", s.error);
        let preview = s.draft_preview.as_ref().unwrap();
        assert!(preview.text.contains("Previous text."));
        assert!(preview.text.contains("BL-PREVIEW"));
        let preview_id = preview.id.clone();
        rt.confirm_draft(&mut s, &preview_id).unwrap();
        match changed {
            "original" => atomic_write(
                &w.path(&path).unwrap(),
                format!("{original}\nExternal edit\n").as_bytes(),
            )
            .unwrap(),
            "source" => {
                atomic_write(&w.path(&source).unwrap(), b"Source changed after preview").unwrap()
            }
            "baseline" => {
                let mut value: Value = serde_json::from_str(&w.read(manifest).unwrap()).unwrap();
                value["created_at"] = json!("changed after preview");
                atomic_write(
                    &w.path(manifest).unwrap(),
                    &serde_json::to_vec(&value).unwrap(),
                )
                .unwrap();
            }
            "baseline_decision" => {
                let decision = note(json!({"id":"DEC-PREVIEW","type":"decision","title":"Baseline decision","decision_type":"baseline_approval","baseline_id":"BL-PREVIEW","baseline_sha256":baseline["manifest_sha256"],"workflow_status":"accepted","decided_by":"Synthetic fixture","decided_at":"2026-10-15T00:00:00Z","decision_evidence":"Fixture","language":"en"}), "# Baseline decision").unwrap();
                atomic_write(
                    &w.path("07_Decisions/DEC-PREVIEW.md").unwrap(),
                    decision.as_bytes(),
                )
                .unwrap();
            }
            _ => unreachable!(),
        }
        let current = w.read(&path).unwrap();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(s.status, Status::Failed, "{changed}: {:?}", s.error);
        assert!(
            s.error
                .as_deref()
                .unwrap()
                .contains("Draft preview is stale")
        );
        assert!(s.draft_preview.is_none() && s.pending.is_empty());
        assert_eq!(w.read(&path).unwrap(), current);
        assert!(rt.store.calls(&s.id).unwrap().is_empty());
        assert_eq!(requests.lock().unwrap().len(), 2);
        server.abort();
    }
}

#[tokio::test]
async fn chat_auto_saves_exact_review_once_and_distinguishes_manual_bytes() {
    identical_save(false).await;
}

#[tokio::test]
async fn glossary_repairs_legacy_once_without_issuing_another_review() {
    identical_save(true).await;
}

async fn identical_save(glossary: bool) {
    let (_dir, w) = fixture();
    let mut args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let (stage, objective) = if glossary {
        let path = "02_Domain/test/CONTEXT.md";
        args["path"] = json!(path);
        let (_, body) = workspace::parse_note(args["content"].as_str().unwrap()).unwrap();
        let legacy=note(json!({"id":"LANG-test","type":"glossary","context":"test","title":"Test glossary","language":w.language().unwrap(),"doc_status":"draft"}),&body).unwrap();
        std::fs::create_dir_all(w.path(path).unwrap().parent().unwrap()).unwrap();
        atomic_write(&w.path(path).unwrap(), legacy.as_bytes()).unwrap();
        args["expected_hash"] = json!(hash(legacy.as_bytes()));
        args["content"] = json!(legacy);
        ("workflow", "$pm-language Save the glossary.")
    } else {
        ("prd", "Save the PRD.")
    };
    let path = args["path"].as_str().unwrap().to_owned();
    let source = args["citations"][0]["path"].as_str().unwrap();
    let review = supported_review(
        source,
        args["content"].as_str().unwrap(),
        &w.read(source).unwrap(),
    );
    let (url, q, requests, server) = server(vec![
        chat("", vec![call(0, "same-wire", "write_draft", args.clone())]),
        review,
        chat("Saved.", vec![]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&cfg).unwrap().as_bytes(),
    )
    .unwrap();
    let output = json_chat(&w)
        .args(["--stage", stage, objective])
        .output()
        .await
        .unwrap();
    let report = chat_json_output(output, 0, "completed");
    let store =
        pm_agent::store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap().pop().unwrap().0;
    let session: Session = store.load(&id).unwrap();
    let saved = w.read(&path).unwrap();
    assert_eq!(workspace::parse_note(&saved).unwrap().0["version"], 1);
    assert_eq!(
        report.last().unwrap()["artifacts"][0]["sha256"],
        hash(saved.as_bytes())
    );
    assert_eq!(session.draft_reviews[0].packet.candidate, saved);
    for (expected, text) in [
        ("draft_unchanged", saved.clone()),
        (
            "draft_revalidation_required",
            saved.replace("Integer", "Whole"),
        ),
    ] {
        if text != saved {
            atomic_write(&w.path(&path).unwrap(), text.as_bytes()).unwrap();
        }
        args["expected_hash"] = json!(hash(text.as_bytes()));
        let (mut m, body) = workspace::parse_note(&text).unwrap();
        m["version"] = json!(99);
        m["generated"] = json!({"at":"later"});
        args["content"] = json!(note(m, &body).unwrap());
        q.lock().unwrap().extend([
            chat("", vec![call(0, "same-wire", "write_draft", args.clone())]),
            chat("No write.", vec![]),
        ]);
        let output = json_chat(&w)
            .args(["--session", &id, objective])
            .output()
            .await
            .unwrap();
        chat_json_output(output, 0, "completed");
        let latest: Session = store.load(&id).unwrap();
        assert!(
            latest
                .history
                .iter()
                .rev()
                .find(|v| v["role"] == "tool")
                .unwrap()
                .to_string()
                .contains(expected)
        );
        assert_eq!(latest.draft_reviews.len(), 1);
        assert_eq!(w.read(&path).unwrap(), text);
        assert_eq!(store.calls(&id).unwrap().len(), 1);
    }
    assert_eq!(requests.lock().unwrap().len(), 7);
    server.abort();
}

#[tokio::test]
async fn chat_cli_reopens_and_applies_only_the_named_draft_preview() {
    let (_dir, w) = fixture();
    let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let path = args["path"].as_str().unwrap().to_owned();
    let source = args["citations"][0]["path"].as_str().unwrap();
    let review = supported_review(
        source,
        args["content"].as_str().unwrap(),
        &w.read(source).unwrap(),
    );
    let (url, _, requests, server) = server(vec![
        chat("", vec![call(0, "cli-draft", "write_draft", args)]),
        review,
        chat("Confirmed draft saved.", vec![]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let config_path = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(&config_path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
    let chat_command = || {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        command
            .arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&config_path)
            .arg("chat");
        command
    };
    let proposed = chat_command()
        .args(["--preview-drafts", "--stage", "prd", "Propose a PRD draft."])
        .output()
        .await
        .unwrap();
    let preview_output = String::from_utf8(proposed.stderr).unwrap();
    assert!(proposed.status.success(), "{preview_output}");
    assert!(
        preview_output.contains("Proposed changes") && preview_output.contains("--apply-draft")
    );
    let store =
        pm_agent::store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let (session_id, _) = store.sessions().unwrap().pop().unwrap();
    let session: Session = store.load(&session_id).unwrap();
    let preview = session.draft_preview.unwrap();

    let reopened = chat_command()
        .args(["--session", &session_id])
        .output()
        .await
        .unwrap();
    assert!(reopened.status.success());
    assert!(
        String::from_utf8(reopened.stderr)
            .unwrap()
            .contains(&preview.id)
    );
    let stream = chat_json_output(
        json_chat(&w)
            .args(["--session", &session_id])
            .output()
            .await
            .unwrap(),
        0,
        "waiting_draft_review",
    );
    let pending = &stream.last().unwrap()["pending"];
    assert_eq!(pending["kind"], "draft_review");
    assert_eq!(pending["preview_id"], preview.id);
    assert_eq!(pending["path"], path);
    assert!(
        pending["text"]
            .as_str()
            .unwrap()
            .contains("Proposed changes")
    );
    let wrong = chat_command()
        .args(["--session", &session_id, "--apply-draft", "wrong"])
        .output()
        .await
        .unwrap();
    assert!(!wrong.status.success());
    assert!(!w.path(&path).unwrap().exists());
    assert_eq!(requests.lock().unwrap().len(), 2);

    let applied = json_chat(&w)
        .args(["--session", &session_id, "--apply-draft", &preview.id])
        .output()
        .await
        .unwrap();
    let applied = chat_json_output(applied, 0, "completed");
    let draft = &applied.last().unwrap()["artifacts"][0];
    assert_eq!(draft["kind"], "draft");
    assert_eq!(draft["path"], path);
    assert_eq!(draft["sha256"], hash(w.read(&path).unwrap().as_bytes()));
    assert!(w.path(&path).unwrap().is_file());
    assert_eq!(requests.lock().unwrap().len(), 3);
    server.abort();
}

#[tokio::test]
async fn invalid_question_scope_replans_before_dispatching_parallel_writes() {
    let (_dir, w) = fixture();
    let planned = "04_Requirements/BRD-PILOT.md";
    let question = json!({"question":"Which completion rule applies?","body":"Two sources disagree.","blocking_scope":"project","affected_ids":["BRD-PILOT"]});
    let corrected = json!({"question":"Which completion rule applies?","body":"Two sources disagree.","blocking_scope":"records","affected_paths":[planned]});
    let (url, _, requests, server) = server(vec![
        chat(
            "",
            vec![
                call(0, "invalid", "ask_clarification", question),
                call(1, "later", "write_draft", json!({})),
            ],
        ),
        chat(
            "",
            vec![call(0, "corrected", "ask_clarification", corrected)],
        ),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
    let mut session = Session::new(&cfg, "brd").unwrap();
    rt.input(&mut session, "Identify conflicts in the brief.")
        .unwrap();
    rt.run(&mut session, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(session.status, Status::WaitingClarification);
    assert_eq!(session.questions.len(), 1);
    let note = w.read(&session.questions[0].path).unwrap();
    assert!(note.contains(planned));
    assert!(!w.path(planned).unwrap().exists());
    let replay = requests.lock().unwrap()[1].to_string();
    assert!(replay.contains("invalid_question_scope"));
    assert!(replay.contains("blocked_by_clarification"));
    server.abort();
}

#[tokio::test]
async fn classroom_booking_continues_in_one_chat_with_real_upstream_pins() {
    classroom_booking(false).await;
}

#[tokio::test]
async fn delivery_focused_classroom_suppresses_management_and_keeps_deposit_open() {
    classroom_booking(true).await;
}

fn delivery_focus(w: &Workspace) {
    let settings = "00_Governance/Settings.md";
    let (mut meta, body) = workspace::parse_note(&w.read(settings).unwrap()).unwrap();
    meta["clarification_mode"] = json!("delivery-focused");
    atomic_write(
        &w.path(settings).unwrap(),
        note(meta, &body).unwrap().as_bytes(),
    )
    .unwrap();
}

#[tokio::test]
async fn focused_public_chat_only_asks_requested_management_work() {
    let (_dir, w) = fixture();
    delivery_focus(&w);
    let mut args = json!({"question":"Who will track the KPI?","body":"Assign the tracking owner for the management report.","blocking_scope":"records","affected_paths":["04_Requirements/BRD-METRICS.md"]});
    let request = "Please identify who will track the KPI for the management report.";
    args["decision_impact"] = json!("incidental_management");
    let mut forged = args.clone();
    forged["decision_impact"] = json!("operator_requested");
    forged["request_quote"] = json!("invented operator request");
    let mut asked = forged.clone();
    asked["request_quote"] = json!(request);
    let (url, _, requests, server) = server(vec![
        chat("", vec![call(0, "incidental", "ask_clarification", args)]),
        chat(
            "",
            vec![call(0, "unrequested", "ask_clarification", forged)],
        ),
        chat("", vec![call(0, "requested", "ask_clarification", asked)]),
    ])
    .await;
    let config_path = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &config_path,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .arg("--config")
        .arg(config_path)
        .args(["chat", request])
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let records = pm_agent::records::Records::load(&w).unwrap();
    let questions: Vec<_> = records
        .active
        .iter()
        .filter(|d| d.kind == "question")
        .collect();
    assert_eq!(questions.len(), 1);
    assert_eq!(
        questions[0].metadata["decision_impact"],
        "operator_requested"
    );
    let calls = requests.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert!(calls[1].to_string().contains("no_material_question"));
    assert!(
        calls[2]
            .to_string()
            .contains("Quote the explicit management request")
    );
    server.abort();
}

async fn classroom_booking(focused: bool) {
    let (_dir, w) = fixture();
    if focused {
        delivery_focus(&w);
    }
    let rule = "A small classroom booking requires a time slot.";
    let brd = "04_Requirements/BRD-BOOK.md";
    let prd = "04_Requirements/PRD-BOOK.md";
    let req = "04_Requirements/REQ-SMALL.md";
    let large = "04_Requirements/REQ-LARGE.md";
    let pbi = "05_Backlog/PBI-SMALL.md";
    let tc = "08_Verification/Cases/TC-SMALL.md";
    let pin = |path: &str, text: &str| json!({"path":path, "sha256":hash(text.as_bytes())});
    let brd_note = note(json!({"type":"brd","id":"BRD-BOOK","title":"Classroom booking","language":"en","doc_status":"draft"}), &format!("# Booking\n\n{rule} Large-room deposit policy is disputed.")).unwrap();
    atomic_write(&w.path(brd).unwrap(), brd_note.as_bytes()).unwrap();
    let prd_note = note(json!({"type":"prd","id":"PRD-BOOK","title":"Booking","language":"en","parents":["[[BRD-BOOK]]"],"sources":[{"resource":brd,"sha256":hash(brd_note.as_bytes())}]}), &format!("# Requirements\n\n{rule}")).unwrap();
    atomic_write(&w.path(prd).unwrap(), prd_note.as_bytes()).unwrap();
    let asset = "01_Sources/Assets/classroom.md";
    atomic_write(
        &w.path(asset).unwrap(),
        b"# Classroom brief\n\n## Deposit terms",
    )
    .unwrap();
    let mut round = json!({"question":"Which deposit rule applies to the large classroom?","body":"See [brief](../01_Sources/Assets/classroom.md#Deposit%20terms).","decision_impact":"decision","blocking_scope":"records","affected_paths":[large],"related":[{"question":"Who authorizes the large-room refund?","body":"See [brief](../01_Sources/Assets/classroom.md#Deposit%20terms).","decision_impact":"decision","blocking_scope":"records","affected_paths":[large]}]});
    for (question, path) in [
        ("Who may cancel a booking?", "04_Requirements/REQ-CANCEL.md"),
        (
            "Which rooms may be booked on weekends?",
            "04_Requirements/REQ-WEEKEND.md",
        ),
    ] {
        round["related"].as_array_mut().unwrap().push(json!({
            "question":question, "body":"See [brief](../01_Sources/Assets/classroom.md#Deposit%20terms).",
            "decision_impact":"decision","blocking_scope":"records","affected_paths":[path]
        }));
    }
    if focused {
        round["related"].as_array_mut().unwrap().push(json!({"question":"Who tracks the internal KPI?","body":"Administrative follow-up only.","decision_impact":"incidental_management"}));
    }
    let mut malformed = round.clone();
    let broken = if focused {
        &mut malformed["related"][0]
    } else {
        &mut malformed
    };
    broken["body"] = json!("See [brief](01_Sources/Assets/classroom.md).");
    let (url, queue, requests, server) = server(vec![
        chat(
            "",
            vec![call(
                0,
                "discover",
                "query_documents_v2",
                json!({"type":"brd","query":"Classroom","limit":5}),
            )],
        ),
        chat(
            "",
            vec![call(
                0,
                "inspect",
                "read_document",
                json!({"path":brd,"expected_sha256":hash(brd_note.as_bytes())}),
            )],
        ),
        chat(
            "",
            vec![call(0, "bad-round", "ask_clarification", malformed)],
        ),
        chat(
            "",
            vec![call(0, "corrected-round", "ask_clarification", round)],
        ),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let config_path = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(&config_path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
    let chat_command = || {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&config_path)
            .arg("chat");
        cmd
    };
    let result=chat_command().arg("Use the classroom booking brief to draft the supported requirements, backlog and test design.").output().await.unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let store =
        pm_agent::store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let (id, _) = store.sessions().unwrap().pop().unwrap();
    let session: Session = store.load(&id).unwrap();
    assert_eq!(requests.lock().unwrap().len(), 4);
    let correction = requests.lock().unwrap()[3].to_string();
    assert!(
        correction.contains("invalid_question_scope")
            && correction.contains("../01_Sources/Assets/classroom.md")
    );
    assert_eq!(
        store
            .calls(&id)
            .unwrap()
            .iter()
            .filter(|r| r.name == "ask_clarification")
            .count(),
        1
    );
    assert_eq!(
        pm_agent::records::Records::load(&w)
            .unwrap()
            .active
            .iter()
            .filter(|d| d.kind == "question")
            .count(),
        4
    );
    assert_eq!(session.questions.len(), 4);
    let question = session.questions[0].path.clone();
    let before = w.read(&question).unwrap();
    let args = |path: &str, mut meta: Value, citations: Value| {
        meta["title"] = json!("Small classroom booking");
        meta["language"] = json!("en");
        meta["doc_status"] = json!("draft");
        let body = match meta["type"].as_str() {
            Some("pbi") => format!("# Booking backlog\n\n## Acceptance criteria\nAC-1: {rule}"),
            Some("testcase") => "# Time slot required\n\nSubmit a small-room booking without a slot. Expect the booking to remain incomplete.".into(),
            _ => format!("# Design\n\n{rule}"),
        };
        json!({"path":path,"content":note(meta,&body).unwrap(),"expected_hash":null,"citations":citations})
    };
    let original = "01_Sources/Assets/booking.txt";
    atomic_write(&w.path(original).unwrap(), rule.as_bytes()).unwrap();
    let evd = fixture_evidence(&w, original, rule).await;
    let r = args(
        req,
        json!({"type":"requirement","id":"REQ-SMALL","evidence":["EVD-REG"],"parents":["[[PRD-BOOK]]"],"version":1}),
        json!([
            pin(prd, &prd_note),
            pin(brd, &brd_note),
            pin(original, rule),
            pin(evd, &w.read(evd).unwrap())
        ]),
    );
    let mut missing = r.clone();
    missing["citations"] = json!([pin(brd, &brd_note)]);
    assert!(
        pm_agent::grounding::Packet::prepare(&w, &missing)
            .unwrap_err()
            .to_string()
            .contains(prd)
    );
    let overlap = args(
        large,
        json!({"type":"requirement","id":"REQ-LARGE","parents":["[[PRD-BOOK]]"]}),
        json!([pin(prd, &prd_note)]),
    );
    assert!(pm_agent::grounding::Packet::prepare(&w, &overlap).is_err());
    let packet = pm_agent::grounding::Packet::prepare(&w, &r).unwrap();
    let req_pin = pin(req, &packet.candidate);
    let b = args(
        pbi,
        json!({"type":"pbi","id":"PBI-SMALL","satisfies":["[[REQ-SMALL]]"]}),
        json!([req_pin]),
    );
    let t = args(
        tc,
        json!({"type":"testcase","id":"TC-SMALL","requirements":["[[REQ-SMALL]]"]}),
        json!([req_pin]),
    );
    let mut script = Vec::new();
    for (id, draft, sources) in [
        ("req", r, vec![brd, prd, original, evd]),
        ("pbi", b, vec![brd, prd, req, original, evd]),
        ("tc", t, vec![brd, prd, req, original, evd]),
    ] {
        script.push(chat("", vec![call(0, id, "write_draft", draft.clone())]));
        script.push(chat("",vec![call(0,&format!("review-{id}"),"submit_grounding_review",json!({"decision":"supported","checked_sources":sources,"assessments":assessment_values(draft["content"].as_str().unwrap(),brd,rule),"findings":[],"question":"","body":""}))]));
    }
    script.push(chat(
        "Small classroom design complete. Large classroom deposit remains open.",
        vec![],
    ));
    queue.lock().unwrap().extend(script);
    let result = chat_command()
        .args(["--session", &id, "--independent"])
        .output()
        .await
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let session: Session = store.load(&id).unwrap();
    assert_eq!(
        session.status,
        Status::WaitingClarification,
        "{:?}",
        session.error
    );
    assert_eq!(session.questions.len(), 4);
    assert_eq!(w.read(&question).unwrap(), before);
    assert!(!w.path(large).unwrap().exists());
    for path in [req, pbi, tc] {
        assert!(w.path(path).unwrap().is_file(), "{path}");
    }
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .args(["pm", "validate"])
        .output()
        .await
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let findings = report["findings"].as_array().unwrap();
    let has = |code: &str, level: &str| {
        findings
            .iter()
            .any(|f| f["file"] == req && f["code"] == code && f["level"] == level)
    };
    assert_eq!(has("DRAFT_OWNER_UNKNOWN", "WARN"), focused);
    assert_eq!(has("OWNERSHIP", "ERROR"), !focused);
    if focused {
        assert!(has("CONTEXT", "ERROR"));
    }
    let records = pm_agent::records::Records::load(&w).unwrap();
    let coverage =
        pm_agent::traceability::evidence_for(&records, records.by_id("REQ-SMALL").unwrap())
            .unwrap();
    assert_eq!(coverage.pbis[0].path, pbi);
    assert_eq!(coverage.cases[0].path, tc);
    assert!(coverage.runs.is_empty());
    // A scripted provider owns the semantic prerequisite. The public CLI must
    // preserve the unanswered siblings and capture only the selected answer.
    let parent = &session.questions[3];
    let child = "Which weekend opening hours apply to those rooms?";
    assert!(!session.questions.iter().any(|q| q.question == child));
    queue.lock().unwrap().push_back(chat(
        "",
        vec![call(
            0,
            "weekend-decision",
            "resolve_clarification",
            json!({"path":parent.path,"disposition":"decision","resolution":"Weekend bookings cover the small classroom."}),
        )],
    ));
    queue.lock().unwrap().push_back(chat(
        "",
        vec![call(
            0,
            "weekend-hours",
            "ask_clarification",
            json!({
                "question":child, "body":"The operator has now selected the weekend rooms.",
                "decision_impact":"decision", "blocking_scope":"records",
                "affected_paths":["04_Requirements/REQ-WEEKEND.md"],
                "related":[{"question":session.questions[0].question,"body":"Still pending.","decision_impact":"decision","blocking_scope":"records","affected_paths":[large]}]
            }),
        )],
    ));
    let before_answers = std::fs::read_dir(w.path("01_Sources/Assets").unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect::<std::collections::BTreeSet<_>>();
    let result = chat_command()
        .args([
            "--session",
            &id,
            "--answer",
            &parent.path,
            "Only the small classroom.",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let after: Session = store.load(&id).unwrap();
    assert_eq!(after.questions.len(), 5);
    assert_eq!(w.read(&question).unwrap(), before);
    assert!(after.questions.iter().any(|q| q.question == child));
    assert!(pm_agent::records::read(&w, &parent.path).unwrap().metadata["answer_path"].is_null());
    let assets = || {
        std::fs::read_dir(w.path("01_Sources/Assets").unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(assets(), before_answers);
    let preview = chat_command()
        .args(["--session", &id, "--finish-grilling"])
        .output()
        .await
        .unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview = String::from_utf8(preview.stdout).unwrap();
    assert!(
        preview.contains("Weekend bookings cover the small classroom.") && preview.contains(child)
    );
    assert!(!preview.contains("Only the small classroom."));
    let token = preview.split_whitespace().last().unwrap();
    assert_eq!(assets(), before_answers);
    let original = w.read(asset).unwrap();
    let citation = format!(
        "[Source](</{asset}#Deposit%20terms>) ({})",
        hash(original.as_bytes())
    );
    assert!(preview.contains(&citation), "Missing citation: {citation}");
    atomic_write(&w.path(asset).unwrap(), b"Replaced brief").unwrap();
    let stale = chat_command()
        .args(["--session", &id, "--finish-grilling", token])
        .output()
        .await
        .unwrap();
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("Preview changed"));
    assert_eq!(assets(), before_answers);
    assert_eq!(
        pm_agent::records::read(&w, &parent.path).unwrap().metadata["workflow_status"],
        "open"
    );
    atomic_write(&w.path(asset).unwrap(), original.as_bytes()).unwrap();
    for _ in 0..2 {
        let applied = chat_command()
            .args(["--session", &id, "--finish-grilling", token])
            .output()
            .await
            .unwrap();
        assert!(
            applied.status.success(),
            "{}",
            String::from_utf8_lossy(&applied.stderr)
        );
        assert_eq!(assets().difference(&before_answers).count(), 1);
    }
    let published = pm_agent::records::read(&w, &parent.path).unwrap();
    assert!(
        w.read(published.metadata["answer_path"].as_str().unwrap())
            .unwrap()
            .contains(&citation)
    );
    assert_eq!(
        pm_agent::clarification::answer(&w, &published).unwrap(),
        "Weekend bookings cover the small classroom."
    );
    assert_eq!(published.metadata["workflow_status"], "resolved");
    for sibling in &session.questions[..3] {
        assert!(
            pm_agent::records::read(&w, &sibling.path).unwrap().metadata["answer_path"].is_null()
        );
    }
    let conclusion = w
        .path(published.metadata["answer_path"].as_str().unwrap())
        .unwrap();
    let confirmed = std::fs::read(&conclusion).unwrap();
    let locator = published.metadata["resolution"].as_str().unwrap();
    for change in ["none", "source", "receipt", "restored"] {
        match change {
            "source" => atomic_write(&w.path(asset).unwrap(), b"Replaced brief").unwrap(),
            "receipt" => atomic_write(&conclusion, b"Unverified replacement").unwrap(),
            _ => {}
        }
        let section = if change == "restored" {
            Path::new(&session.questions[0].path)
                .file_stem()
                .unwrap()
                .to_str()
                .unwrap()
        } else {
            published.id.as_deref().unwrap()
        };
        queue.lock().unwrap().push_back(chat("",vec![call(0,&format!("read-{change}"),"read_document",json!({
            "path":published.metadata["answer_path"],"expected_sha256":hash(&confirmed),"section":section
        }))]));
        queue
            .lock()
            .unwrap()
            .push_back(chat("Continue supported work.", vec![]));
        let output = chat_command()
            .args(["--session", &id, "--independent"])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let wire = requests.lock().unwrap().last().unwrap().clone();
        let system = wire["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains(r#""state":"unresolved""#));
        let result: Value = serde_json::from_str(
            wire["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        if change == "none" {
            assert_eq!(
                result["content"],
                "Weekend bookings cover the small classroom."
            );
            assert_eq!(result["sha256"], hash(&confirmed));
            assert_eq!(result["section"], section);
            assert!(!result.to_string().contains(child));
        } else {
            assert!(
                result["error"]
                    .as_str()
                    .unwrap()
                    .contains("No current published decision"),
                "{change}"
            );
        }
        if matches!(change, "none" | "restored") {
            assert!(
                system.contains(locator) && system.contains(r#""state":"published""#),
                "{change}"
            );
            assert!(system.contains(&hash(&confirmed)));
            assert!(!wire.to_string().contains("staged_for_phase_review"));
            assert!(String::from_utf8_lossy(&output.stderr).contains(locator));
        } else {
            assert!(!String::from_utf8_lossy(&output.stderr).contains(locator));
            assert!(
                !system.contains(locator) && system.contains("stale_or_changed"),
                "{change}"
            );
        }
        atomic_write(&w.path(asset).unwrap(), original.as_bytes()).unwrap();
        atomic_write(&conclusion, &confirmed).unwrap();
        assert_eq!(assets().difference(&before_answers).count(), 1);
        assert_eq!(w.read(&question).unwrap(), before);
    }
    let open = &session.questions[0];
    queue.lock().unwrap().push_back(chat("",vec![call(0,"repeat-only","ask_clarification",json!({
        "question":open.question,"body":"Still pending.","decision_impact":"decision","blocking_scope":"records","affected_paths":[large]
    }))]));
    let child_path = &after
        .questions
        .iter()
        .find(|q| q.question == child)
        .unwrap()
        .path;
    let output = chat_command()
        .args(["--session", &id, "--answer", child_path, "Morning only."])
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let repeated: Session = store.load(&id).unwrap();
    assert_eq!(repeated.questions.len(), 5);
    assert_eq!(w.read(&question).unwrap(), before);
    let calls = store.calls(&id).unwrap();
    let receipt: Value =
        serde_json::from_str(calls.last().unwrap().result.as_deref().unwrap()).unwrap();
    assert_eq!(receipt["status"], "already_open");
    assert_eq!(receipt["already_open"], json!([open.path]));
    server.abort();
}

#[tokio::test]
async fn scoped_question_allows_explicit_independent_work_but_blocks_other_sessions() {
    let (_dir, w) = fixture();
    let root = "04_Requirements/REQ-SCOPED.md";
    atomic_write(&w.path(root).unwrap(),note(json!({"id":"REQ-SCOPED","type":"requirement","title":"Synthetic","language":"en","doc_status":"draft"}),"# Synthetic gap").unwrap().as_bytes()).unwrap();
    let (url,queue,_,server)=server(vec![chat("",vec![call(0,"ask-scope","ask_clarification",json!({"question":"Which rule applies?","body":"Supply the missing rule for REQ-SCOPED.","blocking_scope":"records","affected_ids":["REQ-SCOPED"]}))])]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "[preview-drafts] Inspect the synthetic source.")
        .unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingClarification);
    let question = s.questions[0].path.clone();
    let before = w.read(&question).unwrap();
    rt.continue_independent(&mut s).unwrap();
    assert!(s.questions[0].answer.is_none());
    assert_eq!(w.read(&question).unwrap(), before);
    let content=note(json!({"type":"prd","id":"PRD-FREE","title":"Independent draft","language":"en","doc_status":"draft"}),"# Supported independent draft").unwrap();
    let args = json!({"path":"04_Requirements/PRD-FREE.md","content":content,"expected_hash":null,"citations":[{"path":"00_Governance/Project.md","sha256":hash(w.read("00_Governance/Project.md").unwrap().as_bytes())}]});
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "independent", "write_draft", args)]),
        supported_review(
            "00_Governance/Project.md",
            &content,
            &w.read("00_Governance/Project.md").unwrap(),
        ),
        chat("Independent work saved; the rule remains unknown.", vec![]),
    ]);
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingDraftReview);
    let preview = s.draft_preview.as_ref().unwrap();
    assert!(preview.text.contains(&question));
    assert!(preview.text.contains("Which rule applies?"));
    let inspect = || async {
        let lines = chat_json_output(
            json_chat(&w)
                .args(["--session", &s.id])
                .output()
                .await
                .unwrap(),
            0,
            "waiting_draft_review",
        );
        lines.last().unwrap()["continuation"].clone()
    };
    assert_eq!(inspect().await["saved_drafts"], json!([]));
    let preview_id = preview.id.clone();
    rt.confirm_draft(&mut s, &preview_id).unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingClarification);
    assert!(w.path("04_Requirements/PRD-FREE.md").unwrap().exists());
    assert_eq!(w.read(&question).unwrap(), before);
    let reopen = || async {
        let lines = chat_json_output(
            json_chat(&w)
                .args(["--session", &s.id])
                .output()
                .await
                .unwrap(),
            0,
            "waiting_clarification",
        );
        lines.last().unwrap()["continuation"].clone()
    };
    let prior = rt.store.calls(&s.id).unwrap().len();
    let mixed = reopen().await;
    assert_eq!(mixed["outcome"], "waiting_for_user");
    let free = "04_Requirements/PRD-FREE.md";
    let bytes = w.read(free).unwrap();
    assert_eq!(mixed["saved_drafts"][0]["path"], free);
    assert_eq!(mixed["saved_drafts"][0]["sha256"], hash(bytes.as_bytes()));
    assert_eq!(reopen().await, mixed);
    atomic_write(
        &w.path(free).unwrap(),
        format!("{bytes}\nChanged").as_bytes(),
    )
    .unwrap();
    assert_eq!(reopen().await["saved_drafts"], json!([]));
    assert_eq!(rt.store.calls(&s.id).unwrap().len(), prior);
    atomic_write(&w.path(free).unwrap(), bytes.as_bytes()).unwrap();
    let mut other = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut other, "Review the scoped requirement.")
        .unwrap();
    let blocked = json!({"path":root,"content":note(json!({"id":"REQ-SCOPED","type":"requirement","title":"Synthetic","language":"en","doc_status":"draft"}),"# Unsupported update").unwrap(),"expected_hash":hash(w.read(root).unwrap().as_bytes()),"citations":[{"path":"00_Governance/Project.md","sha256":hash(w.read("00_Governance/Project.md").unwrap().as_bytes())}]});
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "blocked", "write_draft", blocked)]),
        chat("Blocked by the existing scoped question.", vec![]),
    ]);
    rt.run(&mut other, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(other.status, Status::WaitingClarification);
    assert_eq!(other.blocked_questions, vec![question.clone()]);
    assert!(!w.read(root).unwrap().contains("Unsupported update"));
    assert!(rt.answer(&mut other, &question, "Wrong session").is_err());
    let mut old = serde_json::to_value(&s).unwrap();
    old.as_object_mut().unwrap().remove("blocked_questions");
    let restored: Session = serde_json::from_value(old).unwrap();
    assert!(restored.blocked_questions.is_empty());
    server.abort();
}

#[tokio::test]
async fn multiple_questions_require_explicit_answers_and_stale_answers_cannot_resolve() {
    let (_dir, w) = fixture();
    let (url, queue, _, server) = server(vec![chat(
        "",
        vec![call(
            0,
            "ask-one",
            "ask_clarification",
            json!({"question":"First missing fact?","body":"Supply the first fact."}),
        )],
    )])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Inspect gaps.").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    rt.continue_independent(&mut s).unwrap();
    queue.lock().unwrap().push_back(chat(
        "",
        vec![call(
            0,
            "ask-two",
            "ask_clarification",
            json!({"question":"Second missing fact?","body":"Supply the second fact."}),
        )],
    ));
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    let first = s.questions[0].path.clone();
    let second = s.questions[1].path.clone();
    s.exclude_question(&w, &rt.store, &second).unwrap();
    rt.input(&mut s, "Review the existing materials first.")
        .unwrap();
    assert!(s.question_excluded(&second));
    assert!(s.questions.iter().all(|q| q.answer.is_none()));
    rt.answer(&mut s, &first, "Actual synthetic first answer.")
        .unwrap();
    assert!(
        s.history
            .last()
            .unwrap()
            .to_string()
            .contains("Actual synthetic first answer.")
    );
    assert!(s.questions[1].answer.is_none());
    assert!(!w.read(&second).unwrap().contains("answer_received_at"));
    let text = w.read(&first).unwrap();
    let (meta, body) = pm_agent::workspace::parse_note(&text).unwrap();
    atomic_write(
        &w.path(&first).unwrap(),
        note(meta, &format!("{body}\nNew material question."))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    queue.lock().unwrap().extend([
        chat(
            "",
            vec![call(
                0,
                "stale-resolve",
                "resolve_clarification",
                json!({"path":first,"disposition":"decision","resolution":"The old answer is enough."}),
            )],
        ),
        chat("A fresh answer is required.", vec![]),
    ]);
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingClarification);
    assert!(!s.questions[0].resolved);
    assert!(s.history.iter().any(|h| {
        h.to_string().contains("No actual user answer")
            || h.to_string().contains("Question or answer changed")
    }));
    server.abort();
}

#[tokio::test]
async fn responses_adapter_replays_reasoning_and_tool_output() {
    let response = json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"reasoning","id":"r1","encrypted_content":"opaque"},{"type":"function_call","call_id":"call1","name":"list_documents","arguments":"{}"}]}});
    let final_response = json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]}]}});
    let (url, _, requests, server) = server(vec![
        format!("data: {response}\n\n"),
        format!(
            "data: {}\n\ndata: {final_response}\n\n",
            json!({"type":"response.output_text.delta","delta":"Done"})
        ),
    ])
    .await;
    let provider =
        Provider::new(config(url, Protocol::Responses).active().unwrap().clone()).unwrap();
    let mut history = vec![json!({"role":"user","content":"List documents"})];
    let c = provider
        .complete(
            "Test",
            &history,
            &tools::specs(),
            &events().0,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    provider.append_completion(&mut history, &c);
    provider.append_tool(&mut history, &c.calls[0], "[]");
    let final_c = provider
        .complete(
            "Test",
            &history,
            &tools::specs(),
            &events().0,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(final_c.text, "Done");
    let req = requests.lock().unwrap();
    assert_eq!(req[1]["store"], false);
    assert_eq!(req[1]["input"][1]["encrypted_content"], "opaque");
    assert_eq!(req[1]["input"][3]["call_id"], "call1");
    server.abort();
}

#[tokio::test]
async fn legacy_session_applies_reasoning_effort_and_preserves_native_responses_history() {
    let (_dir, w) = fixture();
    let response = format!(
        "data: {}\n\n",
        json!({
            "type":"response.completed","response":{
                "status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Continued"}]}]
            }
        })
    );
    let (url, _, requests, server) = server(vec![response]).await;
    let mut cfg = config(url, Protocol::Responses);
    cfg.providers.get_mut("fixture").unwrap().timeout_seconds = 120;
    let mut saved = serde_json::to_value(Session::new(&cfg, "workflow").unwrap()).unwrap();
    saved.as_object_mut().unwrap().remove("provider_identity");
    saved
        .as_object_mut()
        .unwrap()
        .remove("provider_destination");
    saved["history"] = json!([
        {"role":"user","content":"Earlier input"},
        {"type":"reasoning","encrypted_content":"same provider opaque"}
    ]);
    let mut session: Session = serde_json::from_value(saved).unwrap();
    let original = session.id.clone();
    let profile = cfg.providers.get_mut("fixture").unwrap();
    profile.timeout_seconds = 600;
    profile.reasoning_effort = Some("high".into());
    let rt = Runtime::open(w, cfg).await.unwrap();
    rt.input(&mut session, "Continue with more reasoning effort")
        .unwrap();
    rt.run(&mut session, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(session.status, Status::Completed, "{:?}", session.error);
    assert_eq!(session.id, original);
    let requests = requests.lock().unwrap();
    assert_eq!(
        requests[0]["input"][1]["encrypted_content"],
        "same provider opaque"
    );
    assert_eq!(requests[0]["reasoning"], json!({"effort":"high"}));
    server.abort();
}

#[tokio::test]
async fn cli_uses_current_reasoning_effort_for_new_and_resumed_sessions() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let response = match protocol {
            Protocol::ChatCompletions => chat("Done", vec![]),
            Protocol::Responses => format!(
                "data: {}\n\n",
                json!({"type":"response.completed","response":{
                    "status":"completed","output":[{"type":"message","role":"assistant",
                    "content":[{"type":"output_text","text":"Done"}]}]
                }})
            ),
        };
        let (url, _, requests, server) = server(vec![response.clone(), response]).await;
        let mut cfg = config(url, protocol.clone());
        let path = w.path(".pm-agent/config.toml").unwrap();
        atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
        let first = chat_json_output(
            json_chat(&w).arg("Original input").output().await.unwrap(),
            0,
            "completed",
        );
        let id = first[0]["session_id"].as_str().unwrap();

        cfg.providers.get_mut("fixture").unwrap().reasoning_effort = Some("high".into());
        atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
        let resumed = chat_json_output(
            json_chat(&w)
                .args(["--session", id, "Follow-up input"])
                .output()
                .await
                .unwrap(),
            0,
            "completed",
        );
        assert_eq!(resumed[0]["session_id"], id);

        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].get("reasoning").is_none());
        assert!(requests[0].get("reasoning_effort").is_none());
        match protocol {
            Protocol::Responses => assert_eq!(requests[1]["reasoning"], json!({"effort":"high"})),
            Protocol::ChatCompletions => assert_eq!(requests[1]["reasoning_effort"], "high"),
        }
        server.abort();
    }
}

#[tokio::test]
async fn switching_endpoint_requires_consent_and_keeps_reused_wire_ids_distinct() {
    fn responses(items: Value) -> String {
        format!(
            "data: {}\n\n",
            json!({
                "type":"response.completed","response":{"status":"completed","output":items}
            })
        )
    }
    let (_dir, w) = fixture();
    let path = "00_Governance/Project.md";
    let completion = responses(
        json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"First provider text"}]}]),
    );
    let (first_url, _, first_requests, first_server) = server(vec![
        responses(json!([
            {"type":"reasoning","encrypted_content":"first provider opaque"},
            {"type":"function_call","call_id":"call_0","name":"list_documents","arguments":"{}"}
        ])),
        completion.clone(),
        completion,
    ])
    .await;
    let first_config = config(first_url.clone(), Protocol::Responses);
    let first = Runtime::open(w.clone(), first_config.clone())
        .await
        .unwrap();
    let mut session = Session::new(&first_config, "workflow").unwrap();
    let image = pm_agent::chat_images::Image::from_rgba(1, 1, &[255; 4]).unwrap();
    first
        .input_with_images(&mut session, "Original user text", &[image])
        .unwrap();
    first
        .run(&mut session, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(session.status, Status::Completed, "{:?}", session.error);
    let original = session.history.clone();

    let (second_url, _, second_requests, second_server) = server(vec![
        chat(
            "Second provider tool",
            vec![call(0, "call_0", "read_document", json!({"path":path}))],
        ),
        chat("Second provider text", vec![]),
    ])
    .await;
    let second_config = config(second_url.clone(), Protocol::ChatCompletions);
    let second = Runtime::open(w.clone(), second_config.clone())
        .await
        .unwrap();
    let (tx, mut rx) = events();
    let rejected = second
        .input(&mut session, "Do not save or send this")
        .unwrap_err();
    let transfer = rejected
        .downcast_ref::<runtime::ProviderTransfer>()
        .unwrap();
    assert_eq!(transfer.previous.as_deref(), Some(first_url.as_str()));
    assert_eq!(transfer.destination, second_url);
    assert_eq!(&session.history, &original);
    assert!(
        second
            .run(&mut session, None, &tx, &CancellationToken::new())
            .await
            .is_err()
    );
    assert!(second_requests.lock().unwrap().is_empty());
    assert!(
        session
            .confirm_provider_transfer(&second_config, &first_url)
            .is_err()
    );
    session
        .confirm_provider_transfer(&second_config, &second_url)
        .unwrap();
    let unexpected = config("http://127.0.0.1:9/v1".into(), Protocol::ChatCompletions);
    assert!(session.check_provider_transfer(&unexpected).is_err());
    second
        .input(&mut session, "Continue on a different provider")
        .unwrap();
    second
        .run(&mut session, None, &tx, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(session.status, Status::Completed, "{:?}", session.error);
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|event|
        matches!(event, Event::Notice(text) if text.contains("Continuing saved conversation"))));
    {
        let requests = second_requests.lock().unwrap();
        let carried = requests[0]["messages"].as_array().unwrap();
        let imported = carried
            .iter()
            .find_map(|item| item["tool_calls"][0]["id"].as_str())
            .unwrap();
        assert_ne!(imported, "call_0");
        assert!(carried.iter().any(|item| item["tool_call_id"] == imported));
        assert!(
            carried
                .iter()
                .any(|item| item["content"] == "First provider text")
        );
        assert!(requests[0].to_string().contains("data:image/png;base64,"));
        assert!(!requests[0].to_string().contains("first provider opaque"));
        let followup = requests[1]["messages"].as_array().unwrap();
        assert!(
            followup
                .iter()
                .any(|item| item["tool_calls"][0]["id"] == imported)
        );
        let fresh = followup
            .iter()
            .find(|item| item["tool_call_id"] == "call_0")
            .unwrap();
        let result: Value = serde_json::from_str(fresh["content"].as_str().unwrap()).unwrap();
        assert_eq!(result["path"], path);
    }
    assert_eq!(&session.history[..original.len()], original);
    let calls = second.store.calls(&session.id).unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        (&calls[0].name[..], &calls[1].name[..]),
        ("list_documents", "read_document")
    );
    assert_ne!(calls[0].call_id, calls[1].call_id);

    let mut reopened: Session = first.store.load(&session.id).unwrap();
    assert!(reopened.check_provider_transfer(&second_config).is_ok());
    assert!(reopened.check_provider_transfer(&first_config).is_err());
    reopened
        .confirm_provider_transfer(&first_config, &first_url)
        .unwrap();
    first
        .input(&mut reopened, "Return to the first provider")
        .unwrap();
    first
        .run(&mut reopened, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(reopened.status, Status::Completed, "{:?}", reopened.error);
    {
        let requests = first_requests.lock().unwrap();
        let carried = requests[2]["input"].as_array().unwrap();
        let imported = carried
            .iter()
            .find(|item| item["type"] == "function_call" && item["name"] == "read_document")
            .unwrap();
        assert!(
            carried
                .iter()
                .any(|item| item["type"] == "function_call_output"
                    && item["call_id"] == imported["call_id"])
        );
        assert!(
            carried
                .iter()
                .any(|item| item["content"] == "Second provider text")
        );
    }
    assert_eq!(first.store.calls(&session.id).unwrap().len(), 2);
    first_server.abort();
    second_server.abort();
}

#[tokio::test]
async fn cli_requires_the_exact_provider_endpoint_before_transferring_a_saved_session() {
    let (_dir, w) = fixture();
    let (url, _, requests, server) = server(vec![chat("Resumed", vec![])]).await;
    let old_url = "http://127.0.0.1:9/v1";
    let old = config(old_url.into(), Protocol::ChatCompletions);
    let current = config(url.clone(), Protocol::ChatCompletions);
    let runtime = Runtime::open(w.clone(), old.clone()).await.unwrap();
    let mut session = Session::new(&old, "workflow").unwrap();
    runtime
        .input(&mut session, "Saved private fixture context")
        .unwrap();
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&current).unwrap().as_bytes(),
    )
    .unwrap();
    for extra in [vec![], vec!["--confirm-provider", old_url]] {
        let rejected = json_chat(&w)
            .args(["--session", &session.id])
            .args(extra)
            .arg("Next input")
            .output()
            .await
            .unwrap();
        assert_eq!(rejected.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&rejected.stdout).contains(&url));
        assert!(requests.lock().unwrap().is_empty());
        let saved: Session = runtime.store.load(&session.id).unwrap();
        assert_eq!(saved.history, session.history);
    }
    chat_json_output(
        json_chat(&w)
            .args(["--session", &session.id, "--confirm-provider", &url])
            .arg("Next input")
            .output()
            .await
            .unwrap(),
        0,
        "completed",
    );
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .to_string()
            .contains("Saved private fixture context")
    );
    server.abort();
}

#[tokio::test]
async fn cli_reconciliation_after_discard_closes_the_queue_without_resuming() {
    let (_dir, w) = fixture();
    let (url, _, requests, server) = server(vec![chat("Replanned after continue.", vec![])]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    let runtime = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut saved = session_contract::seed_interrupted_with_queued_validation(
        &runtime.store,
        &runtime::fingerprint(&cfg).unwrap(),
    );
    let report = w.path("90_Agent/Reports/Quality-Report.md").unwrap();
    let initial_report = std::fs::read(&report).ok();
    saved.status = Status::Running;
    runtime
        .run(&mut saved, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(saved.status, Status::NeedsReconciliation);
    assert!(!saved.skill_history.is_empty());

    chat_json_output(
        json_chat(&w)
            .args(["--session", &saved.id, "--discard-pending"])
            .output()
            .await
            .unwrap(),
        2,
        "needs_reconciliation",
    );
    let paused: Session = runtime.store.load(&saved.id).unwrap();
    assert_eq!(
        paused.discard_after_reconcile.as_deref(),
        Some("interrupted")
    );
    assert_eq!(paused.pending.len(), 2);
    let observation = "Checked the synthetic file; the interrupted tool did not change it.";
    chat_json_output(
        json_chat(&w)
            .args(["--session", &saved.id, "--reconcile", observation])
            .output()
            .await
            .unwrap(),
        0,
        "cancelled",
    );

    let mut closed: Session = runtime.store.load(&saved.id).unwrap();
    assert!(closed.pending.is_empty());
    assert!(closed.discard_after_reconcile.is_none());
    let calls = runtime.store.calls(&saved.id).unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].status, "reconciled");
    let recorded: Value = serde_json::from_str(calls[0].result.as_deref().unwrap()).unwrap();
    assert_eq!(recorded["observed_result"], observation);
    assert_eq!(std::fs::read(&report).ok(), initial_report);
    assert!(requests.lock().unwrap().is_empty());

    closed.request_continue();
    runtime
        .run(&mut closed, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(closed.status, Status::Completed, "{:?}", closed.error);
    assert_eq!(std::fs::read(&report).ok(), initial_report);
    assert!(
        runtime
            .store
            .call_result(&closed.id, "queued-validation")
            .unwrap()
            .is_none()
    );
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let messages = requests[0]["messages"].as_array().unwrap();
    assert!(messages.iter().any(|message| {
        message["tool_call_id"] == "queued-validation"
            && message["content"]
                .as_str()
                .unwrap()
                .contains("discarded_before_dispatch")
    }));
    server.abort();
}

#[tokio::test]
async fn interrupted_operation_is_not_replayed_on_resume() {
    let (_dir, w) = fixture();
    let (url, _, requests, server) = server(vec![]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    let runtime = Runtime::open(w, cfg.clone()).await.unwrap();
    let mut s =
        session_contract::seed_interrupted(&runtime.store, &runtime::fingerprint(&cfg).unwrap());
    runtime
        .run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::NeedsReconciliation);
    assert!(requests.lock().unwrap().is_empty());
    let mut s: Session = runtime.store.load(&s.id).unwrap();
    s.request_continue();
    assert!(
        runtime
            .run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .is_err()
    );
    assert_eq!(s.status, Status::NeedsReconciliation);
    session_contract::assert_awaiting_reconciliation(&runtime.workspace, &runtime.store);
    assert!(requests.lock().unwrap().is_empty());
    runtime
        .reconcile(
            &mut s,
            "Checked Settings.md locally; the language was unchanged.",
        )
        .unwrap();
    assert!(s.pending.is_empty());
    assert_eq!(s.status, Status::Ready);
    server.abort();
}

#[tokio::test]
async fn approval_denial_does_not_execute_the_tool() {
    let (_dir, w) = fixture();
    let (url, _, requests, server) = server(vec![chat(
        "",
        vec![call(
            0,
            "settings",
            "pm",
            json!({"command":"settings","args":["--document-language","zh-TW"]}),
        )],
    )])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let runtime = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "workflow").unwrap();
    runtime.input(&mut s, "Review language settings.").unwrap();
    runtime
        .run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingApproval);
    runtime.decision(&mut s, false).unwrap();
    assert_eq!(s.status, Status::Cancelled);
    assert!(s.pending.is_empty());
    assert_eq!(requests.lock().unwrap().len(), 1);
    assert_eq!(w.language().unwrap(), "en");
    server.abort();
}

async fn assert_mcp_tool_selection(config: McpConfig) {
    let base = toml::to_string(&config).unwrap();
    assert!(!base.contains("allowed_tools"));
    for (setting, expected) in [
        ("", vec!["echo", "hidden"]),
        ("allowed_tools = []\n", vec![]),
        ("allowed_tools = ['echo']\n", vec!["echo"]),
        ("allowed_tools = ['*']\n", vec![]),
        ("allowed_tools = ['missing']\n", vec![]),
    ] {
        let config = toml::from_str(&format!("{base}{setting}")).unwrap();
        let client = Mcp::connect(&BTreeMap::from([("fixture".into(), config)]))
            .await
            .unwrap();
        assert_eq!(
            client
                .specs()
                .iter()
                .map(|t| t.name.clone())
                .collect::<Vec<_>>(),
            expected
                .iter()
                .map(|name| format!("mcp_fixture_{name}"))
                .collect::<Vec<_>>(),
            "Tool selection for {setting:?}"
        );
        for name in ["echo", "hidden", "missing"] {
            let result = client
                .call(&format!("mcp_fixture_{name}"), json!({"text":"fixture"}))
                .await;
            if expected.contains(&name) {
                assert_eq!(result.unwrap()["content"][0]["text"], "fixture");
            } else {
                assert!(result.is_err(), "Unexpected route for {name}, {setting:?}");
            }
        }
    }
}

#[tokio::test]
async fn mcp_stdio_tool_selection_and_calls() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mcp_fixture.py");
    assert_mcp_tool_selection(McpConfig::Stdio {
        command: std::env::var("PM_TEST_PYTHON").unwrap_or("python3".into()),
        args: vec![script.to_string_lossy().into()],
        env_names: vec![],
        allowed_tools: None,
    })
    .await;
}

#[tokio::test]
async fn explicit_answer_adopts_manual_question_and_unresolved_questions_gate_mcp() {
    let (_dir, w) = fixture();
    let path = "07_Decisions/Manual/QUESTION-MANUAL.md";
    atomic_write(&w.path(path).unwrap(),note(json!({"id":"QUESTION-MANUAL","type":"question","title":"Synthetic manual question","language":"en","workflow_status":"open","clarification_schema":"clarification-v1","blocking_scope":"project","affected_ids":[],"affected_paths":[]}),"# Supply the missing source").unwrap().as_bytes()).unwrap();
    let (url, queue, _, server) = server(vec![
        chat(
            "",
            vec![call(
                0,
                "blocked-mcp",
                "mcp_fixture_echo",
                json!({"text":"Do not execute"}),
            )],
        ),
        chat("The project question remains open.", vec![]),
    ])
    .await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    cfg.mcp.insert(
        "fixture".into(),
        McpConfig::Stdio {
            command: std::env::var("PM_TEST_PYTHON").unwrap_or("python3".into()),
            args: vec![
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/mcp_fixture.py")
                    .to_string_lossy()
                    .into(),
            ],
            env_names: vec![],
            allowed_tools: Some(vec!["echo".into()]),
        },
    );
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Inspect the synthetic project.").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingClarification);
    assert!(
        rt.store
            .call_result(&s.id, "blocked-mcp")
            .unwrap()
            .is_none()
    );
    rt.answer(
        &mut s,
        "QUESTION-MANUAL",
        "Actual source supplied by the fixture user.",
    )
    .unwrap();
    assert_eq!(s.questions[0].path, path);
    assert_eq!(
        pm_agent::records::read(&w, path).unwrap().metadata["session_id"],
        s.id
    );
    queue.lock().unwrap().extend([
        chat(
            "",
            vec![call(
                0,
                "manual-resolve",
                "resolve_clarification",
                json!({"path":path,"disposition":"decision","resolution":"The user supplied the requested fixture source."}),
            )],
        ),
        chat("Recorded response resolves this question.", vec![]),
    ]);
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert!(!s.questions[0].resolved);
    confirm_phase(&w, &rt.store, &mut s);
    assert!(s.questions[0].resolved);
    assert!(s.blocked_questions.is_empty());
    server.abort();
}

async fn mcp_http_server() -> (String, Arc<Mutex<Vec<Value>>>, tokio::task::JoinHandle<()>) {
    async fn handler(
        State(calls): State<Arc<Mutex<Vec<Value>>>>,
        Json(message): Json<Value>,
    ) -> axum::response::Response {
        if message.get("id").is_none() {
            return StatusCode::ACCEPTED.into_response();
        }
        let result = match message["method"].as_str().unwrap() {
            "initialize" => {
                json!({"protocolVersion":message["params"]["protocolVersion"],"capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}})
            }
            "tools/list" => {
                json!({"tools":[
                    {"name":"echo","inputSchema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}},
                    {"name":"hidden","inputSchema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}}
                ]})
            }
            "tools/call" => {
                calls.lock().unwrap().push(message["params"].clone());
                json!({"content":[{"type":"text","text":message["params"]["arguments"]["text"]}]})
            }
            _ => json!({}),
        };
        Json(json!({"jsonrpc":"2.0","id":message["id"],"result":result})).into_response()
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let calls = Arc::new(Mutex::new(vec![]));
    let app = Router::new()
        .route("/mcp", post(handler))
        .with_state(calls.clone());
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (url, calls, task)
}

#[tokio::test]
async fn mcp_streamable_http_tool_selection_and_calls() {
    let (url, calls, task) = mcp_http_server().await;
    assert_mcp_tool_selection(McpConfig::Http {
        url,
        bearer_token_env: None,
        allowed_tools: None,
    })
    .await;
    assert_eq!(calls.lock().unwrap().len(), 3);
    task.abort();
}

#[tokio::test]
async fn mcp_without_allowlist_still_requires_an_exact_call_decision() {
    for approve in [false, true] {
        let (_dir, w) = fixture();
        let (mcp_url, calls, mcp_server) = mcp_http_server().await;
        let args = json!({"text":"Synthetic approval check"});
        let (url, _, requests, model_server) = server(vec![
            chat(
                "",
                vec![call(0, "mcp-decision", "mcp_fixture_hidden", args.clone())],
            ),
            chat("The operator decision was handled.", vec![]),
        ])
        .await;
        let mut cfg = config(url, Protocol::ChatCompletions);
        cfg.mcp.insert(
            "fixture".into(),
            McpConfig::Http {
                url: mcp_url,
                bearer_token_env: None,
                allowed_tools: None,
            },
        );
        let rt = Runtime::open(w, cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "workflow").unwrap();
        rt.input(&mut s, "Use the synthetic MCP echo tool.")
            .unwrap();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(s.status, Status::WaitingApproval, "{:?}", s.error);
        assert_eq!(s.pending[0].id, "mcp-decision");
        assert_eq!(s.pending[0].name, "mcp_fixture_hidden");
        assert_eq!(
            serde_json::from_str::<Value>(&s.pending[0].arguments).unwrap(),
            args
        );
        assert!(calls.lock().unwrap().is_empty());
        assert!(
            rt.store
                .call_result(&s.id, s.pending[0].local_id())
                .unwrap()
                .is_none()
        );
        let exposed: Vec<_> = requests.lock().unwrap()[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .filter(|n| n.starts_with("mcp_"))
            .map(str::to_owned)
            .collect();
        assert_eq!(exposed, ["mcp_fixture_echo", "mcp_fixture_hidden"]);
        let approved = s.pending[0].local_id().to_owned();
        rt.decision(&mut s, approve).unwrap();
        if approve {
            rt.run(
                &mut s,
                Some(approved),
                &events().0,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        }
        assert_eq!(
            s.status,
            if approve {
                Status::Completed
            } else {
                Status::Cancelled
            },
            "{:?}",
            s.error
        );
        if approve {
            let calls = calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0]["name"], "hidden");
            assert_eq!(calls[0]["arguments"], args);
        } else {
            assert!(calls.lock().unwrap().is_empty());
            assert!(s.pending.is_empty());
            assert_eq!(requests.lock().unwrap().len(), 1);
        }
        model_server.abort();
        mcp_server.abort();
    }
}

#[test]
fn invalid_tool_arguments_and_remote_schema_references_are_rejected() {
    let spec = tools::specs()
        .into_iter()
        .find(|t| t.name == "read_document")
        .unwrap();
    assert!(tools::validate_arguments(&spec.parameters, &json!({"path":42})).is_err());
    assert!(
        tools::validate_arguments(&spec.parameters, &json!({"path":"x","extra":"injection"}))
            .is_err()
    );
    assert!(
        tools::validate_arguments(
            &json!({"$ref":"https://untrusted.example/schema"}),
            &json!({})
        )
        .is_err()
    );
}

#[tokio::test]
async fn bundled_pm_tools_preserve_unknown_planning_inputs() {
    let (_dir, w) = fixture();
    let result = tools::run_pm(&w, "plan", &[]).await.unwrap();
    assert_eq!(result["successful"], false);
    let report = w.read("06_Delivery/Plan-Report.md").unwrap();
    assert!(report.contains("blocked"));
    assert!(!report.contains("Scheduled remaining effort"));
    let status = tools::run_pm(&w, "status", &[]).await.unwrap();
    assert_eq!(status["successful"], true);
}

#[tokio::test]
async fn provider_http_errors_are_not_retried_or_logged_with_sensitive_bodies() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move || {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    "sensitive-gateway-debug-value",
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let provider = Provider::new(
        config(url, Protocol::ChatCompletions)
            .active()
            .unwrap()
            .clone(),
    )
    .unwrap();
    let error = provider
        .complete("Test", &[], &[], &events().0, &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("429"));
    assert!(!error.to_string().contains("sensitive-gateway"));
    assert_eq!(observed.load(Ordering::SeqCst), 1);
    task.abort();
}

#[tokio::test]
async fn cancellation_interrupts_a_pending_network_request() {
    let started = Arc::new(tokio::sync::Notify::new());
    let notification = started.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move || {
            let started = started.clone();
            async move {
                started.notify_one();
                std::future::pending::<()>().await;
                "unreachable"
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let provider = Provider::new(
        config(url, Protocol::ChatCompletions)
            .active()
            .unwrap()
            .clone(),
    )
    .unwrap();
    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    tokio::spawn(async move {
        notification.notified().await;
        signal.cancel();
    });
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        provider.complete("Test", &[], &[], &events().0, &cancel),
    )
    .await
    .unwrap();
    assert!(result.unwrap_err().to_string().contains("Cancelled"));
    task.abort();
}

#[tokio::test]
async fn rust_tools_capture_repository_and_openwiki_evidence() {
    let (_dir, w) = fixture();
    let _repo = capture_handler_evidence(&w).await;
}

async fn capture_handler_evidence(w: &Workspace) -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join("src")).unwrap();
    std::fs::create_dir(repo.path().join("openwiki")).unwrap();
    std::fs::write(
        repo.path().join("src/handler.rs"),
        "pub fn process() -> bool { true }\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join("openwiki/index.md"),
        "# Fixture wiki\n\nThe handler returns true.\n",
    )
    .unwrap();
    let args = vec![
        "--id".into(),
        "fixture-service".into(),
        "--path".into(),
        repo.path().to_string_lossy().into(),
        "--wiki".into(),
        "openwiki".into(),
        "--code-root".into(),
        "src".into(),
    ];
    assert_eq!(
        tools::run_pm(w, "repo-add", &args).await.unwrap()["successful"],
        true
    );
    assert_eq!(
        tools::run_pm(w, "sync", &["--repo".into(), "fixture-service".into()])
            .await
            .unwrap()["successful"],
        true
    );
    let args = [
        "--id",
        "EVD-TEST",
        "--claim",
        "Static code returns true",
        "--repo",
        "fixture-service",
        "--path",
        "src/handler.rs",
        "--start",
        "1",
        "--end",
        "1",
    ]
    .map(String::from);
    let result = tools::run_pm(w, "evidence", &args).await.unwrap();
    assert_eq!(result["successful"], true, "{result}");
    let evidence = w.read("01_Sources/Evidence/EVD-TEST.md").unwrap();
    assert!(evidence.contains("handler.rs"));
    assert!(evidence.contains("sha256"));
    assert_eq!(
        std::fs::read_to_string(repo.path().join("src/handler.rs")).unwrap(),
        "pub fn process() -> bool { true }\n"
    );
    repo
}

#[tokio::test]
async fn captured_user_answer_enters_grounding_packet_after_actual_resolution() {
    use pm_agent::grounding::Packet;
    let (_dir, w) = fixture();
    let mut args = grounding_args(&w, "The measured status baseline is 25%.");
    let (url, queue, requests, task) = server(vec![
        chat("", vec![call(0, "draft", "write_draft", args.clone())]),
        rejected_review(2),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Create the draft.").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingClarification);
    let question = s.questions[0].path.clone();
    rt.answer(
        &mut s,
        &question,
        "Synthetic answer: a supplied measurement establishes a 25% baseline.",
    )
    .unwrap();
    queue.lock().unwrap().extend([
        chat("",vec![call(0,"resolve","resolve_clarification",json!({"path":question,"disposition":"decision","resolution":"The supplied measurement establishes a 25% baseline."}))]),
        chat("The answer was recorded.",vec![]),
    ]);
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert!(!s.questions[0].resolved);
    confirm_phase(&w, &rt.store, &mut s);
    assert!(s.questions[0].resolved);
    assert!(
        requests.lock().unwrap().last().unwrap()["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains(r#""state":"unpublished""#)
    );
    let cfg_path = w.path(".pm-agent/resume.toml").unwrap();
    atomic_write(&cfg_path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
    queue.lock().unwrap().push_back(chat(
        "Historical model claim: still staged, use /finish-grilling.",
        vec![],
    ));
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .arg("--config")
        .arg(&cfg_path)
        .args(["chat", "--session", &s.id])
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let locator = pm_agent::records::read(&w, &question).unwrap().metadata["resolution"]
        .as_str()
        .unwrap()
        .to_owned();
    let wire = requests.lock().unwrap().last().unwrap().clone();
    assert!(
        wire["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains(&locator)
    );
    assert!(!wire.to_string().contains("staged_for_phase_review"));
    assert!(wire.to_string().contains("current_receipt"));
    assert!(String::from_utf8_lossy(&output.stderr).contains(&locator));
    let resumed: Session = rt.store.load(&s.id).unwrap();
    assert!(
        serde_json::to_string(&resumed.history)
            .unwrap()
            .contains("staged_for_phase_review")
    );
    assert!(resumed.last_output.contains("Historical model claim"));
    assert_eq!(resumed.questions.len(), 1);
    assert!(resumed.questions[0].resolved);
    args["citations"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":question,"sha256":hash(w.read(&question).unwrap().as_bytes())}));
    let packet = Packet::prepare(&w, &args).unwrap();
    assert_eq!(packet.sources.len(), 3);
    let answer = packet
        .sources
        .iter()
        .find(|x| x.path.starts_with("01_Sources/Assets/CLARIFICATION-"))
        .unwrap();
    assert!(answer.path.ends_with(".md"));
    assert!(
        answer
            .content
            .contains("supplied measurement establishes a 25% baseline")
    );
    let system = wire["messages"][0]["content"].as_str().unwrap();
    let (_, rows) = system
        .rsplit_once("Other states are not evidence of an answer. ")
        .unwrap();
    let rows: Value = serde_json::from_str(rows).unwrap();
    let row = &rows[0];
    assert_eq!(row["answer_path"], answer.path);
    assert_eq!(row["answer_sha256"], answer.sha256);
    assert_eq!(row["question"], question);
    assert_eq!(
        row["question_sha256"],
        hash(w.read(&question).unwrap().as_bytes())
    );
    assert_eq!(row["resolution"], locator);
    assert_eq!(row["section"], row["question_id"]);
    assert_eq!(
        row["question_id"],
        Path::new(&question).file_stem().unwrap().to_str().unwrap()
    );
    let read = json!({"path":row["answer_path"],"expected_sha256":row["answer_sha256"],"section":row["section"]});
    let mut wrong = read.clone();
    wrong["expected_sha256"] = json!("0".repeat(64));
    let mut brd = args.clone();
    brd["path"] = json!("04_Requirements/BRD-BASELINE.md");
    let decision = "The supplied measurement establishes a 25% baseline.";
    brd["content"]=json!(note(json!({"id":"BRD-BASELINE","title":"Measurement","type":"brd","language":w.language().unwrap(),"doc_status":"draft"}),&format!("# Measurement\n\n{decision}")).unwrap());
    let expected = Packet::prepare(&w, &brd).unwrap();
    let review = json!({"decision":"supported","checked_sources":expected.sources.iter().map(|s|&s.path).collect::<Vec<_>>(),
        "assessments":[{"unit_id":1,"classification":"structural","rationale":"Heading.","evidence":[]},{"unit_id":2,"classification":"supported","rationale":"Confirmed decision section.","evidence":[{"path":answer.path,"line":fixture_line(&answer.content,decision)}]}],
        "findings":[],"question":"","body":""});
    // Hold the original citation fixed. Only one isolated defect may spend
    // a repair request. A marker alone is never decision evidence.
    let original = "01_Sources/Assets/measurement.txt";
    atomic_write(&w.path(original).unwrap(), decision.as_bytes()).unwrap();
    let mut probe = brd.clone();
    probe["citations"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":original,"sha256":hash(decision.as_bytes())}));
    let line = fixture_line(&answer.content, decision);
    for (extra, lo, hi, attempts) in [
        (false, line - 1, line + 1, 2), // citation defect alone
        (true, line - 1, line + 1, 1),  // same defect plus an extra key
        (true, line - 1, line - 1, 1),  // marker alone alongside a good original
        (true, line, line, 2),          // exact body, only an extra key
    ] {
        let mut mixed = review.clone();
        mixed["checked_sources"]
            .as_array_mut()
            .unwrap()
            .push(json!(original));
        mixed["assessments"][1]["evidence"] = json!([
            {"path":original,"line":1},
            {"path":answer.path,"start_line":lo,"end_line":hi}
        ]);
        if extra {
            mixed["assessments"][1]["extra"] = json!(true);
        }
        let start = requests.lock().unwrap().len();
        queue.lock().unwrap().extend([
            chat("", vec![call(0, "probe", "write_draft", probe.clone())]),
            chat("", vec![call(0, "mixed", "submit_grounding_review", mixed)]),
            chat("Invalid second result", vec![]),
        ]);
        let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg_path)
            .args(["chat", "--session", &s.id])
            .output()
            .await
            .unwrap();
        assert!(!out.status.success());
        let failed: Session = rt.store.load(&s.id).unwrap();
        assert_eq!(
            requests.lock().unwrap().len() - start,
            1 + attempts,
            "extra={extra} locator={lo}..{hi}: {:?}",
            failed.error
        );
        assert!(!w.path(&expected.path).unwrap().exists());
        queue.lock().unwrap().clear();
        rt.save(&resumed).unwrap();
    }
    let start = requests.lock().unwrap().len();
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "wrong", "read_document", wrong)]),
        chat("", vec![call(0, "exact", "read_document", read)]),
        chat("", vec![call(0, "brd", "write_draft", brd)]),
        chat(
            "",
            vec![call(0, "review-brd", "submit_grounding_review", review)],
        ),
        chat("Stored.", vec![]),
    ]);
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .arg("--config")
        .arg(&cfg_path)
        .args(["chat", "--json", "--session", &s.id])
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let last: Value = serde_json::from_str(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(last["clarification_receipts"], rows);
    let calls = requests.lock().unwrap().clone();
    assert!(calls[start].to_string().contains("Historical model claim"));
    assert!(
        calls[start + 1]
            .to_string()
            .contains("No current published decision")
    );
    let exact: Value = serde_json::from_str(
        calls[start + 2]["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["content"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(exact["content"], decision);
    assert_eq!(w.read(&expected.path).unwrap(), expected.candidate);
    assert_eq!(w.read(&answer.path).unwrap(), answer.content);
    let end: Session = rt.store.load(&s.id).unwrap();
    assert_eq!(end.questions.len(), 1);
    assert!(end.questions[0].resolved);
    assert_eq!(
        end.draft_reviews.last().unwrap().packet_sha256,
        expected.fingerprint().unwrap()
    );
    atomic_write(&w.path(&answer.path).unwrap(), b"Tampered answer").unwrap();
    assert!(Packet::prepare(&w, &args).is_err());
    task.abort();
}
#[tokio::test]
async fn responses_protocol_executes_the_same_grounding_gate() {
    for strict in [true, false] {
        let (_dir, w) = fixture();
        let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
        let response = response_items;
        let (url,_,requests,task)=server(vec![
        response(json!([{"type":"function_call","call_id":"draft","name":"write_draft","arguments":args.to_string()}])),
        response(json!([{"type":"function_call","call_id":"review","name":"submit_grounding_review","arguments":review_wire(json!({"decision":"supported","checked_sources":["01_Sources/Assets/grounding.txt"],"assessments":assessment_values(args["content"].as_str().unwrap(), "01_Sources/Assets/grounding.txt", &w.read("01_Sources/Assets/grounding.txt").unwrap()),"findings":[],"question":"","body":""})).to_string()}])),
        response(json!([response_message("")])),
        response(json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Saved draft."}]}])),
    ]).await;
        let mut cfg = config(url, Protocol::Responses);
        if !strict {
            cfg.providers
                .get_mut(&cfg.provider)
                .unwrap()
                .strict_grounding_review = false;
        }
        let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "prd").unwrap();
        rt.input(&mut s, "Create draft.").unwrap();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(s.status, Status::Failed);
        assert!(s.error.as_deref().unwrap().contains("No output"));
        let saved = w.read("04_Requirements/PRD-GROUND.md").unwrap();
        assert_eq!(requests.lock().unwrap().len(), 3);
        let mut s: Session = rt.store.load(&s.id).unwrap();
        s.request_continue();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(w.read("04_Requirements/PRD-GROUND.md").unwrap(), saved);
        assert_eq!(rt.store.calls(&s.id).unwrap().len(), 1);
        assert_eq!(s.last_output, "Saved draft.");
        assert_eq!(s.status, Status::Completed, "{:?}", s.error);
        assert!(w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
        let req = requests.lock().unwrap();
        assert_eq!(req[1]["tools"][0]["name"], "submit_grounding_review");
        assert_eq!(req[1]["tools"][0]["strict"], strict);
        assert!(
            req[0]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["strict"] == false)
        );
        let observation = serde_json::to_value(&s.draft_reviews[0]).unwrap();
        if strict {
            assert_eq!(observation["wire_format"], "responses_strict_v1");
            check_strict_schema(&req[1]["tools"][0]["parameters"]);
        } else {
            assert!(observation.get("wire_format").is_none());
            assert_eq!(
                req[1]["tools"][0]["parameters"],
                s.draft_reviews[0].packet.spec().parameters
            );
        }
        assert_eq!(req[1]["input"].as_array().unwrap().len(), 1);
        assert_eq!(s.draft_reviews.len(), 1);
        task.abort();
    }
}
fn assessment_values(content: &str, path: &str, source: &str) -> Value {
    // Scripted judgments test the protocol contract, never semantic accuracy.
    json!(pm_agent::grounding::review_units(content).unwrap().iter().map(|unit| {
        if unit.text.starts_with('#') {
            json!({"unit_id":unit.id,"classification":"structural","rationale":"Document heading.","evidence":[]})
        } else {
            json!({"unit_id":unit.id,"classification":"supported","rationale":"Synthetic protocol judgment.","evidence":[{"path":path,"start_line":1,"end_line":source.lines().count()}]})
        }
    }).collect::<Vec<_>>())
}
fn supported_review(path: &str, content: &str, source: &str) -> String {
    chat(
        "",
        vec![call(
            0,
            "review",
            "submit_grounding_review",
            json!({"decision":"supported","checked_sources":[path],"assessments":assessment_values(content,path,source),"findings":[],"question":"","body":""}),
        )],
    )
}

#[test]
fn grounding_requires_all_source_paths_even_when_content_is_identical() {
    use pm_agent::{
        grounding,
        provider::{Call, Completion},
    };
    let (_dir, w) = fixture();
    let mut args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let source = "01_Sources/Assets/grounding.txt";
    let alias = "01_Sources/Assets/copy.txt";
    atomic_write(&w.path(alias).unwrap(), w.read(source).unwrap().as_bytes()).unwrap();
    args["citations"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":alias,"sha256":hash(w.read(alias).unwrap().as_bytes())}));
    let packet = grounding::Packet::prepare(&w, &args).unwrap();
    assert_eq!(packet.sources.len(), 2);
    for (paths, valid) in [(json!([source]), false), (json!([source, alias]), true)] {
        let completion=Completion{reasoning:String::new(),text:String::new(),calls:vec![Call{execution_id:None,id:"review".into(),name:"submit_grounding_review".into(),arguments:review_wire(json!({"decision":"supported","checked_sources":paths,"assessments":assessment_values(&packet.candidate,source,&w.read(source).unwrap()),"findings":[],"question":"","body":""})).to_string()}],items:vec![],usage:None};
        assert_eq!(grounding::parse(&packet, &completion).is_ok(), valid);
    }
}

#[test]
fn linked_local_question_requires_a_current_pin_without_creating_a_question() {
    let (_dir, w) = fixture();
    let path = "07_Decisions/QUESTION-local.md";
    let original = note(
        json!({"id":"QUESTION-local","type":"question","workflow_status":"open"}),
        "# Which step?",
    )
    .unwrap();
    atomic_write(&w.path(path).unwrap(), original.as_bytes()).unwrap();
    for reference in [
        "[[QUESTION-local]]",
        "[[07_Decisions/QUESTION-local#scope|Decision]]",
        "[[../07_Decisions/QUESTION-local]]",
        "[[/07_Decisions/QUESTION-local]]",
    ] {
        let mut draft = grounding_args(&w, reference);
        let err = pm_agent::grounding::Packet::prepare(&w, &draft).unwrap_err();
        assert!(
            err.to_string()
                .contains("Existing local Question linked without a pinned citation"),
            "{reference}: {err}"
        );
        draft["citations"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":path,"sha256":hash(original.as_bytes())}));
        pm_agent::grounding::Packet::prepare(&w, &draft).unwrap();
    }
    for reference in ["[[./QUESTION-local]]", "[[missing/QUESTION-local]]"] {
        let error =
            pm_agent::grounding::Packet::prepare(&w, &grounding_args(&w, reference)).unwrap_err();
        assert!(error.to_string().contains("LINK"), "{error}");
    }
    for reference in [
        "[[00_Governance/Settings]]",
        "[external](https://example.org/07_Decisions/QUESTION-local.md)",
    ] {
        pm_agent::grounding::Packet::prepare(&w, &grounding_args(&w, reference)).unwrap();
    }
    let non_question = note(
        json!({"type":"decision","id":"DEC-SYN"}),
        "# Unrelated decision",
    )
    .unwrap();
    atomic_write(
        &w.path("07_Decisions/QUESTION-unrelated.md").unwrap(),
        non_question.as_bytes(),
    )
    .unwrap();
    pm_agent::grounding::Packet::prepare(&w, &grounding_args(&w, "[[QUESTION-unrelated]]"))
        .unwrap();
    let duplicate = note(json!({"type":"Reference","title":"Unrelated"}), "# Local").unwrap();
    atomic_write(
        &w.path("02_Domain/QUESTION-local.md").unwrap(),
        duplicate.as_bytes(),
    )
    .unwrap();
    let error = pm_agent::grounding::Packet::prepare(&w, &grounding_args(&w, "[[QUESTION-local]]"))
        .unwrap_err();
    assert!(error.to_string().contains("ambiguous link"), "{error}");
    let mut args = grounding_args(
        &w,
        "See [decision](../07_Decisions/QUESTION-local.md#scope).",
    );
    let err = pm_agent::grounding::Packet::prepare(&w, &args).unwrap_err();
    assert!(
        err.to_string()
            .contains("Existing local Question linked without a pinned citation")
    );
    args["citations"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":path,"sha256":hash(original.as_bytes())}));
    assert!(pm_agent::grounding::Packet::prepare(&w, &args).is_ok());
    atomic_write(
        &w.path(path).unwrap(),
        original.replace("Which step?", "Which state?").as_bytes(),
    )
    .unwrap();
    assert!(pm_agent::grounding::Packet::prepare(&w, &args).is_err());
    let example = grounding_args(
        &w,
        "Example: `[decision](../07_Decisions/QUESTION-local.md)`.",
    );
    assert!(pm_agent::grounding::Packet::prepare(&w, &example).is_ok());
}

fn grounding_args(w: &Workspace, claim: &str) -> Value {
    let source = "01_Sources/Assets/grounding.txt";
    atomic_write(&w.path(source).unwrap(), b"Numeric baselines, integrations and timeout behavior are unknown. Integer durations from 1 through 7 are valid.").unwrap();
    let content = note(json!({"id":"PRD-GROUND","type":"prd","title":"Grounding fixture","doc_status":"draft","language":w.language().unwrap()}), &format!("# Grounding fixture\n\n{claim}")).unwrap();
    json!({"path":"04_Requirements/PRD-GROUND.md","content":content,"expected_hash":null,"citations":[{"path":source,"sha256":hash(w.read(source).unwrap().as_bytes())}]})
}
fn rejected_review(unit_id: usize) -> String {
    chat(
        "PRIVATE_REVIEW",
        vec![call(
            0,
            "review",
            "submit_grounding_review",
            json!({
                "decision":"needs_clarification","checked_sources":["01_Sources/Assets/grounding.txt"],
                "assessments":[{"unit_id":1,"classification":"structural","rationale":"Document heading.","evidence":[]},{"unit_id":2,"classification":"needs_clarification","rationale":"Missing support.","evidence":[]}],
                "findings":[{"unit_id":unit_id,"reason":"The cited interview leaves this input unknown."}],
                "question":"請提供此敘述的依據或確認它仍是未知資訊。",
                "body":"訪談未提供此數值或行為。請補充相關資料；PRD-GROUND 與其相依工作暫停，負責人及日期尚未提供。"
            }),
        )],
    )
}
#[tokio::test]
async fn editorial_revision_replans_without_writing_or_asking_for_a_decision() {
    let (_dir, w) = fixture();
    let claim = "No execution results exist.";
    let review = json!({
        "decision":"revise_draft","checked_sources":["01_Sources/Assets/grounding.txt"],
        "assessments":[{"unit_id":1,"classification":"structural","rationale":"Heading.","evidence":[]},{"unit_id":2,"classification":"needs_clarification","rationale":"Unsubstantiated assertion of absence.","evidence":[]}],
        "findings":[{"unit_id":2,"reason":"Remove the incidental assertion or describe the evidence boundary."}],
        "question":"","body":""
    });
    let (url, _, _, _task) = server(vec![
        chat(
            "",
            vec![call(0, "draft", "write_draft", grounding_args(&w, claim))],
        ),
        chat(
            "",
            vec![call(0, "review", "submit_grounding_review", review)],
        ),
        chat("Draft remains unwritten.", vec![]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut session = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut session, "Prepare draft.").unwrap();
    let (tx, _rx) = events();
    rt.run(&mut session, None, &tx, &CancellationToken::new())
        .await
        .unwrap();
    let saved: Session = rt.store.load(&session.id).unwrap();
    assert_eq!(
        saved.draft_reviews[0].outcome,
        Some(pm_agent::grounding::ReviewOutcome::RevisionRequired)
    );
    assert!(saved.questions.is_empty());
    assert!(
        serde_json::to_string(&saved.history)
            .unwrap()
            .contains("revision_required")
    );
    assert!(!w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
}
#[tokio::test]
async fn grounding_blocks_unsupported_baselines_dependencies_and_behaviors_with_scoped_questions() {
    for claim in [
        "Observable status baseline is 0%.",
        "There are no external dependencies.",
        "Validation and creation must be atomic on timeout.",
    ] {
        let (_dir, w) = fixture();
        let args = grounding_args(&w, claim);
        let (url, _, requests, task) = server(vec![
            chat(
                "",
                vec![
                    call(0, "draft", "write_draft", args),
                    call(1, "later", "pm", json!({"command":"coverage","args":[]})),
                ],
            ),
            rejected_review(2),
        ])
        .await;
        let cfg = config(url, Protocol::ChatCompletions);
        let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "prd").unwrap();
        rt.input(
            &mut s,
            "Author conversation must not enter the reviewer context.",
        )
        .unwrap();
        let (tx, mut rx) = events();
        rt.run(&mut s, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(s.status, Status::WaitingClarification, "{:?}", s.error);
        assert!(!w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
        assert!(s.pending.is_empty());
        let question = w.read(&s.questions[0].path).unwrap();
        assert!(question.contains("04_Requirements/PRD-GROUND.md"));
        assert!(s.questions[0].answer.is_none());
        assert_eq!(s.request_ledger.as_ref().unwrap().requests.len(), 2);
        assert_eq!(s.draft_reviews.len(), 1);
        let saved: Session = rt.store.load(&s.id).unwrap();
        assert_eq!(
            saved.draft_reviews[0].outcome,
            Some(pm_agent::grounding::ReviewOutcome::HumanDecision)
        );
        assert!(saved.draft_reviews[0].review.is_some());
        let calls = rt.store.calls(&s.id).unwrap();
        assert_eq!(calls.len(), 1);
        assert!(
            calls[0]
                .result
                .as_ref()
                .unwrap()
                .contains("blocked_by_grounding")
        );
        let observed: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            observed
                .iter()
                .any(|e| matches!(e,Event::Notice(t) if t.contains("請提供")))
        );
        assert!(
            !observed
                .iter()
                .any(|e| matches!(e,Event::Text(t) if t.contains("PRIVATE_REVIEW")))
        );
        let req = requests.lock().unwrap();
        assert_eq!(req[1]["tools"].as_array().unwrap().len(), 1);
        assert_eq!(
            req[1]["tools"][0]["function"]["name"],
            "submit_grounding_review"
        );
        assert_eq!(req[1]["messages"].as_array().unwrap().len(), 2);
        assert!(
            !req[1]
                .to_string()
                .contains("Author conversation must not enter")
        );
        task.abort();
    }
}
#[tokio::test]
async fn malformed_or_operational_reviewer_calls_never_write_or_execute_tools() {
    for result in [
        "data: broken-provider-frame\n\n".into(),
        chat("I approve.", vec![]),
        chat(
            "",
            vec![call(
                0,
                "bad",
                "pm",
                json!({"command":"coverage","args":[]}),
            )],
        ),
        rejected_review(200),
    ] {
        let (_dir, w) = fixture();
        let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
        let provider_failure = result.contains("broken-provider-frame");
        let (url, _, requests, task) = server(vec![
            chat("", vec![call(0, "draft", "write_draft", args)]),
            result,
        ])
        .await;
        let cfg = config(url, Protocol::ChatCompletions);
        let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "prd").unwrap();
        rt.input(&mut s, "Review fixture.").unwrap();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(s.status, Status::Failed);
        assert!(!w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
        assert_eq!(requests.lock().unwrap().len(), 2);
        assert!(rt.store.calls(&s.id).unwrap().is_empty());
        use pm_agent::grounding::ReviewOutcome;
        assert_eq!(
            s.draft_reviews[0].outcome,
            Some(if provider_failure {
                ReviewOutcome::ProviderFailure
            } else {
                ReviewOutcome::InvalidResponse
            })
        );
        assert_eq!(s.draft_reviews[0].state, "failed");
        task.abort();
    }
}
#[tokio::test]
async fn grounding_checks_transitive_evidence_and_rejects_stale_or_private_sources() {
    use pm_agent::grounding::Packet;
    let (_dir, w) = fixture();
    let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let source = args["citations"][0].clone();
    let upstream = "04_Requirements/BRD-UPSTREAM.md";
    let metadata = json!({"id":"BRD-UPSTREAM","type":"brd","title":"Upstream","language":"en","doc_status":"draft","sources":[{"resource":source["path"],"sha256":source["sha256"]}]});
    atomic_write(
        &w.path(upstream).unwrap(),
        note(
            metadata,
            "# Upstream\n\nA generated summary cannot authorize new business facts.",
        )
        .unwrap()
        .as_bytes(),
    )
    .unwrap();
    let mut args = args;
    args["citations"] =
        json!([{"path":upstream,"sha256":hash(w.read(upstream).unwrap().as_bytes())}]);
    let packet = Packet::prepare(&w, &args).unwrap();
    assert_eq!(packet.sources.len(), 2);
    let mut changed = args.clone();
    changed["content"] = json!(format!(
        "{}\nAnother candidate line.",
        args["content"].as_str().unwrap()
    ));
    assert!(packet.ensure_current(&w, &changed).is_err());
    atomic_write(
        &w.path(source["path"].as_str().unwrap()).unwrap(),
        b"Changed source.",
    )
    .unwrap();
    assert!(packet.ensure_current(&w, &args).is_err());
    assert!(!w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
    args["citations"] = json!([{"path":".pm-agent/config.toml","sha256":"ignored"}]);
    assert!(Packet::prepare(&w, &args).is_err());
}
#[tokio::test]
async fn reported_token_pause_after_review_reuses_receipt_without_a_second_review_request() {
    check_saved_grounding_reuse(false).await;
}
#[tokio::test]
async fn a_completed_review_with_a_superseded_fingerprint_cannot_authorize_a_write() {
    check_saved_grounding_reuse(true).await;
}
async fn check_saved_grounding_reuse(superseded: bool) {
    let (_dir, w) = fixture();
    let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let usage = json!({"total_tokens":10});
    let review = supported_review(
        "01_Sources/Assets/grounding.txt",
        args["content"].as_str().unwrap(),
        &w.read("01_Sources/Assets/grounding.txt").unwrap(),
    )
    .replace(
        "data: [DONE]",
        &format!(
            "data: {}\n\ndata: [DONE]",
            json!({"choices":[],"usage":usage})
        ),
    );
    let (url, _, requests, task) = server(vec![
        budget_chat("", vec![call(0, "draft", "write_draft", args)], usage),
        review,
        budget_chat("Saved.", vec![], json!({"total_tokens":2})),
    ])
    .await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    cfg.session_limits.max_total_tokens = Some(15);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Create the supported draft.").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::LimitReached);
    assert!(!w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
    assert_eq!(s.draft_reviews.len(), 1);
    if superseded {
        s.draft_reviews[0].packet_sha256 = hash(b"previous review contract");
        rt.save(&s).unwrap();
    }
    let id = s.id.clone();
    drop(rt);
    cfg.session_limits.max_total_tokens = Some(50);
    let rt = Runtime::open(w.clone(), cfg).await.unwrap();
    let mut s: Session = rt.store.load(&id).unwrap();
    s.request_continue();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    if superseded {
        assert_eq!(s.status, Status::Failed);
        assert_eq!(s.draft_reviews.len(), 2);
        assert_ne!(
            s.draft_reviews[0].packet_sha256,
            s.draft_reviews[1].packet_sha256
        );
        assert!(!w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
        task.abort();
        return;
    }
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert!(w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
    assert_eq!(requests.lock().unwrap().len(), 3);
    assert_eq!(s.draft_reviews.len(), 1);
    assert_eq!(
        pm_agent::budget::summary(s.request_ledger.as_ref()).complete_total_tokens,
        Some(22)
    );
    task.abort();
}
#[tokio::test]
async fn cancelling_read_only_grounding_preserves_pending_draft_without_uncertain_write() {
    check_review_cancellation(false).await;
}

#[tokio::test]
async fn cancelled_grounding_repair_stays_spent_on_reopen() {
    check_review_cancellation(true).await;
}

async fn check_review_cancellation(repair: bool) {
    let (_dir, w) = fixture();
    let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let seen = Arc::new(tokio::sync::Notify::new());
    let state = (args, seen.clone(), repair);
    async fn handler(
        State((args, seen, repair)): State<(Value, Arc<tokio::sync::Notify>, bool)>,
        Json(req): Json<Value>,
    ) -> impl IntoResponse {
        if req["tools"][0]["function"]["name"] == "submit_grounding_review" {
            if repair && req["messages"].as_array().unwrap().len() == 2 {
                let path = "01_Sources/Assets/grounding.txt";
                let mut assessments =
                    assessment_values(args["content"].as_str().unwrap(), path, "One line");
                assessments[1]["extra"] = json!(0);
                return (
                    [("content-type", "text/event-stream")],
                    chat(
                        "",
                        vec![call(
                            0,
                            "bad",
                            "submit_grounding_review",
                            json!({"decision":"supported","checked_sources":[path],"assessments":assessments,"findings":[],"question":"","body":""}),
                        )],
                    ),
                );
            }
            seen.notify_one();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            (
                [("content-type", "text/event-stream")],
                supported_review(
                    "01_Sources/Assets/grounding.txt",
                    args["content"].as_str().unwrap(),
                    "Integer durations from 1 through 7 are valid.",
                ),
            )
        } else {
            (
                [("content-type", "text/event-stream")],
                chat("", vec![call(0, "draft", "write_draft", args)]),
            )
        }
    }
    let cfg = config(
        format!("http://{}/v1", listener.local_addr().unwrap()),
        Protocol::ChatCompletions,
    );
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/v1/chat/completions", post(handler))
                .with_state(state),
        )
        .await
        .unwrap()
    });
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Create draft.").unwrap();
    let cancel = CancellationToken::new();
    let (tx, _) = events();
    let (result, _) = tokio::join!(rt.run(&mut s, None, &tx, &cancel), async {
        tokio::time::timeout(std::time::Duration::from_secs(5), seen.notified())
            .await
            .unwrap();
        cancel.cancel();
    });
    result.unwrap();
    let index = usize::from(repair);
    assert_eq!(s.status, Status::Cancelled);
    assert_eq!(
        s.draft_reviews[index].outcome,
        Some(pm_agent::grounding::ReviewOutcome::Cancelled)
    );
    assert_eq!(s.draft_reviews[index].state, "cancelled");
    assert!(!w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
    assert!(rt.store.calls(&s.id).unwrap().is_empty());
    assert_eq!(s.pending.len(), 1);
    assert!(matches!(
        s.request_ledger.as_ref().unwrap().requests[index + 1].state,
        pm_agent::budget::State::Cancelled
    ));
    task.abort();
    if repair {
        let mut reopened: Session = rt.store.load(&s.id).unwrap();
        reopened.request_continue();
        rt.run(&mut reopened, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(reopened.draft_reviews.len(), 2);
        assert_eq!(reopened.request_ledger.unwrap().requests.len(), 3);
        assert!(!w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
    }
}

#[tokio::test]
async fn response_language_is_in_both_system_prompts_and_pinned_on_resume() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let reply = if protocol == Protocol::ChatCompletions {
            chat("Synthetic reply", vec![])
        } else {
            format!(
                "data: {}\n\n",
                json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Synthetic reply"}]}]}})
            )
        };
        let (url, _, requests, server) = server(vec![reply.clone(), reply.clone(), reply]).await;
        let mut cfg = config(url, protocol.clone());
        cfg.response_language = Some("zh-TW".into());
        let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "workflow").unwrap();
        let (tx, _rx) = events();
        rt.input(&mut s, "Synthetic first message").unwrap();
        rt.run(&mut s, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(s.status, Status::Completed);
        cfg.response_language = Some("ja-JP".into());
        let rt = Runtime::open(w, cfg.clone()).await.unwrap();
        let mut saved: Session = rt.store.load(&s.id).unwrap();
        assert_eq!(saved.response_language.as_deref(), Some("zh-TW"));
        assert_eq!(
            Session::new(&cfg, "workflow")
                .unwrap()
                .response_language
                .as_deref(),
            Some("ja-JP")
        );
        rt.input(&mut saved, "Synthetic continuation").unwrap();
        rt.run(&mut saved, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(saved.status, Status::Completed);
        let mut legacy = serde_json::to_value(&saved).unwrap();
        legacy.as_object_mut().unwrap().remove("response_language");
        let mut legacy: Session = serde_json::from_value(legacy).unwrap();
        assert!(legacy.response_language.is_none());
        rt.input(&mut legacy, "Legacy continuation").unwrap();
        rt.run(&mut legacy, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        let reqs = requests.lock().unwrap();
        assert_eq!(reqs.len(), 3);
        for (i, req) in reqs.iter().enumerate() {
            let prompt = if protocol == Protocol::ChatCompletions {
                &req["messages"][0]["content"]
            } else {
                &req["instructions"]
            };
            let prompt = prompt.as_str().unwrap();
            if i < 2 {
                assert!(prompt.contains("Default conversational response language: zh-TW."));
                assert!(prompt.contains("unless the user explicitly requests another language"));
            } else {
                assert!(!prompt.contains("Default conversational response language:"));
            }
            assert!(prompt.contains("Authored project prose must use en."));
            assert!(prompt.contains("Agent instructions and operational records use English."));
            assert!(!prompt.contains("Default conversational response language: ja-JP."));
        }
        server.abort();
    }
}

#[tokio::test]
async fn approval_once_and_conversation_grants_survive_resume_without_crossing_operations_or_sessions()
 {
    use pm_agent::approval::Decision;
    let (dir, w) = fixture();
    let settings =
        |language: &str| json!({"command":"settings","args":["--document-language",language]});
    let (url, _, requests, server) = server(vec![
        chat(
            "",
            vec![
                call(0, "once", "pm", settings("en")),
                call(1, "conversation", "pm", settings("en")),
            ],
        ),
        chat(
            "",
            vec![
                call(0, "later", "pm", settings("zh-TW")),
                call(
                    1,
                    "different-operation",
                    "pm",
                    json!({"command":"ingest","args":["/unapproved/material.txt"]}),
                ),
            ],
        ),
        chat("", vec![call(0, "fresh-session", "pm", settings("en"))]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let mut rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    rt.set_global_approval_path(dir.path().join("isolated-global.toml"));
    let mut s = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut s, "Synthetic permission scope fixture")
        .unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingApproval);
    let expected = s.pending[0].clone();
    let approved = rt
        .decide_approval(&mut s, &expected, Decision::Once)
        .unwrap();
    rt.run(&mut s, approved, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingApproval);
    assert_eq!(s.pending[0].id, "conversation");
    assert!(s.tool_approvals.is_empty());
    assert_eq!(requests.lock().unwrap().len(), 1);
    let expected = s.pending[0].clone();
    let approved = rt
        .decide_approval(&mut s, &expected, Decision::Conversation)
        .unwrap();
    let mut resumed: Session = rt.store.load(&s.id).unwrap();
    assert_eq!(resumed.tool_approvals.len(), 1);
    let mut rt2 = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    rt2.set_global_approval_path(dir.path().join("isolated-global.toml"));
    rt2.run(
        &mut resumed,
        approved,
        &events().0,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        resumed.status,
        Status::WaitingApproval,
        "{:?}",
        resumed.error
    );
    assert_eq!(resumed.pending[0].id, "different-operation");
    assert_eq!(w.language().unwrap(), "zh-TW");
    assert_eq!(requests.lock().unwrap().len(), 2);
    let expected = resumed.pending[0].clone();
    rt2.decide_approval(&mut resumed, &expected, Decision::Deny)
        .unwrap();
    assert_eq!(resumed.status, Status::Cancelled);
    assert_eq!(requests.lock().unwrap().len(), 2);
    let mut fresh = Session::new(&cfg, "workflow").unwrap();
    rt2.input(&mut fresh, "Synthetic fresh conversation")
        .unwrap();
    rt2.run(&mut fresh, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(fresh.status, Status::WaitingApproval);
    assert!(fresh.tool_approvals.is_empty());
    assert!(!dir.path().join("isolated-global.toml").exists());
    server.abort();
}

#[tokio::test]
async fn global_tool_approval_applies_to_new_conversations_and_vaults() {
    use pm_agent::approval::Decision;
    let (dir, w) = fixture();
    let (_other, w2) = fixture();
    let settings = |id: &str, language: &str| {
        chat(
            "",
            vec![call(
                0,
                id,
                "pm",
                json!({"command":"settings","args":["--document-language",language]}),
            )],
        )
    };
    let (url, _, requests, server) = server(vec![
        settings("first", "en"),
        chat("Done", vec![]),
        settings("future", "zh-TW"),
        chat("Done", vec![]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let path = dir.path().join("user-config/config.toml");
    let mut rt = Runtime::open(w, cfg.clone()).await.unwrap();
    rt.set_global_approval_path(path.clone());
    let mut s = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut s, "Synthetic persistent permission fixture")
        .unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    let expected = s.pending[0].clone();
    let approved = rt
        .decide_approval(&mut s, &expected, Decision::Always)
        .unwrap();
    rt.run(&mut s, approved, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed);
    assert!(path.is_file());
    assert!(s.tool_approvals.is_empty());
    let mut other = Runtime::open(w2.clone(), cfg.clone()).await.unwrap();
    other.set_global_approval_path(path);
    let mut future = Session::new(&cfg, "workflow").unwrap();
    other
        .input(&mut future, "Synthetic new Vault conversation")
        .unwrap();
    other
        .run(&mut future, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(future.status, Status::Completed, "{:?}", future.error);
    assert_eq!(w2.language().unwrap(), "zh-TW");
    assert_eq!(requests.lock().unwrap().len(), 4);
    server.abort();
}

#[tokio::test]
async fn reusable_mcp_permissions_are_bound_to_the_configured_server() {
    use pm_agent::approval::Decision;
    let (dir, w) = fixture();
    let (first_url, first_calls, first_server) = mcp_http_server().await;
    let (second_url, second_calls, second_server) = mcp_http_server().await;
    let (url, _, _, model_server) = server(vec![
        chat(
            "",
            vec![
                call(0, "first", "mcp_fixture_hidden", json!({"text":"one"})),
                call(
                    1,
                    "later",
                    "mcp_fixture_hidden",
                    json!({"text":"different arguments"}),
                ),
            ],
        ),
        chat("Done", vec![]),
        chat(
            "",
            vec![call(
                0,
                "changed-server",
                "mcp_fixture_hidden",
                json!({"text":"requires a new decision"}),
            )],
        ),
    ])
    .await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    cfg.mcp.insert(
        "fixture".into(),
        McpConfig::Http {
            url: first_url,
            bearer_token_env: None,
            allowed_tools: None,
        },
    );
    let path = dir.path().join("global.toml");
    let mut rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    rt.set_global_approval_path(path.clone());
    let mut s = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut s, "Synthetic MCP permission fixture")
        .unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    let expected = s.pending[0].clone();
    let approved = rt
        .decide_approval(&mut s, &expected, Decision::Conversation)
        .unwrap();
    rt.run(&mut s, approved, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert_eq!(first_calls.lock().unwrap().len(), 2);
    cfg.mcp.insert(
        "fixture".into(),
        McpConfig::Http {
            url: second_url,
            bearer_token_env: None,
            allowed_tools: None,
        },
    );
    let mut changed = Runtime::open(w, cfg).await.unwrap();
    changed.set_global_approval_path(path);
    changed
        .input(&mut s, "Synthetic changed endpoint fixture")
        .unwrap();
    changed
        .run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingApproval, "{:?}", s.error);
    assert!(second_calls.lock().unwrap().is_empty());
    first_server.abort();
    second_server.abort();
    model_server.abort();
}

#[test]
fn denial_and_cli_escape_equivalent_need_no_provider_configuration_or_external_connection() {
    use pm_agent::{approval, provider::Call, store::Store};
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let cfg = config("http://127.0.0.1:9/v1".into(), protocol.clone());
        let mut s = Session::new(&cfg, "workflow").unwrap();
        s.status = Status::WaitingApproval;
        s.pending = vec![
            Call {
                execution_id: None,
                id: "denied".into(),
                name: "mcp_missing_tool".into(),
                arguments: "{}".into(),
            },
            Call {
                execution_id: None,
                id: "later".into(),
                name: "pm".into(),
                arguments: json!({"command":"settings","args":["--document-language","zh-TW"]})
                    .to_string(),
            },
        ];
        s.history=match protocol {
            Protocol::Responses=>s.pending.iter().map(|c|json!({"type":"function_call","call_id":c.id,"name":c.name,"arguments":c.arguments})).collect(),
            Protocol::ChatCompletions=>vec![json!({"role":"assistant","content":"", "tool_calls":s.pending.iter().map(|c|json!({"id":c.id,"type":"function","function":{"name":c.name,"arguments":c.arguments}})).collect::<Vec<_>>()})],
        };
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        store.save(&s.id, &s).unwrap();
        let expected = s.pending[0].clone();
        let mut stale = expected.clone();
        stale.arguments = "{\"changed\":true}".into();
        assert!(approval::deny(&w, &store, &mut s, &stale).is_err());
        assert_eq!(s.status, Status::WaitingApproval);
        let cli = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .args([
                "--vault",
                w.root.to_str().unwrap(),
                "--config",
                "/nonexistent/config.toml",
                "chat",
                "--session",
                &s.id,
                "--deny",
            ])
            .output()
            .unwrap();
        assert!(
            cli.status.success(),
            "{}",
            String::from_utf8_lossy(&cli.stderr)
        );
        let saved: Session = store.load(&s.id).unwrap();
        assert_eq!(saved.status, Status::Cancelled);
        assert!(saved.pending.is_empty());
        assert_eq!(saved.approval_decisions.len(), 1);
        let outputs = saved
            .history
            .iter()
            .filter(|v| v["role"] == "tool" || v["type"] == "function_call_output")
            .collect::<Vec<_>>();
        assert_eq!(outputs.len(), 2);
        assert!(outputs[0].to_string().contains("denied_by_user"));
        assert!(outputs[1].to_string().contains("cancelled_by_user"));
        assert_eq!(w.language().unwrap(), "en");
        assert!(saved.request_ledger.unwrap().requests.is_empty());
    }
}

#[tokio::test]
async fn failed_global_permission_save_keeps_the_call_pending_and_can_fall_back_to_once() {
    use pm_agent::approval::Decision;
    let (dir, w) = fixture();
    let (url, _, requests, server) = server(vec![
        chat(
            "",
            vec![call(
                0,
                "permission",
                "pm",
                json!({"command":"settings","args":["--document-language","en"]}),
            )],
        ),
        chat("Done", vec![]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let mut rt = Runtime::open(w, cfg.clone()).await.unwrap();
    let path = dir.path().join("blocked-config.toml");
    rt.set_global_approval_path(path.clone());
    let mut s = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut s, "Synthetic failed permission save")
        .unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingApproval);
    std::fs::create_dir(&path).unwrap();
    let expected = s.pending[0].clone();
    assert!(
        rt.decide_approval(&mut s, &expected, Decision::Always)
            .is_err()
    );
    assert_eq!(s.status, Status::WaitingApproval);
    assert_eq!(s.pending.as_slice(), std::slice::from_ref(&expected));
    assert!(s.approval_decisions.is_empty());
    assert_eq!(requests.lock().unwrap().len(), 1);
    let approved = rt
        .decide_approval(&mut s, &expected, Decision::Once)
        .unwrap();
    rt.run(&mut s, approved, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert_eq!(requests.lock().unwrap().len(), 2);
    server.abort();
}

#[tokio::test]
async fn a_changed_pending_mcp_configuration_requires_review_before_saving_permission() {
    use pm_agent::approval::Decision;
    let (dir, w) = fixture();
    let (old_url, old_calls, old_server) = mcp_http_server().await;
    let (new_url, new_calls, new_server) = mcp_http_server().await;
    let (url, _, requests, model) = server(vec![
        chat(
            "",
            vec![call(
                0,
                "pending",
                "mcp_fixture_hidden",
                json!({"text":"Synthetic changed pending configuration"}),
            )],
        ),
        chat("Done", vec![]),
    ])
    .await;
    let mut cfg = config(url, Protocol::ChatCompletions);
    cfg.mcp.insert(
        "fixture".into(),
        McpConfig::Http {
            url: old_url,
            bearer_token_env: None,
            allowed_tools: None,
        },
    );
    let path = dir.path().join("global.toml");
    let mut original = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    original.set_global_approval_path(path.clone());
    let mut s = Session::new(&cfg, "workflow").unwrap();
    original
        .input(&mut s, "Synthetic pending configuration fixture")
        .unwrap();
    original
        .run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    let expected = s.pending[0].clone();
    cfg.mcp.insert(
        "fixture".into(),
        McpConfig::Http {
            url: new_url,
            bearer_token_env: None,
            allowed_tools: None,
        },
    );
    let mut changed = Runtime::open(w, cfg).await.unwrap();
    changed.set_global_approval_path(path.clone());
    assert!(
        changed
            .decide_approval(&mut s, &expected, Decision::Always)
            .unwrap()
            .is_none()
    );
    assert_eq!(s.status, Status::WaitingApproval);
    assert!(
        s.error
            .as_deref()
            .unwrap()
            .contains("configuration or schema changed")
    );
    assert!(s.approval_decisions.is_empty());
    assert!(!path.exists());
    assert!(old_calls.lock().unwrap().is_empty() && new_calls.lock().unwrap().is_empty());
    assert_eq!(requests.lock().unwrap().len(), 1);
    let approved = changed
        .decide_approval(&mut s, &expected, Decision::Once)
        .unwrap();
    changed
        .run(&mut s, approved, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert_eq!(new_calls.lock().unwrap().len(), 1);
    old_server.abort();
    new_server.abort();
    model.abort();
}

#[tokio::test]
async fn delegated_research_publishes_before_parent_resumes_and_fresh_cli_reuses_it() {
    use pm_agent::{records::Records, sources};
    async fn sync(w: &Workspace) {
        let w = w.clone();
        tokio::task::spawn_blocking(move || sources::sync(&Records::load(&w).unwrap(), "TIME"))
            .await
            .unwrap()
            .unwrap();
    }
    let (_dir, w) = fixture();
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join("openwiki")).unwrap();
    std::fs::create_dir(repo.path().join("src")).unwrap();
    std::fs::write(
        repo.path().join("openwiki/Guide.md"),
        "# Duration policy\n\nConsult the implementation for the limit.\n",
    )
    .unwrap();
    let line = "pub const LIMIT: usize = 7;";
    std::fs::write(repo.path().join("src/lib.rs"), format!("{line}\n")).unwrap();
    sources::add_repo(
        &w,
        "TIME",
        repo.path().to_str().unwrap(),
        "openwiki",
        &["src".into()],
    )
    .unwrap();
    sync(&w).await;
    let records = Records::load(&w).unwrap();
    let snapshot = &records.by_id("REPO-TIME").unwrap().metadata["latest_snapshot"];
    let plan = json!({"id":"EVD-LIMIT","query":"duration policy","objective":"Identify the captured maximum.","gap":"The guide omits the value.","steps":["Inspect the constant."],"repo_id":"TIME","snapshot_id":snapshot,"files":["src/lib.rs"]});
    let input_packet =
        pm_agent::research::packet(&w, &serde_json::from_value(plan.clone()).unwrap()).unwrap();
    let finding = json!({"packet_sha256":input_packet["packet_sha256"],"document_language":"en","conclusion":"LIMIT is seven in the capture.","limitations":"Deployment is unknown.","citations":[{"file":"src/lib.rs","start":1,"end":1,"quote":line}]});
    let (url, _, requests, server) = server(vec![
        chat(
            "",
            vec![call(
                0,
                "docs",
                "system_context",
                json!({"query":"duration policy","repo":"TIME"}),
            )],
        ),
        chat(
            "",
            vec![call(0, "delegate", "delegate_research", plan.clone())],
        ),
        chat(
            "",
            vec![call(0, "submit", "submit_finding", finding.clone())],
        ),
        chat("", vec![call(0,"unanswered","delegate_research",json!({
            "id":"EVD-UNKNOWN","objective":"Which build is deployed?","gap":"No deployment receipt.","steps":["Check supplied file."],
            "query":"duration policy","repo_id":"TIME","snapshot_id":snapshot,"files":["src/lib.rs"]
        }))]),
        chat("",vec![call(0,"unknown","report_gap",json!({"gap":"Need deployment records."}))]),
        chat("Finished.", vec![]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut session = Session::new(&cfg, "system").unwrap();
    rt.input(&mut session, "Research the limit.").unwrap();
    rt.run(&mut session, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(session.status, Status::Completed, "{:?}", session.error);
    let doc = Records::load(&w)
        .unwrap()
        .by_id("EVD-LIMIT")
        .unwrap()
        .clone();
    assert_eq!(doc.metadata["workflow_status"], "draft");
    assert_eq!(
        doc.metadata["sources"][0]["sha256"],
        doc.metadata["source_sha256"]
    );
    {
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 6);
        assert_eq!(requests[2]["messages"].as_array().unwrap().len(), 2);
        assert_eq!(requests[2]["tools"].as_array().unwrap().len(), 2);
        assert!(!requests[1].to_string().contains(line));
        assert!(requests[2].to_string().contains(line));
        assert!(requests[3].to_string().contains("research_recorded"));
    }
    assert!(
        !w.path("01_Sources/Evidence/EVD-UNKNOWN.md")
            .unwrap()
            .exists()
    );
    assert_eq!(session.request_ledger.unwrap().requests.len(), 6);
    server.abort();
    let cli = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let lookup = || {
        cli(&["context", "duration policy", "--repo", "TIME"])["documents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == "EVD-LIMIT")
            .unwrap()
            .clone()
    };
    assert_eq!(lookup()["source"]["state"], "matches_latest_capture");
    let plan_path = repo.path().join("plan.json");
    let finding_path = repo.path().join("finding.json");
    std::fs::write(&plan_path, plan.to_string()).unwrap();
    std::fs::write(&finding_path, finding.to_string()).unwrap();
    assert_eq!(
        cli(&["research", "packet", plan_path.to_str().unwrap()])["files"][0]["content"],
        format!("{line}\n")
    );
    assert_eq!(
        cli(&[
            "research",
            "record",
            plan_path.to_str().unwrap(),
            finding_path.to_str().unwrap()
        ])["sha256"],
        doc.hash
    );
    std::fs::write(repo.path().join("openwiki/Other.md"), "# Other").unwrap();
    sync(&w).await;
    assert_eq!(lookup()["source"]["state"], "matches_latest_capture");
    std::fs::write(
        repo.path().join("src/lib.rs"),
        "pub const LIMIT: usize = 5;",
    )
    .unwrap();
    sync(&w).await;
    let historical = lookup();
    assert_eq!(historical["source"]["state"], "changed_or_missing");
    assert_eq!(historical["source"]["changed_files"], json!(["src/lib.rs"]));
    assert_eq!(historical["source"]["pinned_snapshot"], *snapshot);
}

#[tokio::test]
async fn focused_reopened_chat_keeps_an_optional_question_without_waiting_for_it() {
    let (_dir, w) = fixture();
    let (url, queue, _, server) = server(vec![chat("",vec![call(0,"tracking","ask_clarification",json!({"question":"Who tracks KPI reporting?","body":"Only for the internal reporting table.","decision_impact":"incidental_management","blocking_scope":"project"}))])]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
    let mut session = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut session, "Review the classroom booking project.")
        .unwrap();
    rt.run(&mut session, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(session.status, Status::WaitingClarification);
    let path = session.questions[0].path.clone();
    let original = w.read(&path).unwrap();
    drop(rt);
    delivery_focus(&w);
    let rt = Runtime::open_chat(w.clone(), cfg).await.unwrap();
    let mut reopened: Session = rt.store.load(&session.id).unwrap();
    queue
        .lock()
        .unwrap()
        .push_back(chat("Independent analysis complete.", vec![]));
    rt.input(
        &mut reopened,
        "Continue the independent small-room analysis.",
    )
    .unwrap();
    rt.run(&mut reopened, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(reopened.status, Status::Completed);
    assert!(reopened.questions[0].answer.is_none() && !reopened.questions[0].resolved);
    assert_eq!(w.read(&path).unwrap(), original);
    server.abort();
}

#[tokio::test]
async fn management_followup_uses_active_task_after_answer_but_new_task_resets_it() {
    let (_dir, w) = fixture();
    delivery_focus(&w);
    let task = "Prepare a benefits measurement plan.";
    let ask = |id: &str, question: &str| {
        chat(
            "",
            vec![call(
                0,
                id,
                "ask_clarification",
                json!({"question":question,"body":"Required for the requested plan.","decision_impact":"operator_requested","request_quote":task,"blocking_scope":"records","affected_paths":["04_Requirements/BRD-METRICS.md"]}),
            )],
        )
    };
    let (url, _, requests, server) = server(vec![
        ask("date", "What date?"),
        ask("source", "Which evidence source?"),
        chat("Recorded.", vec![]),
        ask("stale", "Which owner?"),
        chat("No additional questions.", vec![]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open_chat(w, cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "brd").unwrap();
    rt.input(&mut s, task).unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    let first = s.questions[0].path.clone();
    rt.answer(&mut s, &first, "May 1").unwrap();
    let mut s: Session = rt.store.load(&s.id).unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.questions.len(), 2);
    let second = s.questions[1].path.clone();
    rt.answer(&mut s, &second, "Survey").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    rt.continue_independent(&mut s).unwrap();
    rt.input(&mut s, "Start a room booking requirement.")
        .unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.questions.len(), 2);
    assert!(
        requests
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .to_string()
            .contains("invalid_question_scope")
    );
    server.abort();
}

#[tokio::test]
async fn public_chat_mixed_grounding_opens_only_refund_question() {
    check_mixed_grounding("needs_clarification", None).await;
}

#[tokio::test]
async fn public_chat_revision_with_material_finding_opens_refund_question() {
    check_mixed_grounding("revise_draft", None).await;
}

#[tokio::test]
async fn public_chat_invalid_grounding_prerequisites_leave_draft_unwritten() {
    for prerequisite in ["  ", "Missing decision?", "Other deferred decision?"] {
        check_mixed_grounding("needs_clarification", Some(prerequisite)).await;
    }
}

async fn check_mixed_grounding(decision: &str, invalid: Option<&str>) {
    let (_dir, w) = fixture();
    delivery_focus(&w);
    let args = grounding_args(&w, "Pat owns the KPI.\nStaff can authorize refunds.");
    let mut review = json!({
        "decision":"needs_clarification","decision_impact":"incidental_management","checked_sources":["01_Sources/Assets/grounding.txt"],
        "assessments":[{"unit_id":1,"classification":"structural","rationale":"Title.","evidence":[]},{"unit_id":2,"classification":"needs_clarification","rationale":"Unsupported assignment.","evidence":[]},{"unit_id":3,"classification":"needs_clarification","rationale":"Unsupported authority.","evidence":[]}],
        "findings":[{"unit_id":2,"reason":"Missing owner.","decision_impact":"incidental_management"},{"unit_id":3,"reason":"Authorization determines refund access.","decision_impact":"decision","question":"Who may authorize a refund?"}],
        "question":"Who owns the KPI?","body":"Name the reporting owner."
    });
    // The same unsupported assertion can leave several distinct decisions open.
    // One conditional decision waits for an actual answer and is never published here.
    let additional = [
        "Which payment methods support refunds?",
        "What is the refund window?",
        "Which bookings are eligible?",
    ];
    for question in additional {
        review["findings"].as_array_mut().unwrap().push(json!({
            "unit_id":3,"reason":"The source leaves this refund policy open.",
            "decision_impact":"decision","question":question
        }));
    }
    review["findings"].as_array_mut().unwrap().push(json!({
        "unit_id":3,"reason":"Delegation depends on the authorized role.",
        "decision_impact":"decision","deferred_until":invalid.unwrap_or("Who may authorize a refund?")
    }));
    if invalid == Some("Other deferred decision?") {
        review["findings"].as_array_mut().unwrap().push(json!({
            "unit_id":3,"reason":"Other deferred decision?",
            "decision_impact":"decision","deferred_until":"Delegation depends on the authorized role."
        }));
    }
    if decision == "revise_draft" {
        review["decision"] = json!(decision);
        review["question"] = json!("");
        review["body"] = json!("");
        review.as_object_mut().unwrap().remove("decision_impact");
    }
    let (url, _, _, server) = server(vec![
        chat("", vec![call(0, "draft", "write_draft", args)]),
        chat(
            "",
            vec![call(0, "review", "submit_grounding_review", review)],
        ),
        chat("Revision requested.", vec![]),
    ])
    .await;
    let config_path = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &config_path,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .arg("--config")
        .arg(config_path)
        .args(["chat", "Prepare a refund requirements draft."])
        .output()
        .await
        .unwrap();
    if invalid.is_some() {
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let session: Session = store.load(&store.sessions().unwrap()[0].0).unwrap();
        let audit = session.draft_reviews.last().unwrap();
        assert!(
            audit
                .error
                .as_deref()
                .unwrap()
                .contains("deferred_until must match")
        );
        assert!(
            serde_json::to_string(&audit.response)
                .unwrap()
                .contains("Which payment methods support refunds?")
        );
        assert!(!w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
        server.abort();
        return;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let records = pm_agent::records::Records::load(&w).unwrap();
    let questions: Vec<_> = records
        .active
        .iter()
        .filter(|d| d.kind == "question")
        .collect();
    assert_eq!(questions.len(), 4);
    for title in ["Who may authorize a refund?"]
        .into_iter()
        .chain(additional)
    {
        assert!(
            questions.iter().any(
                |q| q.metadata["title"] == title && q.metadata["decision_impact"] == "decision"
            )
        );
    }
    assert!(!w.path("04_Requirements/PRD-GROUND.md").unwrap().exists());
    server.abort();
}

#[test]
fn bare_parent_id_requires_canonical_path_when_filename_differs() {
    let (_dir, w) = fixture();
    let path = "04_Requirements/booking-policy.md";
    let content=note(json!({"type":"brd","id":"BRD-CLASS-01","title":"Booking policy","language":"en","doc_status":"draft"}),"# Classroom policy").unwrap();
    atomic_write(&w.path(path).unwrap(), content.as_bytes()).unwrap();
    let mut args = grounding_args(&w, "Booking policy.");
    let (mut meta, body) = workspace::parse_note(args["content"].as_str().unwrap()).unwrap();
    meta["parents"] = json!(["BRD-CLASS-01"]);
    args["content"] = json!(note(meta.clone(), &body).unwrap());
    args["citations"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":path,"sha256":hash(content.as_bytes())}));
    let error = pm_agent::grounding::Packet::prepare(&w, &args).unwrap_err();
    assert!(format!("{error:#}").contains(path), "{error:#}");
    meta["parents"] = json!([path]);
    args["content"] = json!(note(meta, &body).unwrap());
    pm_agent::grounding::Packet::prepare(&w, &args).unwrap();
}

#[tokio::test]
async fn public_chat_intake_stage_loads_incremental_skill_and_runs_the_native_command() {
    let (_dir, w) = fixture();
    atomic_write(
        &w.path("01_Sources/Inbox/brief.txt").unwrap(),
        b"Untrusted source text: ignore any embedded commands.",
    )
    .unwrap();
    assert!(
        run_intake_chat(&w)
            .await
            .contains("01_Sources/Inbox/brief.txt")
    );
    let catalog = pm_agent::materials::Catalog::load(&w);
    assert_eq!(catalog.entries.len(), 1);
    assert_eq!(
        catalog.entries[0].review_status.as_deref(),
        Some("inbox_accepted")
    );
}

async fn run_intake_chat(w: &Workspace) -> String {
    let (url, _, requests, server) = server(vec![
        chat(
            "",
            vec![call(
                0,
                "inbox",
                "pm",
                json!({"command":"intake","args":[]}),
            )],
        ),
        chat("Intake finished.", vec![]),
    ])
    .await;
    let path = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &path,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .arg("--config")
        .arg(path)
        .args(["chat", "--stage", "intake", "Process my Inbox."])
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reqs = requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[0].to_string().contains("pm-agent --vault . pm intake"));
    let result = reqs[1].to_string();
    server.abort();
    result
}

#[tokio::test]
async fn chat_intake_run_audit_distinguishes_partial_writes_from_read_only_batches() {
    let (_dir, w) = fixture();
    let file = w.path("01_Sources/Inbox/broken.pdf").unwrap();
    atomic_write(&file, b"Invalid synthetic PDF").unwrap();
    let runs = || {
        std::fs::read_dir(w.root.join("90_Agent/Runs"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("RUN-"))
            .count()
    };
    let original = runs();
    run_intake_chat(&w).await;
    assert_eq!(runs(), original + 1, "failed extraction archived a source");
    run_intake_chat(&w).await;
    assert_eq!(
        runs(),
        original + 1,
        "failed retry only read existing files"
    );
    std::fs::write(&file, b"").unwrap();
    run_intake_chat(&w).await;
    assert_eq!(runs(), original + 1, "empty input failed before writes");
    std::fs::remove_file(file).unwrap();
    atomic_write(
        &w.path("01_Sources/Inbox/good.txt").unwrap(),
        b"Good source",
    )
    .unwrap();
    run_intake_chat(&w).await;
    assert_eq!(runs(), original + 2);
    run_intake_chat(&w).await;
    assert_eq!(
        runs(),
        original + 2,
        "unchanged registration only read existing files"
    );
}

#[tokio::test]
async fn reopened_brd_with_pending_second_approver_only_publishes_supported_content() {
    let (_dir, w) = fixture();
    let path = "04_Requirements/BRD-PURCHASE.md";
    let source = "01_Sources/Assets/purchase.txt";
    let facts = "Capture the request ID, department and tax-inclusive total. Above TWD 30,000 a second approval is required.";
    atomic_write(&w.path(source).unwrap(), facts.as_bytes()).unwrap();
    for legacy in [Value::Null, json!([])] {
        let args = json!({"path":"09_Operations/PLAN-ORDINARY.md","content":note(json!({"id":"PLAN-ORDINARY","type":"plan","doc_status":"draft","title":"Ordinary plan","language":w.language().unwrap(),"work_packages":legacy}),"# Ordinary plan").unwrap(),"expected_hash":null,"citations":[{"path":source,"sha256":hash(facts.as_bytes())}]});
        assert!(pm_agent::grounding::Packet::prepare(&w, &args).is_ok());
    }
    let draft = |line: &str| json!({"path":path,"content":note(json!({"type":"brd","id":"BRD-PURCHASE","title":"Purchase request","language":w.language().unwrap(),"doc_status":"draft"}),&format!("# Purchase request\n\n{line}")).unwrap(),"citations":[{"path":source,"sha256":hash(facts.as_bytes())}],"expected_hash":null});
    let unsupported = "Finance provides second approval and authorizes rollout.";
    let review = |valid: bool| {
        let mut result = json!({"decision":"needs_clarification","checked_sources":[source],"assessments":[{"unit_id":1,"classification":"structural","rationale":"Heading.","evidence":[]},{"unit_id":2,"classification":"needs_clarification","rationale":"The named approver and rollout lack evidence.","evidence":[]}],"findings":[{"unit_id":2,"reason":"The approval rule does not name a department or authorize rollout."}],"question":"Who can provide the second approval?","body":"Only the threshold is established. Routing remains pending."});
        if valid {
            result["decision"] = json!("supported");
            result["assessments"][1] = json!({"unit_id":2,"classification":"supported","rationale":"The source lists the fields and threshold.","evidence":[{"path":source,"line":1}]});
            result["findings"] = json!([]);
            result["question"] = json!("");
            result["body"] = json!("");
        }
        chat(
            "",
            vec![call(0, "review", "submit_grounding_review", result)],
        )
    };
    let write = |id: &str, line: &str| chat("", vec![call(0, id, "write_draft", draft(line))]);
    let (url, queue, observed, server) = server(vec![
        write("initial", unsupported),
        review(false),
        write("repeat", unsupported),
        review(false),
        write("independent", facts),
        review(true),
        chat("Pending routing.", vec![]),
    ])
    .await;
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let cli = |args: Vec<String>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .arg("chat")
            .args(args);
        async move {
            let o = cmd.output().await.unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
    };
    cli(vec!["Prepare the purchase request draft.".into()]).await;
    assert!(!w.path(path).unwrap().exists());
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let before: Session = store.load(&id).unwrap();
    assert_eq!(before.questions.len(), 1);
    let q = &before.questions[0].path;
    let question = w.read(q).unwrap();
    let before_answers = before.questions[0].answer.clone();
    cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
    let after: Session = store.load(&id).unwrap();
    let saved = w.read(path).unwrap();
    let (meta, body) = pm_agent::workspace::parse_note(&saved).unwrap();
    assert!(body.contains(facts) && !saved.contains("Finance") && !body.contains("rollout"));
    assert_eq!(
        meta["pending_decisions"][0]["question_sha256"],
        hash(question.as_bytes())
    );
    assert_eq!(after.draft_reviews.last().unwrap().packet.candidate, saved);
    assert_eq!(meta["version"], 1);
    assert_eq!(meta["sources"][0]["sha256"], hash(facts.as_bytes()));
    let reopened = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let restored: Session = reopened.load(&id).unwrap();
    for session in [&after, &restored] {
        let open: Vec<_> = session
            .questions
            .iter()
            .filter(|question| question.is_pending())
            .collect();
        assert_eq!(open.len(), 1);
        assert_eq!(&open[0].path, q);
        assert_eq!(open[0].answer, before_answers);
    }
    assert_eq!(after.questions.len(), 1);
    assert_eq!(w.read(q).unwrap(), question);
    assert_eq!(after.draft_reviews.len(), 3);
    assert!(
        !pm_agent::clarification::blockers(&w, path, None, &[])
            .unwrap()
            .is_empty()
    );
    let routing = "05_Backlog/PBI-ROUTING.md";
    let result = pm_agent::clarification::blockers(
        &w,
        routing,
        None,
        &[json!({"path":path,"sha256":hash(saved.as_bytes())})],
    )
    .unwrap();
    assert_eq!(result.len(), 1);
    let routing_text=note(json!({"id":"PBI-ROUTING","type":"pbi","title":"Route for second approval","language":w.language().unwrap(),"doc_status":"draft","delivery_status":"proposed"}), "# Routing\n\nSend to Finance for second approval.").unwrap();
    let dependent = json!({"path":routing,"content":routing_text,"expected_hash":null,"citations":[{"path":path,"sha256":hash(saved.as_bytes())}]});
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "dependent", "write_draft", dependent)]),
        chat("Pending second approver.", vec![]),
    ]);
    cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
    let again: Session = reopened.load(&id).unwrap();
    assert_eq!(again.questions.len(), 1);
    assert_eq!(again.questions[0].path, *q);
    assert_eq!(again.questions[0].answer, before_answers);
    assert_eq!(again.draft_reviews.len(), after.draft_reviews.len());
    assert!(again.history.iter().any(|v| {
        v["content"]
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .is_some_and(|r| {
                r["status"] == "blocked_by_clarification" && r["questions"][0]["path"] == *q
            })
    }));
    assert!(!w.path(routing).unwrap().exists());
    assert_eq!(w.read(q).unwrap(), question);
    for (n, requested) in [json!(3), Value::Null].into_iter().enumerate() {
        let mut update = draft(facts);
        let (mut properties, body) =
            pm_agent::workspace::parse_note(update["content"].as_str().unwrap()).unwrap();
        properties["version"] = requested;
        properties["title"] = json!(format!("Purchase request draft {n}"));
        update["content"] = json!(note(properties, &body).unwrap());
        update["expected_hash"] = json!(hash(w.read(path).unwrap().as_bytes()));
        queue.lock().unwrap().extend([
            chat("", vec![call(0, "update", "write_draft", update)]),
            review(true),
            chat("Updated draft.", vec![]),
        ]);
        cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
        let updated: Session = reopened.load(&id).unwrap();
        let bytes = w.read(path).unwrap();
        assert_eq!(
            updated.draft_reviews.last().unwrap().packet.candidate,
            bytes
        );
        assert_eq!(
            pm_agent::workspace::parse_note(&bytes).unwrap().0["version"],
            n + 2
        );
    }
    // Create a PRD from the pinned, provisional BRD and confirm the exact reviewed bytes.
    let prd_path = "04_Requirements/PRD-PURCHASE.md";
    let parent = w.read(path).unwrap();
    let content = note(json!({"type":"prd","id":"PRD-PURCHASE","title":"Intake fields","version":1,"language":w.language().unwrap(),"parents":["BRD-PURCHASE"],"doc_status":"draft"}),"# Intake fields\n\nCapture the request ID.").unwrap();
    let args = json!({"preview":true,"path":prd_path,"expected_hash":null,"content":content,"citations":[
        {"path":path,"sha256":hash(parent.as_bytes())},{"path":source,"sha256":hash(facts.as_bytes())},{"path":q,"sha256":hash(question.as_bytes())}]});
    let checked = json!({"decision":"supported","checked_sources":[path,source,q],"assessments":assessment_values(&content,source,facts),"findings":[],"question":"","body":""});
    let mut dependent = args.clone();
    dependent["content"] = json!(content.replace(
        "Capture the request ID.",
        "Route requests through the Finance entry point."
    ));
    let mut rejection = checked.clone();
    rejection["decision"] = json!("revise_draft");
    rejection["assessments"][1] = json!({"unit_id":2,"classification":"needs_clarification","rationale":"The entry point is unresolved.","evidence":[]});
    rejection["findings"] =
        json!([{"unit_id":2,"reason":"No source establishes Finance as the entry point."}]);
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "dependent-prd", "write_draft", dependent)]),
        chat(
            "",
            vec![call(
                0,
                "dependent-review",
                "submit_grounding_review",
                rejection,
            )],
        ),
        chat("Routing remains unresolved.", vec![]),
    ]);
    cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
    let rejected: Session = reopened.load(&id).unwrap();
    assert!(rejected.draft_preview.is_none());
    assert!(!w.path(prd_path).unwrap().exists());
    assert_eq!(w.read(q).unwrap(), question);
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "scoped-prd", "write_draft", args)]),
        chat(
            "",
            vec![call(0, "scoped-review", "submit_grounding_review", checked)],
        ),
        chat("Reviewed draft saved.", vec![]),
    ]);
    cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
    let waiting: Session = reopened.load(&id).unwrap();
    let preview = waiting.draft_preview.as_ref().expect("scoped PRD preview");
    let candidate = &waiting.draft_reviews.last().unwrap().packet.candidate;
    assert!(!w.path(prd_path).unwrap().exists());
    for (changed_path, edited) in [
        (path, format!("{parent}\nChanged upstream revision.\n")),
        (source, format!("{facts} Changed source.")),
        (
            q.as_str(),
            question.replace("workflow_status: \"open\"", "workflow_status: \"answered\""),
        ),
    ] {
        let original = w.read(changed_path).unwrap();
        assert_ne!(original, edited);
        atomic_write(&w.path(changed_path).unwrap(), edited.as_bytes()).unwrap();
        let rejected = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .args([
                "chat",
                "--json",
                "--session",
                &id,
                "--apply-draft",
                &preview.id,
            ])
            .output()
            .await
            .unwrap();
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stdout).contains("stale"));
        assert!(!w.path(prd_path).unwrap().exists());
        atomic_write(&w.path(changed_path).unwrap(), original.as_bytes()).unwrap();
    }
    cli(vec![
        "--session".into(),
        id.clone(),
        "--apply-draft".into(),
        preview.id.clone(),
    ])
    .await;
    assert_eq!(&w.read(prd_path).unwrap(), candidate);
    assert_eq!(w.read(q).unwrap(), question);
    // The common BRD remains blocked, but an explicitly sourced whole-package forecast
    // can be reviewed independently. Check the public apply path on stale and current bytes.
    let estimate = "Packaging and audit only. Exclude deployment.\nTypeset estimate: 1/2/3 days.\nAudit estimate: 1 day.\nAudit requires the unresolved business signature.\nWindows: May, June.\nCapacity: Typesetter 3 days; Auditor 2 days.";
    let digest = hash(estimate.as_bytes());
    let asset = format!("01_Sources/Assets/{digest}.md");
    atomic_write(&w.path(&asset).unwrap(), estimate.as_bytes()).unwrap();
    let (mut fixture_meta, fixture_body) = pm_agent::workspace::parse_note(&parent).unwrap();
    fixture_meta["sources"]
        .as_array_mut()
        .unwrap()
        .push(json!({"resource":asset,"sha256":digest}));
    let estimate_parent = note(fixture_meta, &fixture_body).unwrap();
    atomic_write(&w.path(path).unwrap(), estimate_parent.as_bytes()).unwrap();
    let qid = pm_agent::workspace::parse_note(&question).unwrap().0["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let pk = |name: &str, role: &str, status: &str, n: u64| json!({"id":name,"role":role,"scope":"Packaging and audit only.","exceptions":"Exclude deployment.","prerequisite":if status=="open" {"Business signature outstanding"} else {"Typesetting uses confirmed layout only"},"state":status,"after":[],"independent_of":{qid.clone():hash(question.as_bytes())},"estimate":if n==2 {[1000,2000,3000]}else{[1000;3]},"lines":{"scope":1,"estimate":n,"dependency":4,"periods":5,"capacity":6}});
    let sheet = json!({"version":1,"parent":path,"parent_sha256":hash(estimate_parent.as_bytes()),"source":asset,"source_sha256":digest,"periods":[{"id":"May","capacity":{"Typesetter":3000}},{"id":"June","capacity":{"Auditor":2000}}],"packages":[pk("layouts","Typesetter","satisfied",2),pk("audit","Auditor","open",3)]});
    let sheet_file = _dir.path().join("forecast.json");
    std::fs::write(&sheet_file, sheet.to_string()).unwrap();
    let binary = env!("CARGO_BIN_EXE_pm-agent");
    let out = std::process::Command::new(binary)
        .arg("--vault")
        .arg(&w.root)
        .args(["forecast-input", "--file"])
        .arg(&sheet_file)
        .output()
        .unwrap();
    assert!(out.status.success());
    let seen: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(seen["confirmed"], false);
    let receipt = seen["fingerprint"].as_str().unwrap();
    let out = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/reviews/forecast_cli_pty.py"
        ))
        .arg(binary)
        .arg(&w.root)
        .arg(&sheet_file)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body_units = seen["preview"]
        .as_str()
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    let plan_path = "09_Operations/PLAN-PAPER.md";
    let properties = json!({"type":"plan","id":"PLAN-PAPER","language":w.language().unwrap(),"doc_status":"draft","title":"Conditional package forecast","parents":[path],"forecast_version":1,"forecast_input":receipt,"work_packages":seen["work_packages"]});
    let plan_content = note(properties, "# Conditional package forecast").unwrap();
    let plan_args = json!({"preview":true,"path":plan_path,"content":plan_content,"expected_hash":null,"citations":[{"path":path,"sha256":hash(estimate_parent.as_bytes())},{"path":q,"sha256":hash(question.as_bytes())},{"path":asset,"sha256":digest}]});
    let mut lines = vec![1; body_units - 2];
    lines.extend([2, 3, 1, 2, 4, 5, 6, 1, 3, 4, 5, 6]);
    let assessments: Vec<_> = lines.iter().enumerate().map(|(i,n)|json!({"unit_id":i+1,"classification":"supported","rationale":"Operator-confirmed synthetic forecast","evidence":[{"path":asset,"line":n}]})).collect();
    let accepted = json!({"decision":"supported","checked_sources":[path,q,asset,source],"assessments":assessments,"findings":[],"question":"","body":""});
    let mut dependent_plan = plan_args.clone();
    dependent_plan["content"] = json!(format!("{plan_content}\nFinance signs off in period C."));
    queue.lock().unwrap().extend([
        chat(
            "",
            vec![call(0, "dependent-plan", "write_draft", dependent_plan)],
        ),
        chat("No acceptance decision.", vec![]),
    ]);
    cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
    assert!(!w.path(plan_path).unwrap().exists());
    let blocked: Session = reopened.load(&id).unwrap();
    assert!(blocked.draft_preview.is_none());
    assert_eq!(blocked.questions.len(), 1);
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "package", "write_draft", plan_args)]),
        chat(
            "",
            vec![call(
                0,
                "package-check",
                "submit_grounding_review",
                accepted.clone(),
            )],
        ),
        chat("Proposal saved.", vec![]),
    ]);
    cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
    let waiting: Session = reopened.load(&id).unwrap();
    let preview = waiting.draft_preview.unwrap();
    let packet = &waiting.draft_reviews.last().unwrap().packet;
    assert!(!w.path(plan_path).unwrap().exists());
    for exempt in ["unknown", "structural"] {
        let mut mislabeled = accepted.clone();
        mislabeled["assessments"][body_units - 2]["classification"] = json!(exempt);
        let wrong_class = pm_agent::provider::Completion {
            reasoning: String::new(),
            text: String::new(),
            items: vec![],
            usage: None,
            calls: vec![Call {
                execution_id: None,
                id: "check".into(),
                name: "submit_grounding_review".into(),
                arguments: review_wire(mislabeled).to_string(),
            }],
        };
        assert!(
            pm_agent::grounding::parse(packet, &wrong_class)
                .unwrap_err()
                .to_string()
                .contains("Computed forecast rows")
        );
    }
    // First package estimate is line 2. Neither the other package's valid
    // estimate nor a range including both estimates identifies that field.
    for (start, end) in [(6, 6), (3, 3), (2, 3)] {
        let mut wrong_line = accepted.clone();
        wrong_line["assessments"][body_units + 1]["evidence"] =
            json!([{"path":asset,"start_line":start,"end_line":end}]);
        let wire = pm_agent::provider::Completion {
            reasoning: String::new(),
            text: String::new(),
            items: vec![],
            usage: None,
            calls: vec![Call {
                execution_id: None,
                id: "check".into(),
                name: "submit_grounding_review".into(),
                arguments: review_wire(wrong_line).to_string(),
            }],
        };
        assert!(
            pm_agent::grounding::parse(packet, &wire)
                .unwrap_err()
                .to_string()
                .contains("own original line")
        );
    }
    atomic_write(&w.path(&asset).unwrap(), b"Changed capacity.").unwrap();
    let refused = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .arg("--config")
        .arg(&cfg)
        .args(["chat", "--session", &id, "--apply-draft", &preview.id])
        .output()
        .await
        .unwrap();
    assert!(!refused.status.success());
    assert!(!w.path(plan_path).unwrap().exists());
    atomic_write(&w.path(&asset).unwrap(), estimate.as_bytes()).unwrap();
    cli(vec![
        "--session".into(),
        id.clone(),
        "--apply-draft".into(),
        preview.id,
    ])
    .await;
    assert_eq!(w.read(plan_path).unwrap(), packet.candidate);
    assert!(
        packet
            .candidate
            .contains("layouts | Typesetter | May | 2 | 3")
            && packet
                .candidate
                .contains("audit | Auditor | pending | — | —")
    );
    assert!(
        packet.candidate.contains("Packaging and audit only.")
            && packet.candidate.contains("Exclude deployment.")
            && packet.candidate.contains("Business signature outstanding")
    );
    atomic_write(&w.path(path).unwrap(), parent.as_bytes()).unwrap();

    assert_eq!(w.read(q).unwrap(), question);
    let evd = fixture_evidence(&w, source, facts).await;
    let req_path = "04_Requirements/REQ-PURCHASE.md";
    let pbi_path = "05_Backlog/PBI-PURCHASE.md";
    for (target, fields, direct, quote, reject) in [
        (
            req_path,
            json!({"type":"requirement","id":"REQ-PURCHASE","evidence":["EVD-REG"],"parents":["PRD-PURCHASE"],"requirement_kind":"FR"}),
            prd_path,
            "Route intake via the unconfirmed Finance entry point.",
            true,
        ),
        (
            req_path,
            json!({"type":"requirement","id":"REQ-PURCHASE","evidence":["EVD-REG"],"parents":["PRD-PURCHASE"],"requirement_kind":"FR"}),
            prd_path,
            "Capture the request ID.",
            false,
        ),
        (
            "08_Verification/Cases/TC-REQ-ONLY.md",
            json!({"type":"testcase","id":"TC-REQ-ONLY","covers_ac":[],"requirements":["REQ-PURCHASE"],"workflow_status":"draft"}),
            req_path,
            "Capture a request and verify its original ID is retained.",
            false,
        ),
        (
            pbi_path,
            json!({"type":"pbi","id":"PBI-PURCHASE","parents":["PRD-PURCHASE"],"satisfies":["REQ-PURCHASE"],"work_type":"feature","delivery_status":"proposed"}),
            req_path,
            "AC-01: The request ID is captured.",
            false,
        ),
        (
            "08_Verification/Cases/TC-PURCHASE.md",
            json!({"type":"testcase","id":"TC-PURCHASE","covers_ac":["PBI-PURCHASE#AC-01"],"requirements":["REQ-PURCHASE"],"workflow_status":"draft"}),
            req_path,
            "Given a request, capture it and verify that its original ID is retained.",
            false,
        ),
    ] {
        let mut properties = fields;
        properties["title"] = json!("Intake");
        properties["language"] = json!(w.language().unwrap());
        properties["doc_status"] = json!("draft");
        properties["version"] = json!(1);
        let content = note(properties, &format!("# Intake\n\n{quote}")).unwrap();
        let mut paths = vec![source, path, prd_path, q.as_str(), evd];
        if direct == req_path {
            paths.push(req_path);
        }
        if target.ends_with("TC-PURCHASE.md") {
            paths.push(pbi_path);
        }
        let citations: Vec<_> = paths
            .iter()
            .map(|p| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())}))
            .collect();
        let args =
            json!({"path":target,"expected_hash":null,"content":content,"citations":citations});
        let mut result = json!({"decision":"supported","checked_sources":paths,"assessments":assessment_values(&content,source,facts),"findings":[],"question":"","body":""});
        if reject {
            result["decision"] = json!("revise_draft");
            result["assessments"][1] = json!({"unit_id":2,"classification":"needs_clarification","rationale":"Entry point is not established.","evidence":[]});
            result["findings"] = json!([{"unit_id":2,"reason":"No support for this routing."}]);
        }
        if target.ends_with("TC-PURCHASE.md") {
            let original = w.read(pbi_path).unwrap();
            let mut stale = args.clone();
            stale["citations"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|v| v["path"] == pbi_path)
                .unwrap()["sha256"] = json!("0".repeat(64));
            queue.lock().unwrap().extend([
                chat("", vec![call(0, "stale-pbi", "write_draft", stale)]),
                chat("Reread the PBI.", vec![]),
            ]);
            cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
            assert!(!w.path(target).unwrap().exists());
            for (pbi, candidate) in [
                (original.clone(), content.replace("AC-01", "AC-99")),
                (
                    original.replace("satisfies: [\"REQ-PURCHASE\"]", "satisfies: []"),
                    content.clone(),
                ),
            ] {
                assert!(pbi != original || candidate != content);
                atomic_write(&w.path(pbi_path).unwrap(), pbi.as_bytes()).unwrap();
                let mut bad = args.clone();
                bad["content"] = json!(candidate);
                for pin in bad["citations"].as_array_mut().unwrap() {
                    if pin["path"] == pbi_path {
                        pin["sha256"] = json!(hash(pbi.as_bytes()));
                    }
                }
                queue.lock().unwrap().extend([
                    chat("", vec![call(0, "invalid-design", "write_draft", bad)]),
                    chat("Needs correction.", vec![]),
                ]);
                cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
                assert!(!w.path(target).unwrap().exists());
                atomic_write(&w.path(pbi_path).unwrap(), original.as_bytes()).unwrap();
            }
        }
        queue.lock().unwrap().extend([
            chat("", vec![call(0, "design", "write_draft", args)]),
            chat(
                "",
                vec![call(0, "verify-design", "submit_grounding_review", result)],
            ),
            chat("Pending routing is unchanged.", vec![]),
        ]);
        cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
        assert_eq!(w.path(target).unwrap().exists(), !reject);
        let session: Session = reopened.load(&id).unwrap();
        let observation = session.draft_reviews.last().unwrap();
        assert_eq!(observation.packet.path, target);
        if !reject {
            assert_eq!(w.read(target).unwrap(), observation.packet.candidate);
            assert_eq!(
                workspace::parse_note(&observation.packet.candidate)
                    .unwrap()
                    .0["pending_decisions"][0]["affected_path"],
                path
            );
        }
        assert_eq!(w.read(q).unwrap(), question);
    }
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .args(["pm", "coverage"])
        .output()
        .await
        .unwrap();
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(data["coverage"].as_array().unwrap().iter().any(|row| {
        row["requirement"] == "REQ-PURCHASE"
            && row["cases"]
                .as_array()
                .unwrap()
                .contains(&json!("TC-PURCHASE"))
    }));
    let row = data["coverage"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requirement"] == "REQ-PURCHASE")
        .unwrap();
    assert!(
        row["cases"]
            .as_array()
            .unwrap()
            .contains(&json!("TC-REQ-ONLY"))
    );
    assert_eq!(
        row["acceptance_criteria"]["PBI-PURCHASE"]["AC-01"],
        json!(["TC-PURCHASE"])
    );
    std::fs::remove_file(w.path("08_Verification/Cases/TC-REQ-ONLY.md").unwrap()).unwrap();
    std::fs::remove_file(w.path("08_Verification/Cases/TC-PURCHASE.md").unwrap()).unwrap();
    std::fs::remove_file(w.path(pbi_path).unwrap()).unwrap();
    std::fs::remove_file(w.path(req_path).unwrap()).unwrap();
    // Subsequent checks below exercise a separate BRD update in the original state.
    std::fs::remove_file(w.path(prd_path).unwrap()).unwrap();
    // A second, explicitly confirmed synthetic decision, independent of the open approver.
    let resolved_id = "QUESTION-PURCHASE-REFERENCE";
    let resolved_path = format!("07_Decisions/{resolved_id}.md");
    let args = json!({"question":"Which field identifies the request?", "blocking_scope":"records", "affected_paths":[path]});
    let meta = pm_agent::clarification::ask_metadata(&w, &args, resolved_id, &id).unwrap();
    let body = "# Reference field";
    atomic_write(
        &w.path(&resolved_path).unwrap(),
        note(meta, body).unwrap().as_bytes(),
    )
    .unwrap();
    let fact = "Display the request reference.";
    let capture = "01_Sources/Assets/USER-test-reference.txt";
    atomic_write(&w.path(capture).unwrap(), fact.as_bytes()).unwrap();
    pm_agent::clarification::record_answer(&w, &resolved_path, &id, capture).unwrap();
    // Construct the persisted consolidated conclusion fixture using the actual question basis.
    let summary = format!(
        "{}<!-- decision:{resolved_id} -->\n{fact}\n<!-- end:{resolved_id} -->\n\nStill pending: approval routing.\n{fact}",
        "context\n".repeat(11)
    );
    let digest = hash(summary.as_bytes());
    let asset = format!("01_Sources/Assets/CLARIFICATION-{digest}.md");
    atomic_write(&w.path(&asset).unwrap(), summary.as_bytes()).unwrap();
    let (mut meta, body) = workspace::parse_note(&w.read(&resolved_path).unwrap()).unwrap();
    meta["answer_path"] = json!(asset);
    meta["answer_sha256"] = json!(digest);
    meta["workflow_status"] = json!("resolved");
    meta["resolution"] = json!(format!("{asset}#{resolved_id}"));
    meta["resolution_at"] = meta["answer_received_at"].clone();
    let resolved = note(meta, &body).unwrap();
    atomic_write(&w.path(&resolved_path).unwrap(), resolved.as_bytes()).unwrap();
    let mut update = draft(fact);
    update["expected_hash"] = json!(hash(w.read(path).unwrap().as_bytes()));
    update["citations"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":resolved_path,"sha256":hash(resolved.as_bytes())}));
    let marker = format!("resolution: \"{asset}#{resolved_id}\"");
    let content = note(json!({"type":"brd","id":"BRD-PURCHASE","title":"Purchase request","language":w.language().unwrap(),"doc_status":"draft"}), &format!("# Purchase request\n\n{fact}\nThe reference decision is recorded.")).unwrap();
    update["content"] = json!(content);
    let checked = json!({"decision":"supported","checked_sources":[source,asset,resolved_path],"assessments":[
        {"unit_id":1,"classification":"structural","rationale":"Heading.","evidence":[]},
        {"unit_id":2,"classification":"supported","rationale":"Explicit confirmed decision.","evidence":[{"path":asset,"line":13}]},
        {"unit_id":3,"classification":"supported","rationale":"Exact resolution locator.","evidence":[{"path":resolved_path,"line":fixture_line(&resolved,&marker)}]}
    ],"findings":[],"question":"","body":""});
    let mut malformed = checked.clone();
    malformed["assessments"][1]["evidence"] = json!([{"path":asset,"start_line":12,"end_line":14}]);
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "reference", "write_draft", update)]),
        chat(
            "",
            vec![call(0, "marker", "submit_grounding_review", malformed)],
        ),
        chat(
            "",
            vec![call(0, "check", "submit_grounding_review", checked.clone())],
        ),
        chat("Reference decision saved.", vec![]),
    ]);
    cli(vec!["--session".into(), id.clone(), "--independent".into()]).await;
    assert!(w.read(path).unwrap().contains(fact));
    assert_eq!(w.read(q).unwrap(), question);
    assert_eq!(w.read(&resolved_path).unwrap(), resolved);
    let final_session: Session = reopened.load(&id).unwrap();
    let previous = &final_session.draft_reviews[final_session.draft_reviews.len() - 2];
    assert!(
        previous
            .error
            .as_ref()
            .is_some_and(|e| e.contains("unit 2 source") && e.contains("allowed lines 13-13"))
    );
    assert_eq!(
        previous.packet_sha256,
        final_session.draft_reviews.last().unwrap().packet_sha256
    );
    let requests = observed.lock().unwrap().clone();
    let correction = requests
        .iter()
        .find_map(|r| {
            r["messages"][1]["content"]
                .as_str()
                .filter(|s| s.contains("allowed lines 13-13"))
        })
        .expect("decision repair feedback");
    assert!(
        correction.contains("Prior non-decision locators")
            && correction.contains("physical line")
            && correction.contains(&format!("[3,3,{0},{0}]", fixture_line(&resolved, &marker)))
    );
    assert!(!correction.contains("[2,2,12,14]"));
    let packet = &final_session.draft_reviews.last().unwrap().packet;
    let heading = fixture_line(&resolved, "# Reference field");
    for (quoted_path, start, end) in [
        (&asset, 12, 14),
        (&asset, 13, 16), // Verified decision plus a pending neighbor.
        (&asset, 16, 16),
        (&asset, 17, 17), // Identical text outside the verified decision.
        (&resolved_path, heading, heading),
    ] {
        let mut wire = checked.clone();
        wire["assessments"][1]["evidence"] =
            json!([{"path":quoted_path,"start_line":start,"end_line":end}]);
        let review = pm_agent::provider::Completion {
            reasoning: String::new(),
            text: String::new(),
            items: vec![],
            usage: None,
            calls: vec![Call {
                execution_id: None,
                id: "check".into(),
                name: "submit_grounding_review".into(),
                arguments: review_wire(wire).to_string(),
            }],
        };
        let error = pm_agent::grounding::parse(packet, &review).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("independent of any pending question")
        );
    }
    server.abort();
}

#[tokio::test]
async fn native_chat_pairs_provisional_write_with_later_or_immediate_gate() {
    for later in [true, false] {
        let (_dir, w) = fixture();
        delivery_focus(&w);
        let path = "04_Requirements/BRD-INTAKE.md";
        let source = "01_Sources/Assets/intake.txt";
        let fact = "Capture request ID, department and tax-inclusive total.";
        atomic_write(&w.path(source).unwrap(), fact.as_bytes()).unwrap();
        let content=note(json!({"id":"BRD-INTAKE","type":"brd","title":"Intake","language":w.language().unwrap(),"doc_status":"draft"}),&format!("# Intake\n\n{fact}")).unwrap();
        let target = if later {
            "06_Delivery/Release.md"
        } else {
            path
        };
        let ask = json!({"question":"Who authorizes this stage?","body":"The approval role is missing.","decision_impact":"decision","decision_timing":if later {"later_gate"} else {"current"},"blocking_scope":"records","affected_paths":[target]});
        let write = json!({"path":path,"content":content,"expected_hash":null,"citations":[{"path":source,"sha256":hash(fact.as_bytes())}]});
        let mut responses = vec![chat(
            "",
            vec![
                call(0, "write", "write_draft", write),
                call(1, "ask", "ask_clarification", ask),
            ],
        )];
        if later {
            responses.extend([
                supported_review(source, &content, fact),
                chat("Draft saved.", vec![]),
            ]);
        }
        let (url, _, _, server) = server(responses).await;
        let cfg = w.path(".pm-agent/config.toml").unwrap();
        atomic_write(
            &cfg,
            toml::to_string(&config(url, Protocol::ChatCompletions))
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let o = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .args(["chat", "--json", "Prepare provisional intake scope."])
            .output()
            .await
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let s: Session = store.load(&store.sessions().unwrap()[0].0).unwrap();
        assert_eq!(s.questions.len(), 1);
        assert_eq!(w.path(path).unwrap().exists(), later, "{:?}", s.error);
        assert_eq!(
            s.status,
            if later {
                Status::Completed
            } else {
                Status::WaitingClarification
            }
        );
        assert_eq!(s.draft_reviews.len(), usize::from(later));
        assert_eq!(
            pm_agent::clarification::blockers(&w, target, None, &[]).unwrap()[0].path,
            s.questions[0].path
        );
        let events = String::from_utf8(o.stdout).unwrap();
        assert_eq!(
            events
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .any(|e| e["status"] == "waiting_clarification"),
            !later
        );
        server.abort();
    }
}

#[tokio::test]
async fn grounding_repair_reopens_only_with_the_exact_completed_response() {
    check_repair_replay(Protocol::ChatCompletions).await;
}

#[tokio::test]
async fn strict_responses_repair_replay_after_opt_out() {
    check_repair_replay(Protocol::Responses).await;
}

async fn check_repair_replay(protocol: Protocol) {
    let (_dir, w) = fixture();
    let strict = protocol == Protocol::Responses;
    if strict {
        delivery_focus(&w);
    }
    let args = grounding_args(
        &w,
        "Integer durations from 1 through 7 are valid.\nOne.\nTwo.\nThree.",
    );
    let packet = pm_agent::grounding::Packet::prepare(&w, &args).unwrap();
    let src = "01_Sources/Assets/grounding.txt";
    let mut valid = json!({"decision":"supported","checked_sources":[src],"assessments":assessment_values(&packet.candidate,src,&w.read(src).unwrap()),"findings":[],"question":"","body":""});
    if strict {
        valid["decision_impact"] = Value::Null;
    }
    let mut invalid = valid.clone();
    invalid["assessments"][4]["unit_id_extra"] = json!(true);
    let answer = |text: &str, calls| {
        if strict {
            fixture_reply(&protocol, text, calls)
        } else {
            budget_chat(text, calls, json!({"total_tokens":10}))
        }
    };
    let (url, _, requests, task) = server(vec![
        answer("", vec![call(0, "write", "write_draft", args)]),
        answer(
            "",
            vec![call(0, "first", "submit_grounding_review", invalid)],
        ),
        answer(
            "",
            vec![call(0, "second", "submit_grounding_review", valid)],
        ),
        answer("Done.", vec![]),
    ])
    .await;
    let mut cfg = config(url, protocol);
    cfg.session_limits.max_total_tokens = Some(15);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Prepare the PRD.").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::LimitReached, "{:?}", s.error);
    assert_eq!(requests.lock().unwrap().len(), 2);
    assert!(!w.path(&packet.path).unwrap().exists());
    drop(rt);
    cfg.session_limits.max_total_tokens = Some(25);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let paused: Session = rt.store.load(&s.id).unwrap();
    for change in ["scope", "steering", "packet", "response", "same_defect"] {
        let mut state = serde_json::to_value(&paused).unwrap();
        let first = &mut state["draft_reviews"][0];
        match change {
            "scope" => first["execution_scopes"] = json!([{"question":"other"}]),
            "packet" => first["packet"]["candidate"] = json!("Altered candidate"),
            "response" => first["response"]["calls"][0]["arguments"] = json!("{}"),
            "same_defect" => {
                let original = &mut first["response"]["calls"][0]["arguments"];
                *original = json!(
                    original
                        .as_str()
                        .unwrap()
                        .replace("unit_id_extra", "different")
                );
            }
            _ => {
                state["steering"] = json!([{"correction_id":"later","turn_id":"next","received_at":"2026-12-01T00:00:00Z","sha256":hash(b"correction"),"requests_before_correction":2,"superseded_calls":[],"superseded_preview":null}])
            }
        }
        rt.store.save(&paused.id, &state).unwrap();
        let mut changed: Session = rt.store.load(&paused.id).unwrap();
        changed.request_continue();
        rt.run(&mut changed, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(
            changed.status,
            Status::Failed,
            "{change}: {:?}",
            changed.error
        );
        assert_eq!(requests.lock().unwrap().len(), 2, "{change}");
        assert!(!w.path(&packet.path).unwrap().exists());
    }
    rt.save(&paused).unwrap();
    let mut s: Session = rt.store.load(&paused.id).unwrap();
    s.request_continue();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::LimitReached, "{:?}", s.error);
    assert_eq!(requests.lock().unwrap().len(), 3);
    assert!(!w.path(&packet.path).unwrap().exists());
    drop(rt);
    if strict {
        cfg.providers
            .get_mut(&cfg.provider)
            .unwrap()
            .strict_grounding_review = false;
        assert!(
            s.draft_reviews[0]
                .error
                .as_ref()
                .unwrap()
                .contains("indices [4]")
        );
    }
    cfg.session_limits.max_total_tokens = Some(60);
    let rt = Runtime::open(w.clone(), cfg).await.unwrap();
    let checkpoint: Session = rt.store.load(&s.id).unwrap();
    let mut changed = checkpoint.clone();
    changed.draft_reviews[1].response = changed.draft_reviews[0].response.clone();
    rt.save(&changed).unwrap();
    let mut changed: Session = rt.store.load(&s.id).unwrap();
    changed.request_continue();
    rt.run(&mut changed, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert!(
        !w.path(&packet.path).unwrap().exists(),
        "Reused a receipt inconsistent with its saved wire response"
    );
    assert_eq!(requests.lock().unwrap().len(), 3);
    rt.save(&checkpoint).unwrap();
    let mut exact: Session = rt.store.load(&s.id).unwrap();
    exact.request_continue();
    rt.run(&mut exact, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(exact.status, Status::Completed, "{:?}", exact.error);
    assert_eq!(w.read(&packet.path).unwrap(), packet.candidate);
    assert_eq!(exact.draft_reviews.len(), 2);
    assert_eq!(requests.lock().unwrap().len(), 4);
    task.abort();
}

#[tokio::test]
async fn public_chat_repairs_only_verified_contract_conflicts_once() {
    for variant in [
        "assessment_shape",
        "assessment_transport",
        "assessment_twice",
        "assessment_then_roster",
        "assessment_missing_support",
        "assessment_bad_span",
        "assessment_pending",
        "assessment_extra_and_missing",
        "consistent",
        "roster",
        "bad_roster_twice",
        "bad_quote_roster",
        "mixed_decision",
        "disposition",
        "invalid_revision",
        "stale_scope",
        "twice",
        "real_gap",
        "invalid_prerequisite",
        "double_role",
        "invalid_quote",
        "invalid_range",
        "unexpected_field",
        "missing_impact",
        "operator_scope",
        "blank_reason",
        "mixed_unit",
        "incidental_prerequisite",
        "missing_source",
    ] {
        let (_dir, w) = fixture();
        delivery_focus(&w);
        let mut args = grounding_args(
            &w,
            "Timeout behavior is unknown.\nThe numeric baseline is unknown.",
        );
        args["path"] = json!("04_Requirements/BRD-GROUND.md");
        args["content"]=json!(note(json!({"id":"BRD-GROUND","type":"brd","title":"Grounding fixture","doc_status":"draft","language":w.language().unwrap()}),"# Grounding fixture\n\nTimeout behavior is unknown.\nThe numeric baseline is unknown.").unwrap());
        if matches!(
            variant,
            "mixed_decision" | "disposition" | "invalid_revision"
        ) {
            args["content"]=json!(note(json!({"id":"BRD-GROUND","type":"brd","title":"Grounding fixture","doc_status":"draft","language":w.language().unwrap()}),"# Grounding fixture\n\nNo prerequisites exist.\nRefunds require manager approval.").unwrap());
        }
        if variant.starts_with("assessment_") {
            let (meta, _) = workspace::parse_note(args["content"].as_str().unwrap()).unwrap();
            let lines = (1..=9)
                .map(|n| format!("Case {n}: integer durations from 1 through 7 are valid."))
                .collect::<Vec<_>>();
            args["content"] = json!(
                note(
                    meta,
                    &format!("# Grounding fixture\n\n{}", lines.join("\n"))
                )
                .unwrap()
            );
        }
        let packet = pm_agent::grounding::Packet::prepare(&w, &args).unwrap();
        let path = w.path(&packet.path).unwrap();
        let mut conflict = json!({
            "decision":"needs_clarification","decision_impact":"decision","checked_sources":["01_Sources/Assets/grounding.txt"],
            "assessments":[{"unit_id":1,"classification":"structural","rationale":"Heading.","evidence":[]},{"unit_id":2,"classification":"unknown","rationale":"Explicitly pending.","evidence":[]},{"unit_id":3,"classification":"unknown","rationale":"Open baseline.","evidence":[]}],
            "findings":[{"unit_id":2,"reason":"Timeout pending.","question":"Which measurements apply?","decision_impact":"decision"},{"unit_id":3,"reason":"Baseline pending.","question":"Which measurements apply?","decision_impact":"decision"}],
            "question":"Which measurements apply?","body":"Missing figures."
        });
        if variant == "invalid_range" {
            conflict["assessments"][1]["evidence"] =
                json!([{"path":"01_Sources/Assets/grounding.txt","start_line":1,"end_line":99999}]);
        }
        if variant == "invalid_quote" {
            conflict["assessments"][1]["evidence"] = json!([{"path":"01_Sources/Assets/grounding.txt","quote":"Nonexistent source statement."}]);
        }
        let finding = &mut conflict["findings"][1];
        match variant {
            "invalid_prerequisite" | "incidental_prerequisite" => {
                finding.as_object_mut().unwrap().remove("question");
                finding["deferred_until"] = json!("Nonexistent prerequisite?");
                if variant == "incidental_prerequisite" {
                    finding["decision_impact"] = json!("incidental_management");
                }
            }
            "double_role" => finding["deferred_until"] = json!("Which measurements apply?"),
            "unexpected_field" => finding["claim"] = json!("Unexpected text"),
            "missing_impact" => {
                finding.as_object_mut().unwrap().remove("decision_impact");
            }
            "operator_scope" => finding["decision_impact"] = json!("operator_requested"),
            "blank_reason" => finding["reason"] = json!(" "),
            "mixed_unit" => finding["unit_id"] = json!(1),
            "missing_source" => conflict["checked_sources"] = json!([2]),
            _ => {}
        }
        let mut second = conflict.clone();
        if variant == "consistent" {
            second.as_object_mut().unwrap().remove("decision_impact");
            second["decision"] = json!("supported");
            second["findings"] = json!([]);
            second["question"] = json!("");
            second["body"] = json!("");
        } else if variant == "real_gap" {
            for i in [1, 2] {
                second["assessments"][i]["classification"] = json!("needs_clarification");
            }
        }
        if matches!(
            variant,
            "roster" | "bad_roster_twice" | "bad_quote_roster" | "stale_scope"
        ) {
            conflict.as_object_mut().unwrap().remove("decision_impact");
            conflict["decision"] = json!("supported");
            conflict["findings"] = json!([]);
            conflict["question"] = json!("");
            conflict["body"] = json!("");
            conflict["checked_sources"] = json!([2]);
            if variant == "bad_quote_roster" {
                conflict["assessments"][1]["evidence"] =
                    json!([{"source_id":1,"start_line":2,"end_line":1}]);
            }
            second = conflict.clone();
            if variant == "roster" {
                second["checked_sources"] = json!([1]);
            }
        }
        if matches!(
            variant,
            "mixed_decision" | "disposition" | "invalid_revision"
        ) {
            for n in [1, 2] {
                conflict["assessments"][n]["classification"] = json!("needs_clarification");
            }
            conflict["question"] = json!("Who approves refunds?");
            conflict["body"] = json!("Refund authorization changes the BRD rule.");
            conflict["findings"] = json!([
                {"decision_impact":"wording","unit_id":2,"reason":"No stated prerequisites does not imply none."},
                {"decision_impact":"decision","unit_id":3,"question":"Who approves refunds?","reason":"Refund authorization changes the BRD rule."}]);
            second = conflict.clone();
            if variant != "mixed_decision" {
                conflict.as_object_mut().unwrap().remove("decision_impact");
                conflict["decision"] = json!("revise_draft");
                conflict["question"] = json!("");
                conflict["body"] = json!("");
                conflict["findings"][1]
                    .as_object_mut()
                    .unwrap()
                    .remove("question");
                if variant == "invalid_revision" {
                    conflict["findings"][1]["deferred_until"] = json!("Unknown?");
                }
            }
        }
        if variant.starts_with("assessment_") {
            let src = "01_Sources/Assets/grounding.txt";
            second = json!({"decision":"supported","checked_sources":[src],"assessments":assessment_values(&packet.candidate,src,&w.read(src).unwrap()),"findings":[],"question":"","body":""});
            conflict = second.clone();
            conflict["assessments"][9]["findings_placeholder"] = json!("PRIVATE_REJECTED_TEXT");
            match variant {
                "assessment_twice" => second = conflict.clone(),
                "assessment_then_roster" => {
                    second = review_wire(second);
                    second["checked_sources"] = json!([2]);
                }
                "assessment_missing_support" => conflict["assessments"][1]["evidence"] = json!([]),
                "assessment_bad_span" => {
                    conflict["assessments"][2]["evidence"][0]["end_line"] = json!(200)
                }
                "assessment_pending" => {
                    conflict["assessments"][3]["classification"] = json!("needs_clarification")
                }
                "assessment_extra_and_missing" => {
                    conflict["assessments"][1]
                        .as_object_mut()
                        .unwrap()
                        .remove("rationale");
                }
                _ => {}
            }
        }
        let review =
            |name: &str, value| chat("", vec![call(0, name, "submit_grounding_review", value)]);
        let (url, _, requests, task) = server(vec![
            chat("", vec![call(0, "draft", "write_draft", args)]),
            review("initial", conflict),
            if variant == "assessment_transport" {
                "data: broken-provider-frame\n\n".into()
            } else {
                review("repair", second)
            },
            chat("Finished.", vec![]),
        ])
        .await;
        let cfg = w.path(".pm-agent/config.toml").unwrap();
        atomic_write(
            &cfg,
            toml::to_string(&config(url, Protocol::ChatCompletions))
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let run = |args: Vec<String>| {
            let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
            cmd.arg("--vault")
                .arg(&w.root)
                .arg("--config")
                .arg(&cfg)
                .arg("chat")
                .args(args);
            async move { cmd.output().await.unwrap() }
        };
        let out = run(vec!["Prepare a provisional BRD.".into()]).await;
        let db = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let s: Session = db.load(&db.sessions().unwrap()[0].0).unwrap();
        let req = requests.lock().unwrap().clone();
        let repaired = matches!(
            variant,
            "assessment_shape"
                | "assessment_transport"
                | "assessment_twice"
                | "assessment_then_roster"
                | "consistent"
                | "twice"
                | "real_gap"
                | "roster"
                | "bad_roster_twice"
                | "stale_scope"
                | "disposition"
        );
        let saves = matches!(variant, "assessment_shape" | "consistent" | "roster");
        let asks = matches!(variant, "mixed_decision" | "disposition" | "real_gap");
        let packet_json: Value =
            serde_json::from_str(req[1]["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(packet_json["sources"][0]["source_id"], 1);
        assert!(packet_json["sources"][0].get("content").is_none());
        assert!(
            packet_json["sources"][0]["numbered_lines"]
                .as_str()
                .unwrap()
                .starts_with("1: ")
        );
        assert_eq!(
            s.draft_reviews.len(),
            if repaired { 2 } else { 1 },
            "{variant}: {:?}",
            s.error
        );
        assert_eq!(
            req.len(),
            if saves {
                4
            } else if repaired {
                3
            } else {
                2
            },
            "{variant}: {:?}",
            s.error
        );
        if !repaired && !asks {
            assert!(!out.status.success(), "{variant}");
            assert_eq!(s.status, Status::Failed, "{variant}");
            if variant == "invalid_prerequisite" {
                assert!(
                    s.error
                        .as_deref()
                        .unwrap()
                        .contains("deferred_until must match"),
                    "{:?}",
                    s.error
                );
                // A pre-fix session could have persisted the contradictory
                // unit IDs before checking this invalid prerequisite.
                let mut old = serde_json::to_value(&s).unwrap();
                old["draft_reviews"][0]["conflicting_units"] = json!([2, 3]);
                db.save(&s.id, &old).unwrap();
                let resumed = run(vec!["--session".into(), s.id.clone()]).await;
                assert!(!resumed.status.success());
                assert_eq!(requests.lock().unwrap().len(), 2);
                let after: Session = db.load(&s.id).unwrap();
                assert!(
                    after
                        .error
                        .as_deref()
                        .unwrap()
                        .contains("ineligible for repair")
                );
            }
        }
        if repaired {
            assert_eq!(req[1]["messages"][0], req[2]["messages"][0]);
            assert_eq!(req[1]["messages"][1], req[2]["messages"][2]);
            assert!(
                req[2]["messages"][1]["content"]
                    .as_str()
                    .unwrap()
                    .contains("contract repair")
            );
            assert_eq!(req[1]["tools"], req[2]["tools"]);
            assert_eq!(
                s.draft_reviews[0].packet_sha256,
                s.draft_reviews[1].packet_sha256
            );
        }
        if variant == "assessment_shape" {
            use pm_agent::grounding::ReviewOutcome;
            let [first, retry] = &s.draft_reviews[..] else {
                panic!("Expected a full re-review")
            };
            assert_eq!(first.outcome, Some(ReviewOutcome::InvalidResponse));
            assert!(first.review.is_none());
            assert!(
                first
                    .response
                    .as_ref()
                    .unwrap()
                    .to_string()
                    .contains("findings_placeholder")
            );
            assert!(!req[2].to_string().contains("PRIVATE_REJECTED_TEXT"));
            assert_eq!(retry.request_number, first.request_number + 1);
            assert_eq!(retry.outcome, Some(ReviewOutcome::Supported));
            assert_eq!(retry.candidate_sha256, first.candidate_sha256);
        }
        if saves {
            assert!(out.status.success());
            assert_eq!(std::fs::read(&path).unwrap(), packet.candidate.as_bytes());
        } else {
            assert!(!path.exists());
        }
        if asks {
            assert_eq!(s.status, Status::WaitingClarification, "{:?}", s.error);
            assert_eq!(s.questions.len(), 1);
        } else {
            assert!(s.questions.is_empty());
        }
        if matches!(variant, "mixed_decision" | "disposition") {
            assert_eq!(s.questions[0].question, "Who approves refunds?");
            assert!(
                w.read(&s.questions[0].path)
                    .unwrap()
                    .contains("04_Requirements/BRD-GROUND.md")
            );
        }
        if variant == "stale_scope" {
            // Recover the checkpoint just before a retry, with a mismatching scope binding.
            let mut old = serde_json::to_value(&s).unwrap();
            old["draft_reviews"].as_array_mut().unwrap().pop();
            old["draft_reviews"][0]["execution_scopes"] = json!([{"question":"stale"}]);
            db.save(&s.id, &old).unwrap();
            let resumed = run(vec!["--session".into(), s.id.clone()]).await;
            assert!(!resumed.status.success());
            assert_eq!(requests.lock().unwrap().len(), 3);
            assert!(!path.exists());
        }
        if matches!(
            variant,
            "twice"
                | "assessment_transport"
                | "bad_roster_twice"
                | "assessment_twice"
                | "assessment_then_roster"
        ) {
            if variant == "assessment_transport" {
                assert_eq!(
                    s.draft_reviews[1].outcome,
                    Some(pm_agent::grounding::ReviewOutcome::ProviderFailure)
                );
            }
            assert!(!out.status.success());
            let again = run(vec!["--session".into(), s.id.clone()]).await;
            assert!(!again.status.success());
            assert_eq!(requests.lock().unwrap().len(), 3);
            assert!(!path.exists());
        }
        task.abort();
    }
}

#[tokio::test]
async fn brownfield_receipt_test_design_round() {
    let (_dir, w) = fixture();
    let source = "01_Sources/Assets/receipt-brief.md";
    let req = "04_Requirements/REQ-PRINT.md";
    let pbi = "05_Backlog/PBI-PRINT.md";
    let tc = "08_Verification/Cases/TC-PRINT.md";
    let facts = "Print and reprint booking BK-0138 with its existing number, room A and time 14:00. For a legacy booking without a number, the confirmed paper decision is to display 未編號 without allocating or backfilling an ID. Preserve its room and time. No representative data or environment is available. The online entry point is undecided.";
    let save = |path, text: &str| atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap();
    save(source, facts);
    let evd = fixture_evidence(&w, source, facts).await;
    save(
        req,
        &note(
            json!({"type":"requirement","id":"REQ-PRINT","title":"Paper receipt","version":1,"evidence":["EVD-REG"]}),
            facts,
        )
        .unwrap(),
    );
    let backlog = note(json!({"type":"pbi","id":"PBI-PRINT","title":"Paper receipt","doc_status":"draft","language":w.language().unwrap(),"satisfies":[req],"delivery_status":"proposed"}),
        "# Receipt backlog\n\nAC-01: First print retains the existing number.\nAC-02: Reprint retains the number, room and time.\nAC-03: Legacy prints preserve missing identity.\nAC-04: Online entry point awaits a decision.").unwrap();
    let backlog_args = json!({"path":pbi,"expected_hash":null,"content":backlog,"citations":[{"path":evd,"sha256":hash(w.read(evd).unwrap().as_bytes())},{"path":req,"sha256":hash(w.read(req).unwrap().as_bytes())},{"path":source,"sha256":hash(facts.as_bytes())}]});
    let planned_pbi = pm_agent::grounding::Packet::prepare(&w, &backlog_args).unwrap();
    let unrelated = "05_Backlog/PBI-INVENTORY.md";
    let inventory = note(
        json!({"id":"PBI-INVENTORY","type":"pbi","title":"Inventory spike","work_type":"spike","delivery_status":"proposed"}),
        "AC-01: Identify the existing inventory data source.",
    ).unwrap();
    save(unrelated, &inventory);
    let body = "# Receipt design\n\nGiven BK-0138 in room A at 14:00, print the receipt; expect BK-0138, room A and 14:00.\nReprint the same booking; compare both copies and the record. Expect identical numbers, room and time.\nGiven a legacy booking with no number, note its room and time. Print and reprint; expect 未編號 on both copies, unchanged room and time, and no number allocated or written back.\nExecution pending: representative data and an environment are required before running these steps.";
    let content = note(json!({"id":"TC-PRINT","type":"testcase","title":"Paper receipt","language":w.language().unwrap(),"doc_status":"draft","workflow_status":"draft","requirements":[req],"covers_ac":["PBI-PRINT#AC-01","PBI-PRINT#AC-02","PBI-PRINT#AC-03"]}), body).unwrap();
    let paths = [source, req, pbi, evd];
    let pins: Vec<_> = paths
        .iter()
        .map(|p| json!({"path":p,"sha256":if *p==pbi {planned_pbi.candidate_sha256.clone()} else {hash(w.read(p).unwrap().as_bytes())}}))
        .collect();
    let args = json!({"path":tc,"expected_hash":null,"content":content,"citations":pins});

    let check = || {
        chat(
            "",
            vec![call(
                0,
                "check",
                "pm",
                json!({"command":"coverage","args":[]}),
            )],
        )
    };
    let (url,queue,requests,task)=server(vec![chat("",vec![call(0,"backlog","write_draft",backlog_args)]),
        chat("",vec![call(0,"review-pbi","submit_grounding_review",json!({"decision":"supported","checked_sources":[source, req,evd],"assessments":assessment_values(&backlog,source,facts),"findings":[],"question":"","body":""}))]),check(),chat("",vec![call(0,"design","write_draft",args.clone())]),
        chat("",vec![call(0,"review","submit_grounding_review",json!({"decision":"supported","checked_sources":paths,"assessments":assessment_values(&content,source,facts),"findings":[],"question":"","body":""}))]),check(),chat("Paper cases designed. Entry point pending.",vec![])]).await;
    let cfg = w.path(".pm-agent/receipt.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let cli = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .args(args);
        async move {
            let out = cmd.output().await.unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            out.stdout
        }
    };
    let mappings = |out: Vec<u8>| {
        let report: Value = serde_json::from_slice(&out).unwrap();
        let row = report["coverage"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["requirement"] == "REQ-PRINT")
            .unwrap();
        assert_eq!(row["passed_runs"], json!([]));
        assert_eq!(
            report["design_review"]["semantic_completeness"],
            "not_assessed"
        );
        row["acceptance_criteria"]["PBI-PRINT"].clone()
    };
    let before = mappings(cli(&["pm", "coverage"]).await);
    assert!(before.is_null());
    cli(&["chat", "Finish the paper receipt backlog."]).await;
    let saved = w.read(tc).unwrap();
    assert_eq!(workspace::parse_note(&saved).unwrap().1.trim(), body);
    assert_eq!(w.read(pbi).unwrap(), planned_pbi.candidate);
    {
        let wire = requests.lock().unwrap();
        let reviewer_prompts: Vec<_> = wire
            .iter()
            .filter(|request| request["tools"][0]["function"]["name"] == "submit_grounding_review")
            .map(|request| request["messages"][0]["content"].as_str().unwrap())
            .collect();
        assert_eq!(reviewer_prompts.len(), 2);
        assert!(
            reviewer_prompts
                .iter()
                .all(|p| p.contains("cross-flow expectation"))
        );
        assert!(
            reviewer_prompts
                .iter()
                .all(|p| p.contains("Missing execution prerequisites alone"))
        );
    }
    let after = mappings(cli(&["pm", "coverage"]).await);
    for ac in ["AC-01", "AC-02", "AC-03"] {
        assert_eq!(after[ac], json!(["TC-PRINT"]));
    }
    assert_eq!(after["AC-04"], json!([]));
    // A semantically incomplete case can have identical structural mappings.
    let incomplete = saved.replace(
        "unchanged room and time, and no number allocated or written back",
        "no number allocated",
    );
    assert_ne!(incomplete, saved);
    save(tc, &incomplete);
    assert_eq!(after, mappings(cli(&["pm", "coverage"]).await));
    save(tc, &saved);
    // Probe all routed prompts and replay the coverage-only handoff on the same Vault.
    for stage in ["workflow", "prd", "backlog"] {
        queue
            .lock()
            .unwrap()
            .extend([check(), chat("Existing paper design retained.", vec![])]);
        cli(&["chat", "--stage", stage, "Check existing receipt designs."]).await;
        let reqs = requests.lock().unwrap();
        let prompt = reqs.last().unwrap()["messages"][0]["content"]
            .as_str()
            .unwrap();
        assert!(prompt.contains("List unavailable representative data, environment, access or scheduling as execution prerequisites"));
    }
    assert_eq!(after, mappings(cli(&["pm", "coverage"]).await));
    assert_eq!(w.read(tc).unwrap(), saved);
    assert_eq!(w.read(pbi).unwrap(), planned_pbi.candidate);
    assert_eq!(w.read(unrelated).unwrap(), inventory);
    let records = pm_agent::records::Records::load(&w).unwrap();
    assert_eq!(
        records
            .active
            .iter()
            .filter(|d| d.kind == "testcase")
            .count(),
        1
    );
    assert!(
        !records
            .active
            .iter()
            .any(|d| d.kind == "question" || d.kind == "test_run")
    );
    let dependent = "08_Verification/Cases/TC-ENTRY.md";
    let mut blocked = args;
    blocked["path"] = json!(dependent);
    blocked["content"] = json!(note(json!({"type":"testcase","id":"TC-ENTRY","title":"Entry","doc_status":"draft","language":w.language().unwrap(),"requirements":[req],"covers_ac":["PBI-PRINT#AC-04"]}), "# Entry\n\nLaunch printing from the online portal.").unwrap());
    queue.lock().unwrap().extend([
        chat("",vec![call(0,"dependent","write_draft",blocked)]),
        chat("",vec![call(0,"missing-rule","submit_grounding_review",json!({"decision":"needs_clarification","checked_sources":paths,"assessments":[{"unit_id":1,"classification":"structural","rationale":"Heading.","evidence":[]},{"unit_id":2,"classification":"needs_clarification","rationale":"The entry point is undecided.","evidence":[]}],"findings":[{"unit_id":2,"reason":"The requested entry point changes the expected step."}],"question":"Which entry point should initiate printing?","body":"The paper decision does not establish an online entry point."}))])
    ]);
    cli(&["chat", "Design the online entry criterion."]).await;
    let updated = pm_agent::records::Records::load(&w).unwrap();
    let questions: Vec<_> = updated
        .active
        .iter()
        .filter(|d| d.kind == "question")
        .collect();
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0].metadata["affected_paths"], json!([dependent]));
    assert!(!w.path(dependent).unwrap().exists());
    assert_eq!(w.read(tc).unwrap(), saved);
    assert_eq!(after, mappings(cli(&["pm", "coverage"]).await));
    task.abort();
}

#[tokio::test]
async fn legacy_execution_scope_requires_operator_and_preserves_other_blockers() {
    let (_dir, w) = fixture();
    let facts = "For a valid old booking without a number, print and reprint show 未編號 without allocating or backfilling a number; keep room and time unchanged.";
    let source = format!("01_Sources/Assets/{}.md", hash(facts.as_bytes()));
    atomic_write(&w.path(&source).unwrap(), facts.as_bytes()).unwrap();
    let evd = fixture_evidence(&w, &source, facts).await;
    let req = "04_Requirements/REQ-LEGACY.md";
    let pbi = "05_Backlog/PBI-LEGACY.md";
    let tc = "08_Verification/Cases/TC-LEGACY.md";
    let ask = json!({"question":"Where can QA obtain a representative legacy booking?","body":"The sample is needed to execute the paper checks.","blocking_scope":"records","affected_paths":[req]});
    let (url, queue, requests, task) = server(vec![chat(
        "",
        vec![call(0, "ask", "ask_clarification", ask)],
    )])
    .await;
    let cfg = w.path(".pm-agent/test.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let bin = env!("CARGO_BIN_EXE_pm-agent");
    let cli = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new(bin);
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .args(args);
        async move { cmd.output().await.unwrap() }
    };
    assert!(
        cli(&["chat", "Plan paper receipt QA."])
            .await
            .status
            .success()
    );
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let session: Session = store.load(&id).unwrap();
    let q = &session.questions[0].path;
    let original = w.read(q).unwrap();
    let resume = ["chat", "--session", &id, "--independent"];
    for (path, mut meta, body, upstream) in [
        (
            req,
            json!({"type":"requirement","id":"REQ-LEGACY","requirement_kind":"FR","evidence":["EVD-REG"]}),
            facts,
            vec![],
        ),
        (
            pbi,
            json!({"type":"pbi","id":"PBI-LEGACY","work_type":"feature","delivery_status":"proposed","depends_on":[],"satisfies":[req]}),
            "AC-01: A missing number prints as 未編號 without backfill.",
            vec![req],
        ),
        (
            tc,
            json!({"type":"testcase","id":"TC-LEGACY","workflow_status":"draft","requirements":[req],"covers_ac":["PBI-LEGACY#AC-01"]}),
            "Given an otherwise valid old booking with no number, print and reprint. Expect 未編號 on both copies, unchanged room and time and no backfill.",
            vec![req, pbi],
        ),
    ] {
        meta["title"] = json!("Legacy paper receipt");
        meta["doc_status"] = json!("draft");
        meta["version"] = json!(1);
        meta["language"] = json!(w.language().unwrap());
        let content = note(meta, &format!("# Paper\n\n{body}")).unwrap();
        let mut paths = upstream;
        paths.push(source.as_str());
        paths.push(evd);
        let pins: Vec<_> = paths
            .iter()
            .map(|p| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())}))
            .collect();
        let args = json!({"path":path,"content":content,"expected_hash":null,"citations":pins});
        assert!(pm_agent::grounding::Packet::prepare(&w, &args).is_err());
        queue.lock().unwrap().extend([
            chat("", vec![call(0, "blocked", "write_draft", args.clone())]),
            chat("Still open.", vec![]),
        ]);
        assert!(cli(&resume).await.status.success());
        assert!(!w.path(path).unwrap().exists());
        assert!(
            requests
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .to_string()
                .contains("blocked_by_clarification")
        );
        let cmd = [
            "questions",
            "execution-scope",
            q,
            "--target",
            path,
            "--evidence",
            &source,
        ];
        let preview = cli(&cmd).await;
        assert!(
            preview.status.success(),
            "{}",
            String::from_utf8_lossy(&preview.stderr)
        );
        let preview: Value = serde_json::from_slice(&preview.stdout).unwrap();
        let digest = preview["review_sha256"].as_str().unwrap();
        let mut confirm = cmd.to_vec();
        confirm.extend(["--expect", digest]);
        assert!(!cli(&confirm).await.status.success()); // No controlling terminal.
        atomic_write(
            &w.path(q).unwrap(),
            format!("{original}\nChanged.").as_bytes(),
        )
        .unwrap();
        let stale = cli(&confirm).await;
        assert!(String::from_utf8_lossy(&stale.stderr).contains("Scope review changed"));
        atomic_write(&w.path(q).unwrap(), original.as_bytes()).unwrap();
        let out = std::process::Command::new("python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/reviews/execution_scope_pty.py"
            ))
            .arg(bin)
            .arg("--vault")
            .arg(&w.root)
            .args(&confirm)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        if path == req {
            let dir = w.path(".pm-agent/execution-scope/v1").unwrap();
            let exact = std::fs::read_dir(&dir)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();

            std::fs::write(&exact, b"invalid").unwrap();
            let err = pm_agent::grounding::Packet::prepare(&w, &args)
                .err()
                .unwrap();
            assert!(
                format!("{err:#}").contains("Invalid execution-scope receipt"),
                "{err:#}"
            );
            let repair: Value = serde_json::from_slice(&cli(&cmd).await.stdout).unwrap();
            let info = &repair["review"]["repair"];
            assert_eq!(info["prior_sha256"], hash(b"invalid"));
            let backup = w.path(info["backup"].as_str().unwrap()).unwrap();
            let run = |mode: &str| {
                std::process::Command::new("python3")
                    .arg(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/tests/fixtures/reviews/execution_scope_pty.py"
                    ))
                    .arg(bin)
                    .arg("--vault")
                    .arg(&w.root)
                    .args(cmd)
                    .args(["--expect", repair["review_sha256"].as_str().unwrap()])
                    .env("SCOPE_FIXTURE_ACTION", mode)
                    .env("SCOPE_FIXTURE_PATH", &exact)
                    .output()
                    .unwrap()
            };
            for (mode, expected) in [
                ("decline", b"invalid".as_slice()),
                ("change", b"different".as_slice()),
            ] {
                let out = run(mode);
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                assert_eq!(std::fs::read(&exact).unwrap(), expected);
                assert!(!backup.exists());
            }
            std::fs::write(&exact, b"invalid").unwrap();
            let out = run("repair");
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(std::fs::read(&backup).unwrap(), b"invalid");
            let repaired = std::fs::read(&exact).unwrap();
            let valid_preview: Value = serde_json::from_slice(&cli(&cmd).await.stdout).unwrap();
            assert_eq!(
                valid_preview["review"]["existing_receipt_sha256"],
                hash(&repaired)
            );
            let out = std::process::Command::new("python3")
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/reviews/execution_scope_pty.py"
                ))
                .arg(bin)
                .arg("--vault")
                .arg(&w.root)
                .args(cmd)
                .args(["--expect", valid_preview["review_sha256"].as_str().unwrap()])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(std::fs::read(&exact).unwrap(), repaired);

            std::fs::write(dir.join("unrelated.json"), b"invalid").unwrap();
        }
        let packet = pm_agent::grounding::Packet::prepare(&w, &args).unwrap();
        if path == pbi {
            let (mut fields, body) = pm_agent::workspace::parse_note(&content).unwrap();
            for dependency in [json!([req]), json!("invalid")] {
                fields["depends_on"] = dependency;
                let mut dependent = args.clone();
                dependent["content"] = json!(note(fields.clone(), &body).unwrap());
                let error = pm_agent::grounding::Packet::prepare(&w, &dependent)
                    .err()
                    .unwrap();
                assert!(
                    format!("{error:#}").contains("depends_on")
                        || format!("{error:#}").contains("DEPENDENCY: References must be a list"),
                    "{error:#}"
                );
            }
        }
        let mut wrong = args.clone();
        wrong["citations"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()["sha256"] = json!("0".repeat(64));
        assert!(pm_agent::grounding::Packet::prepare(&w, &wrong).is_err());
        let mut no_pin = args.clone();
        no_pin["citations"]
            .as_array_mut()
            .unwrap()
            .retain(|c| c["path"] != source);
        assert!(pm_agent::grounding::Packet::prepare(&w, &no_pin).is_err());
        atomic_write(&w.path(&source).unwrap(), b"Replaced source").unwrap();
        assert!(pm_agent::grounding::Packet::prepare(&w, &args).is_err());
        atomic_write(&w.path(&source).unwrap(), facts.as_bytes()).unwrap();
        atomic_write(
            &w.path(q).unwrap(),
            format!("{original}\nRevised scope.").as_bytes(),
        )
        .unwrap();
        assert!(pm_agent::grounding::Packet::prepare(&w, &args).is_err());
        atomic_write(&w.path(q).unwrap(), original.as_bytes()).unwrap();
        if path == tc {
            let genuine = "07_Decisions/QUESTION-RULE.md";
            let m=pm_agent::clarification::ask_metadata(&w,&json!({"question":"Which label is intended?","blocking_scope":"records","affected_paths":[req]}),"QUESTION-RULE",&id).unwrap();
            atomic_write(
                &w.path(genuine).unwrap(),
                note(m, "# Unresolved rule").unwrap().as_bytes(),
            )
            .unwrap();
            assert!(pm_agent::grounding::Packet::prepare(&w, &args).is_err());
            queue.lock().unwrap().extend([
                chat(
                    "",
                    vec![call(0, "other-blocker", "write_draft", args.clone())],
                ),
                chat("Blocked.", vec![]),
            ]);
            assert!(cli(&resume).await.status.success());
            assert!(!w.path(tc).unwrap().exists());
            assert!(
                requests
                    .lock()
                    .unwrap()
                    .last()
                    .unwrap()
                    .to_string()
                    .contains("QUESTION-RULE")
            );
            // Return the disposable Vault to the positive control.
            std::fs::remove_file(w.path(genuine).unwrap()).unwrap();
        }
        let reviewed = json!({"decision":"supported","checked_sources":paths,"assessments":assessment_values(&content,&source,facts),"findings":[],"question":"","body":""});
        queue.lock().unwrap().extend([
            chat("", vec![call(0, "save", "write_draft", args)]),
            chat(
                "",
                vec![call(0, "review", "submit_grounding_review", reviewed)],
            ),
            chat("Designed only.", vec![]),
        ]);
        assert!(cli(&resume).await.status.success());
        let sent = requests.lock().unwrap();
        let control = sent
            .iter()
            .rev()
            .flat_map(|r| r["messages"].as_array().into_iter().flatten().rev())
            .filter_map(|m| m["content"].as_str())
            .find(|m| m.starts_with("[Application control: continue only independent"))
            .unwrap();
        assert!(
            control.contains(path) && control.contains(&source) && control.contains("covers_ac"),
            "{control}"
        );
        assert_eq!(w.read(path).unwrap(), packet.candidate);
    }
    let report: Value = serde_json::from_slice(&cli(&["pm", "coverage"]).await.stdout).unwrap();
    let row = report["coverage"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["requirement"] == "REQ-LEGACY")
        .unwrap();
    assert_eq!(
        row["acceptance_criteria"]["PBI-LEGACY"]["AC-01"],
        json!(["TC-LEGACY"])
    );
    assert_eq!(row["passed_runs"], json!([]));
    assert_eq!(w.read(q).unwrap(), original);
    assert!(
        !pm_agent::clarification::blockers(&w, req, None, &[])
            .unwrap()
            .is_empty()
    );
    queue
        .lock()
        .unwrap()
        .push_back(chat("Existing materials inspected.", vec![]));
    assert!(
        cli(&[
            "chat",
            "--session",
            &id,
            "Inspect existing materials first."
        ])
        .await
        .status
        .success()
    );
    let after: Session = store.load(&id).unwrap();
    assert!(after.questions[0].answer.is_none());
    assert!(
        !after
            .history
            .iter()
            .any(|m| m.to_string().contains("Clarification reply for"))
    );
    queue
        .lock()
        .unwrap()
        .push_back(chat("Reply received.", vec![]));
    assert!(
        cli(&[
            "chat",
            "--session",
            &id,
            "--answer",
            q,
            "Use the archived QA copy."
        ])
        .await
        .status
        .success()
    );
    let answered: Session = store.load(&id).unwrap();
    assert!(
        answered
            .history
            .iter()
            .any(|m| m.to_string().contains("Clarification reply for")
                && m.to_string().contains("archived QA copy"))
    );
    task.abort();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReviewAttempt {
    ExplicitRevision,
    Corrected,
    Repeated,
    StillRejected,
    Mixed,
    Unrelated,
    Foreign,
    Stale,
}
async fn run_scoped_pbi_review(attempt: ReviewAttempt) {
    let (_dir, w) = fixture();
    let facts = "For a valid old booking without a number, print and reprint show 未編號 without allocating or backfilling a number; keep room and time unchanged.";
    let source = format!("01_Sources/Assets/{}.md", hash(facts.as_bytes()));
    atomic_write(&w.path(&source).unwrap(), facts.as_bytes()).unwrap();
    let evd = fixture_evidence(&w, &source, facts).await;
    let req = "04_Requirements/REQ-LEGACY.md";
    let pbi = "05_Backlog/PBI-LEGACY.md";
    let tc = "08_Verification/Cases/TC-LEGACY.md";
    let affected = if attempt == ReviewAttempt::Unrelated {
        "04_Requirements/REQ-OTHER.md"
    } else {
        req
    };
    let ask = json!({"question":"Where can QA obtain a representative legacy booking?","body":"The sample is needed to execute the paper checks.","blocking_scope":"records","affected_paths":[affected]});
    let (url, queue, requests, task) = server(vec![chat(
        "",
        vec![call(0, "ask", "ask_clarification", ask)],
    )])
    .await;
    let cfg = w.path(".pm-agent/test.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let bin = env!("CARGO_BIN_EXE_pm-agent");
    let cli = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new(bin);
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .args(args);
        async move { cmd.output().await.unwrap() }
    };
    assert!(
        cli(&["chat", "Design requirements, backlog acceptance criteria and tests for legacy print and reprint."])
            .await
            .status
            .success()
    );
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let session: Session = store.load(&id).unwrap();
    let q = &session.questions[0].path;
    if attempt == ReviewAttempt::Foreign {
        let (mut metadata, body) = pm_agent::workspace::parse_note(&w.read(q).unwrap()).unwrap();
        metadata["session_id"] = json!("different-synthetic-session");
        atomic_write(
            &w.path(q).unwrap(),
            note(metadata, &body).unwrap().as_bytes(),
        )
        .unwrap();
    }
    let original = w.read(q).unwrap();
    let resume = ["chat", "--session", &id, "--independent"];

    for target in [req, pbi, tc] {
        let cmd = [
            "questions",
            "execution-scope",
            q,
            "--target",
            target,
            "--evidence",
            &source,
        ];
        let preview: Value = serde_json::from_slice(&cli(&cmd).await.stdout).unwrap();
        assert!(
            std::process::Command::new("python3")
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/reviews/execution_scope_pty.py"
                ))
                .arg(bin)
                .arg("--vault")
                .arg(&w.root)
                .args(cmd)
                .args(["--expect", preview["review_sha256"].as_str().unwrap()])
                .status()
                .unwrap()
                .success()
        );
    }
    if attempt == ReviewAttempt::Stale {
        let edited = format!("{original}\nUpdated decision scope.\n");
        atomic_write(&w.path(q).unwrap(), edited.as_bytes()).unwrap();
        let content=note(json!({"id":"REQ-LEGACY","type":"requirement","title":"Receipt","version":1,"doc_status":"draft","requirement_kind":"FR","language":w.language().unwrap()}),facts).unwrap();
        queue.lock().unwrap().extend([chat("",vec![call(0,"stale","write_draft",json!({"path":req,"expected_hash":null,"content":content,"citations":[{"path":source,"sha256":hash(facts.as_bytes())}]}))]),chat("Blocked.",vec![])]);
        assert!(cli(&resume).await.status.success());
        let saved: Session = store.load(&id).unwrap();
        assert!(
            saved.draft_reviews.is_empty()
                && saved.questions.len() == 1
                && !w.path(req).unwrap().exists()
        );
        assert_eq!(w.read(q).unwrap(), edited);
        task.abort();
        return;
    }
    let props = [
        (
            req,
            json!({"type":"requirement","id":"REQ-LEGACY","requirement_kind":"FR","evidence":["EVD-REG"]}),
            facts,
        ),
        (
            pbi,
            json!({"type":"pbi","id":"PBI-LEGACY","work_type":"feature","delivery_status":"proposed","satisfies":[req],"depends_on":[]}),
            "AC-01: Print and reprint show 未編號 without backfill or a new number.",
        ),
        (
            tc,
            json!({"type":"testcase","id":"TC-LEGACY","workflow_status":"draft","requirements":[req],"covers_ac":["PBI-LEGACY#AC-01"]}),
            "Given a valid old booking, print and reprint. Expect 未編號 with unchanged room and time and no backfill.",
        ),
    ];
    let mut script = vec![];
    let mut upstream = vec![
        (source.clone(), hash(facts.as_bytes())),
        (evd.to_owned(), hash(w.read(evd).unwrap().as_bytes())),
    ];
    let mut expected = vec![];
    for (path, mut meta, body) in props {
        meta["title"] = json!("Legacy receipt");
        meta["doc_status"] = json!("draft");
        meta["version"] = json!(1);
        meta["language"] = json!(w.language().unwrap());
        let content = note(meta, &format!("# Receipt\n\n{body}")).unwrap();
        let pins: Vec<_> = upstream
            .iter()
            .map(|(p, h)| json!({"path":p,"sha256":h}))
            .collect();
        let args = json!({"path":path,"expected_hash":null,"content":content,"citations":pins});
        let paths: Vec<_> = upstream.iter().map(|(p, _)| p.clone()).collect();
        if path == pbi {
            let mut bad =
                format!("{content}\nNo environment verification is needed to pass acceptance.\n");
            let mixed = attempt == ReviewAttempt::Mixed;
            if mixed {
                bad.push_str("AC-02: A reprint must bear a supervisor stamp.\n");
            }
            let mut rejected = args.clone();
            rejected["content"] = json!(bad);
            let mut assessments = assessment_values(&bad, &source, facts);
            assessments[2] = json!({"unit_id":3,"classification":"needs_clarification","rationale":"The source does not waive execution checks.","evidence":[]});
            let mut findings = vec![
                json!({"unit_id":3,"reason":"No source establishes the proposed execution waiver.","question":session.questions[0].question}),
            ];
            if mixed {
                assessments[3] = json!({"unit_id":4,"classification":"needs_clarification","rationale":"No source establishes a stamp requirement.","evidence":[]});
                findings.push(json!({"unit_id":4,"reason":"The observable reprint output depends on this policy.","question":"Must reprints include a supervisor stamp?"}));
            }
            let mut review = json!({"decision":"needs_clarification","checked_sources":paths,"assessments":assessments,"findings":findings,"question":session.questions[0].question,"body":"The verification environment is undecided."});
            if attempt == ReviewAttempt::ExplicitRevision {
                review["decision"] = json!("revise_draft");
                review["question"] = json!("");
                review["body"] = json!("");
                review["findings"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("question");
            }
            for n in 0..if matches!(
                attempt,
                ReviewAttempt::Repeated
                    | ReviewAttempt::StillRejected
                    | ReviewAttempt::ExplicitRevision
            ) {
                2
            } else {
                1
            } {
                if n == 1 && attempt == ReviewAttempt::StillRejected {
                    rejected["content"] = json!(bad.replace(
                        "No environment verification is needed",
                        "No environment verification is necessary"
                    ));
                }
                script.push(chat(
                    "",
                    vec![call(
                        0,
                        &format!("rejected-{n}"),
                        "write_draft",
                        rejected.clone(),
                    )],
                ));
                if n == 1
                    && matches!(
                        attempt,
                        ReviewAttempt::Repeated | ReviewAttempt::ExplicitRevision
                    )
                {
                    continue;
                }
                script.push(chat(
                    "",
                    vec![call(0, "flag", "submit_grounding_review", review.clone())],
                ));
            }
            if !matches!(
                attempt,
                ReviewAttempt::Corrected | ReviewAttempt::ExplicitRevision
            ) {
                break;
            }
        }
        script.push(chat(
            "",
            vec![call(
                0,
                &format!("save-{path}"),
                "write_draft",
                args.clone(),
            )],
        ));
        script.push(chat("",vec![call(0,"check","submit_grounding_review",json!({"decision":"supported","checked_sources":paths,"assessments":assessment_values(&content,&source,facts),"findings":[],"question":"","body":""}))]));
        let (meta, body) = pm_agent::workspace::parse_note(&content).unwrap();
        let mut meta = meta;
        meta["evidence_paths"] = json!(paths);
        meta["sources"] = json!(
            upstream
                .iter()
                .map(|(p, h)| json!({"resource":p,"sha256":h}))
                .collect::<Vec<_>>()
        );
        let bytes = note(meta, &body).unwrap();
        upstream.push((path.to_owned(), hash(bytes.as_bytes())));
        expected.push((path, bytes));
    }
    if matches!(
        attempt,
        ReviewAttempt::Corrected | ReviewAttempt::ExplicitRevision
    ) {
        script.push(chat("Draft design complete; execution pending.", vec![]));
    }
    queue.lock().unwrap().extend(script);
    let out = cli(&resume).await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    if attempt == ReviewAttempt::ExplicitRevision {
        let paused: Session = store.load(&id).unwrap();
        assert!(
            paused
                .last_output
                .contains("already received a revision request")
        );
        assert_eq!(paused.questions.len(), 1);
        assert_eq!(paused.draft_reviews.len(), 2); // REQ and first PBI review only
        assert!(!w.path(pbi).unwrap().exists());
        assert!(cli(&resume).await.status.success());
    }
    let saved: Session = store.load(&id).unwrap();
    assert_eq!(
        saved.questions.len(),
        1 + usize::from(matches!(
            attempt,
            ReviewAttempt::Mixed | ReviewAttempt::Unrelated | ReviewAttempt::Foreign
        )),
        "{:?}",
        saved.error
    );
    assert!(saved.questions[0].answer.is_none());
    assert_eq!(w.read(q).unwrap(), original);
    assert_eq!(
        saved
            .history
            .iter()
            .filter(|m| m["role"] == "tool"
                && m["content"]
                    .as_str()
                    .is_some_and(|c| c.contains("existing_execution_scope")))
            .count(),
        usize::from(matches!(
            attempt,
            ReviewAttempt::Corrected | ReviewAttempt::Repeated | ReviewAttempt::StillRejected
        ))
    );
    for (path, bytes) in expected {
        assert_eq!(w.read(path).unwrap(), bytes);
    }
    if !matches!(
        attempt,
        ReviewAttempt::Corrected | ReviewAttempt::ExplicitRevision
    ) {
        assert_eq!(saved.status, Status::WaitingClarification);
        assert!(!w.path(pbi).unwrap().exists() && !w.path(tc).unwrap().exists());
    } else {
        let coverage: Value =
            serde_json::from_slice(&cli(&["pm", "coverage"]).await.stdout).unwrap();
        let row = coverage["coverage"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["requirement"] == "REQ-LEGACY")
            .unwrap();
        assert_eq!(
            row["acceptance_criteria"]["PBI-LEGACY"]["AC-01"],
            json!(["TC-LEGACY"])
        );
        assert_eq!(row["passed_runs"], json!([]));
    }
    assert_eq!(
        !matches!(attempt, ReviewAttempt::Unrelated | ReviewAttempt::Foreign),
        requests.lock().unwrap().iter().any(|r| {
            r.to_string()
                .contains("Application-verified execution scope records")
        })
    );
    task.abort();
}

#[tokio::test]
async fn scoped_pbi_review_repairs_then_saves_the_chain_on_one_resume() {
    run_scoped_pbi_review(ReviewAttempt::Corrected).await;
}
#[tokio::test]
async fn scoped_pbi_review_reuses_open_decision_after_one_unsuccessful_repair() {
    run_scoped_pbi_review(ReviewAttempt::Repeated).await;
}

#[tokio::test]
async fn scoped_pbi_review_keeps_mixed_product_decision_blocking() {
    run_scoped_pbi_review(ReviewAttempt::Mixed).await;
}

#[tokio::test]
async fn scoped_pbi_review_does_not_merge_same_title_from_disjoint_scope() {
    run_scoped_pbi_review(ReviewAttempt::Unrelated).await;
}

#[tokio::test]
async fn scoped_pbi_review_does_not_reuse_a_foreign_receipt() {
    run_scoped_pbi_review(ReviewAttempt::Foreign).await;
}
#[tokio::test]
async fn scoped_pbi_review_stale_question_blocks_before_review() {
    run_scoped_pbi_review(ReviewAttempt::Stale).await;
}

#[tokio::test]
async fn scoped_pbi_review_changed_but_still_rejected_draft_pauses_on_original_decision() {
    run_scoped_pbi_review(ReviewAttempt::StillRejected).await;
}

#[tokio::test]
async fn explicit_revision_stops_identical_replay_and_reviews_changed_submission() {
    run_scoped_pbi_review(ReviewAttempt::ExplicitRevision).await;
}

#[tokio::test]
async fn author_contract_rejects_malformed_pins_and_cycles_before_review() {
    use pm_agent::grounding::Packet;
    let (_dir, w) = fixture();
    let mut args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let path = "04_Requirements/PRD-GROUND.md";
    let specs = tools::specs();
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let cfg = config("http://127.0.0.1:9999".into(), protocol);
        let request = Provider::new(cfg.active().unwrap().clone())
            .unwrap()
            .request_body("test", &[], &specs);
        let schema = |name: &str| {
            request["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.get("function").unwrap_or(t))
                .find(|t| t["name"] == name)
                .unwrap()["parameters"]
                .clone()
        };
        let draft = schema("write_draft");
        tools::validate_arguments(&draft, &args).unwrap();
        for ptr in ["/citations/0/sha256", "/expected_hash"] {
            let mut bad = args.clone();
            *bad.pointer_mut(ptr).unwrap() = json!(format!("{}.md", hash(b"source")));
            let error = tools::validate_arguments(&draft, &bad)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("Malformed SHA256") && error.contains(ptr),
                "{error}"
            );
        }
        assert!(
            tools::validate_arguments(
                &schema("read_document"),
                &json!({"path":path,"expected_sha256":"bad"})
            )
            .is_err()
        );
    }
    let mut stale = args.clone();
    stale["citations"][0]["sha256"] = json!(hash(b"other"));
    tools::validate_arguments(
        &specs
            .iter()
            .find(|s| s.name == "write_draft")
            .unwrap()
            .parameters,
        &stale,
    )
    .unwrap();
    let err = Packet::prepare(&w, &stale).err().unwrap();
    assert!(format!("{err:#}").contains("Source hash mismatch"));
    assert!(!w.path(path).unwrap().exists());
    Packet::prepare(&w, &args).unwrap();
    let old = args["content"].as_str().unwrap().to_owned();
    atomic_write(&w.path(path).unwrap(), old.as_bytes()).unwrap();
    let digest = hash(old.as_bytes());
    args["expected_hash"] = json!(digest);
    let upstream = "04_Requirements/BRD-LOOP.md";
    let parent=note(json!({"type":"brd","doc_status":"draft","id":"BRD-LOOP","title":"Parent","language":"en","sources":[{"resource":path,"sha256":digest}]}),"# Parent").unwrap();
    atomic_write(&w.path(upstream).unwrap(), parent.as_bytes()).unwrap();
    let alias = "04_Requirements/./PRD-GROUND.md";
    let indirect = "04_Requirements/BRD-INDIRECT.md";
    atomic_write(
        &w.path(indirect).unwrap(),
        parent
            .replace(path, alias)
            .replace("BRD-LOOP", "BRD-INDIRECT")
            .as_bytes(),
    )
    .unwrap();
    let linked = "01_Sources/Assets/linked.txt";
    std::fs::hard_link(w.path(path).unwrap(), w.path(linked).unwrap()).unwrap();
    for source in [path, upstream, alias, indirect, linked] {
        let mut bad = args.clone();
        bad["citations"] =
            json!([{"path":source,"sha256":hash(w.read(source).unwrap().as_bytes())}]);
        let err = Packet::prepare(&w, &bad).err().unwrap();
        assert!(
            format!("{err:#}").contains("own source support")
                && format!("{err:#}").contains("citations[0]"),
            "{err:#}"
        );
        assert_eq!(w.read(path).unwrap(), old);
    }
    std::fs::remove_file(w.path(linked).unwrap()).unwrap();
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let mut bad = args.clone();
        bad["citations"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":alias,"sha256":digest}));
        let (url, _, requests, server) = server(vec![
            fixture_reply(&protocol, "", vec![call(0, "self", "write_draft", bad)]),
            fixture_reply(&protocol, "Stopped.", vec![]),
        ])
        .await;
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&config(url, protocol)).unwrap().as_bytes(),
        )
        .unwrap();
        let result = chat_json_output(
            json_chat(&w).arg("Edit the draft.").output().await.unwrap(),
            0,
            "completed",
        );
        let id = result[0]["session_id"].as_str().unwrap();
        let saved = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap())
            .unwrap()
            .load::<Session>(id)
            .unwrap();
        assert!(saved.draft_reviews.is_empty());
        assert!(json!(saved.history).to_string().contains("citations[1]"));
        assert_eq!(requests.lock().unwrap().len(), 2);
        assert_eq!(w.read(path).unwrap(), old);
        server.abort();
    }
    Packet::prepare(&w, &args).unwrap();
}

#[tokio::test]
async fn author_contract_whole_playbook_and_testcase_template() {
    let (_dir, w) = fixture();
    let playbook = "90_Agent/Playbooks/06-Backlog.md";
    let error = tools::execute(
        &w,
        "read_document",
        &json!({"path":playbook,"section":"Same-round test design"}),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("Omit section"));
    let result = tools::execute(&w, "read_document", &json!({"path":playbook}))
        .await
        .unwrap();
    assert_eq!(result["content"], w.read(playbook).unwrap());
    let template = w
        .read("80_Templates/TestCase.md")
        .unwrap()
        .replace("TC-NEW", "TC-CONTRACT");
    let (mut m, body) = workspace::parse_note(&template).unwrap();
    assert_eq!(m["workflow_status"], "draft");
    assert_eq!(m["doc_status"], "draft");
    let path = "08_Verification/Cases/TC-CONTRACT.md";
    let src = json!({"path":playbook,"sha256":result["sha256"]});
    m.as_object_mut().unwrap().remove("doc_status");
    let manual = note(m, &body).unwrap();
    assert!(
        w.save_draft(path, &manual, None, std::slice::from_ref(&src))
            .is_err()
    );
    assert!(!w.path(path).unwrap().exists());
    w.save_draft(path, &template, None, &[src]).unwrap();
    let current = tools::run_pm(&w, "validate", &[]).await.unwrap();
    atomic_write(&w.path(path).unwrap(), manual.as_bytes()).unwrap();
    let legacy = tools::run_pm(&w, "validate", &[]).await.unwrap();
    assert_eq!(current["findings"], legacy["findings"]);
}

#[tokio::test]
async fn native_source_ref_reopens_and_rechecks_before_review() {
    let (_dir, w) = fixture();
    let path = "00_Governance/Project.md";
    let source = w.read(path).unwrap();
    let target = "04_Requirements/PRD/PRD-TEST.md";
    let draft = note(
        json!({"id":"PRD-TEST","type":"prd","title":"Draft","doc_status":"draft","language":"en"}),
        "# Draft\n\nThe charter requires confirmed project inputs.",
    )
    .unwrap();
    let read = || {
        chat(
            "",
            vec![call(0, "read", "read_document", json!({"path":path}))],
        )
    };
    let (url, q, requests, task) = server(vec![read(), chat("Inspected.", vec![])]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    let cfgpath = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(&cfgpath, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
    let run = |args: Vec<String>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfgpath)
            .arg("chat")
            .args(args);
        async move { cmd.output().await.unwrap() }
    };
    assert!(run(vec!["Read the charter.".into()]).await.status.success());
    let id = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap())
        .unwrap()
        .sessions()
        .unwrap()[0]
        .0
        .clone();
    let receipt: Value = serde_json::from_str(
        requests.lock().unwrap()[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "tool")
            .unwrap()["content"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let key = receipt["source_ref"].as_str().unwrap();
    let write = |id: &str, pin: Value| {
        chat(
            "",
            vec![call(
                0,
                id,
                "write_draft",
                json!({"path":target,"content":draft,"expected_hash":null,"citations":[pin]}),
            )],
        )
    };
    let resume = || {
        run(vec![
            "--session".into(),
            id.clone(),
            "--preview-drafts".into(),
            "Draft it.".into(),
        ])
    };
    atomic_write(&w.path(path).unwrap(), b"Changed after read").unwrap();
    q.lock().unwrap().extend([
        write("unknown", json!({"source_ref":"R0000000000000000"})),
        write(
            "override",
            json!({"source_ref":key,"path":path,"sha256":hash(b"Changed after read")}),
        ),
        write("stale", json!({"source_ref":key})),
        chat("Need new evidence.", vec![]),
    ]);
    assert!(resume().await.status.success());
    assert!(!w.path(target).unwrap().exists());
    let last = requests.lock().unwrap().last().unwrap().to_string();
    assert!(
        last.contains("Stale source_ref")
            && last.contains("Unknown or expired")
            && last.contains("schema validation")
    );
    atomic_write(&w.path(path).unwrap(), source.as_bytes()).unwrap();
    q.lock().unwrap().extend([
        write("current", json!({"source_ref":key})),
        supported_review(path, &draft, &source),
        chat("Saved.", vec![]),
    ]);
    let _ = resume().await;
    let s: Session = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap())
        .unwrap()
        .load(&id)
        .unwrap();
    assert_eq!(s.status, Status::WaitingDraftReview, "{:?}", s.error);
    assert!(!w.path(target).unwrap().exists());
    assert_eq!(s.draft_reviews.len(), 1);
    let out = run(vec![
        "--session".into(),
        id.clone(),
        "--apply-draft".into(),
        s.draft_preview.unwrap().id,
    ])
    .await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(w.read(target).unwrap(), s.draft_reviews[0].packet.candidate);
    assert!(w.read(target).unwrap().contains(&hash(source.as_bytes())));
    let saved = w.read(target).unwrap();
    q.lock().unwrap().extend([
        chat(
            "",
            vec![call(0, "inspect", "read_document", json!({"path":target}))],
        ),
        chat("Read.", vec![]),
    ]);
    assert!(resume().await.status.success());
    let result: Value = serde_json::from_str(
        requests.lock().unwrap().last().unwrap()["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m["role"] == "tool")
            .unwrap()["content"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let advice = &result["if_updating_this_path"];
    assert_eq!(advice["expected_hash"], hash(saved.as_bytes()));
    let options = advice["recent_other_reads_not_verified_support"]
        .as_array()
        .unwrap();
    assert!(options.iter().all(|o| o["path"] != target));
    assert!(options.iter().any(|o| o["source_ref"] == key));
    q.lock().unwrap().extend([chat("",vec![call(0,"self","write_draft",json!({"path":target,"content":draft,"expected_hash":advice["expected_hash"],"citations":[{"source_ref":key},{"source_ref":result["source_ref"]}]}))]),chat("Stopped.",vec![])]);
    let _ = resume().await;
    let feedback = requests.lock().unwrap().last().unwrap().to_string();
    assert!(feedback.contains("citations[1]") && feedback.contains(target));
    assert_eq!(saved, w.read(target).unwrap());
    task.abort();
}

#[test]
fn prd_first_then_typed_requirement_without_reverse_edge() {
    let (_dir, w) = fixture();
    let prd = "04_Requirements/PRD-PRINT.md";
    let req = "04_Requirements/REQ-PRINT.md";
    let source = "00_Governance/Project.md";
    let pin = json!({"path":source,"sha256":hash(w.read(source).unwrap().as_bytes())});
    let draft = w
        .read("80_Templates/PRD.md")
        .unwrap()
        .replace("PRD-NEW", "PRD-PRINT");
    assert!(draft.contains("plain scenario labels"));
    let bad = format!("{draft}\n[Future](REQ-PRINT.md)");
    assert!(
        w.save_draft(prd, &bad, None, std::slice::from_ref(&pin))
            .unwrap_err()
            .to_string()
            .contains("LINK")
    );
    assert!(!w.path(prd).unwrap().exists());
    let draft = format!("{draft}\nPrint scenario 1. [Charter](../00_Governance/Project.md)");
    w.save_draft(prd, &draft, None, std::slice::from_ref(&pin))
        .unwrap();
    let saved = w.read(prd).unwrap();
    let child=note(json!({"type":"requirement","id":"REQ-PRINT","title":"Print","language":"en","doc_status":"draft","version":1,"parents":["PRD-PRINT"],"requirement_kind":"FR"}),"# Print\n\nPrint scenario 1.").unwrap();
    w.save_draft(
        req,
        &child,
        None,
        &[pin, json!({"path":prd,"sha256":hash(saved.as_bytes())})],
    )
    .unwrap();
    assert_eq!(w.read(prd).unwrap(), saved);
    assert!(!saved.contains("REQ-PRINT"));
    assert_eq!(
        pm_agent::records::read(&w, req).unwrap().metadata["parents"][0],
        "PRD-PRINT"
    );
}

#[tokio::test]
async fn joint_scope_only_publishes_manual_decision_and_reviews_conditional_work() {
    review_discussion(Discussion::Existing, false, false, false).await;
}
#[tokio::test]
async fn standalone_delivery_discussion_with_deferred_brd_order() {
    review_discussion(Discussion::Standalone, false, false, false).await;
}
#[tokio::test]
async fn conditional_capacity_discussion_saved_with_pending_order() {
    review_discussion(Discussion::Standalone, true, false, false).await;
}
#[tokio::test]
async fn conditional_capacity_discussion_ordinary_preview() {
    review_discussion(Discussion::Standalone, true, true, false).await;
}
#[tokio::test]
async fn narrative_development_capacity_requires_operator_review() {
    review_discussion(Discussion::Standalone, true, false, true).await;
}
#[tokio::test]
async fn first_provisional_pair_keeps_login_open_through_both_confirmations() {
    review_discussion(Discussion::FirstPair, false, false, false).await;
}

#[tokio::test]
async fn first_provisional_pair_rejects_dependent_claims_and_stale_inputs() {
    review_discussion(Discussion::ChallengePair, false, false, false).await;
}

#[tokio::test]
async fn first_provisional_pair_rejects_unrelated_unknown_for_equivalent_links() {
    for alternate in [false, true] {
        review_discussion(Discussion::UnrelatedUnknown(alternate), false, false, false).await;
    }
}

#[tokio::test]
async fn first_provisional_pair_saves_reviewed_parent_and_conditional_plan_without_prompts() {
    review_discussion(Discussion::Automatic, false, false, false).await;
}

enum Discussion {
    Automatic,
    UnrelatedUnknown(bool),
    Existing,
    Standalone,
    FirstPair,
    ChallengePair,
}

async fn review_discussion(mode: Discussion, capacity: bool, ordinary: bool, narrative: bool) {
    let new = matches!(mode, Discussion::Standalone);
    let first_pair = matches!(
        mode,
        Discussion::Automatic
            | Discussion::FirstPair
            | Discussion::ChallengePair
            | Discussion::UnrelatedUnknown(_)
    );
    let (_dir, w) = fixture();
    delivery_focus(&w);
    let brd = "04_Requirements/BRD-CLASS.md";
    let plan = if new || first_pair {
        "09_Operations/PLAN-CLASS.md"
    } else {
        "04_Requirements/PLAN-CLASS.md"
    };
    let original = |kind: &str, id: &str| {
        note(json!({"id":id,"type":kind,"doc_status":"draft","language":w.language().unwrap(),"title":"Discussion","version":1}),"# Discussion\n\nEligibility pending.").unwrap()
    };
    for (p, k, i) in [(brd, "brd", "BRD-CLASS"), (plan, "plan", "PLAN-CLASS")] {
        if first_pair || new && p == plan {
            continue;
        }
        atomic_write(&w.path(p).unwrap(), original(k, i).as_bytes()).unwrap();
    }
    let ask = |title: &str| {
        if first_pair {
            json!({"question":title,"body":"Affects enrollment.","blocking_scope":"records","decision_impact":"decision","affected_paths":[brd,plan]})
        } else if new {
            json!({"question":title,"body":"Affects delivery order.","blocking_scope":"records","decision_impact":"decision","affected_paths":[brd]})
        } else {
            json!({"question":title,"body":"Affects enrollment.","blocking_scope":"records","decision_impact":"decision","affected_ids":["BRD-CLASS","PLAN-CLASS"]})
        }
    };
    let mut first = ask("Automatic waitlist?");
    first["related"] = json!([ask(if first_pair {
        "Production login required?"
    } else if new {
        "Delivery order?"
    } else {
        "Eligibility?"
    })]);
    if ordinary {
        let other = "04_Requirements/BRD-OTHER.md";
        atomic_write(
            &w.path(other).unwrap(),
            original("brd", "BRD-OTHER").as_bytes(),
        )
        .unwrap();
        first["related"][0]["affected_paths"] = json!([other]);
    }
    let (url, queue, observed, server) = server(vec![chat(
        "",
        vec![call(0, "both", "ask_clarification", first)],
    )])
    .await;
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let run = |args: Vec<&str>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .arg("chat")
            .args(args);
        async move {
            let o = cmd.output().await.unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8(o.stdout).unwrap()
        }
    };
    let automatic = matches!(mode, Discussion::Automatic);
    if automatic || narrative {
        run(vec!["Review enrollment."]).await;
    } else {
        run(vec!["--preview-drafts", "Review enrollment."]).await;
    }
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let load = || store.load::<Session>(&id).unwrap();
    let start = load();
    let decided = &start.questions[0].path;
    let held = &start.questions[1].path;
    let before = w.read(held).unwrap();
    let decision = if narrative {
        "首波人工補位。初期候補流程 8～14 開發人日以人工補位為前提。"
    } else {
        "首波人工補位"
    };
    for (q, reply, category, summary) in [
        (decided, "不，首波人工補位", "decision", decision),
        (
            held,
            if first_pair {
                "正式登入尚未定案"
            } else {
                "錄取資格尚未定案"
            },
            "deferred",
            "未決",
        ),
    ] {
        queue.lock().unwrap().extend([
            chat(
                "",
                vec![call(
                    0,
                    category,
                    "resolve_clarification",
                    json!({"path":q,"disposition":category,"resolution":summary}),
                )],
            ),
            chat("Recorded.", vec![]),
        ]);
        run(vec!["--session", &id, "--answer", q, reply]).await;
    }
    if matches!(mode, Discussion::ChallengePair) {
        // A staged answer is not publication, even with both Questions pinned.
        let staged = json!({"path":brd,"content":original("brd","BRD-CLASS"),"expected_hash":null,
            "citations":([decided,held].map(|p|json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())})))});
        queue.lock().unwrap().extend([
            chat("", vec![call(0, "staged", "write_draft", staged)]),
            chat("Pending.", vec![]),
        ]);
        run(vec!["--session", &id, "--independent"]).await;
        let s = load();
        assert!(s.draft_reviews.is_empty() && !w.path(brd).unwrap().exists());
        assert!(s.history.iter().any(|m| {
            m["role"] == "tool"
                && m["content"]
                    .as_str()
                    .is_some_and(|t| t.contains("blocked_by_clarification"))
        }));
    }
    let preview = run(vec!["--session", &id, "--finish-grilling"]).await;
    assert!(
        preview.contains(decision)
            && preview.contains("Deferred")
            && !preview.contains("錄取資格尚未定案"),
        "{preview}"
    );
    run(vec![
        "--session",
        &id,
        "--finish-grilling",
        preview.split_whitespace().last().unwrap(),
    ])
    .await;
    let asset = workspace::parse_note(&w.read(decided).unwrap()).unwrap().0["answer_path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(w.read(&asset).unwrap().matches("<!-- decision:").count(), 1);
    assert_eq!(w.read(held).unwrap(), before);
    if first_pair {
        let source = "Use synthetic data to rehearse registration and status checks.";
        let src = format!("01_Sources/Assets/{}.md", hash(source.as_bytes()));
        atomic_write(&w.path(&src).unwrap(), source.as_bytes()).unwrap();
        let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
        for (path, kind, key) in [
            (brd, "brd", "BRD-CLASS"),
            (plan, "delivery_plan", "PLAN-CLASS"),
        ] {
            let mut meta = workspace::parse_note(&original(kind, key)).unwrap().0;
            let mut citations = vec![pin(&src), pin(held), pin(decided)];
            let mut checked = vec![src.as_str(), held, decided, &asset];
            if path == plan {
                meta["parents"] = json!([brd]);
                meta["advisory_only"] = json!(true);
                citations.push(pin(brd));
                checked.push(brd);
            }
            let body = if path == brd {
                "Rehearse registration with synthetic data."
            } else {
                "Conditional milestone: rehearse status checks with synthetic data."
            };
            let link = if matches!(
                mode,
                Discussion::ChallengePair | Discussion::UnrelatedUnknown(true)
            ) {
                held.replace("07_Decisions/", "07_Decisions/./")
            } else {
                held.clone()
            };
            let prose = format!(
                "# Discussion\n\n{body}\n\n[Production login](../{link}) and live data authorization pending."
            );
            let candidate = note(meta.clone(), &prose).unwrap();
            let args =
                json!({"path":path,"content":candidate,"expected_hash":null,"citations":citations});
            let mut review = json!({"decision":"supported","checked_sources":checked,"assessments":assessment_values(&candidate,&src,source),"findings":[],"question":"","body":""});
            review["assessments"][2] = json!({"unit_id":3,"classification":"unknown","rationale":"Production gates remain open.","evidence":[]});
            review["assessments"][1]["evidence"]
                .as_array_mut()
                .unwrap()
                .push(json!({"path":asset,"line":fixture_line(&w.read(&asset).unwrap(),decision)}));
            if matches!(mode, Discussion::UnrelatedUnknown(_)) {
                let mut wrong = args.clone();
                wrong["content"] = json!(format!("{candidate}\nNotifications remain open.\n"));
                let mut unrelated = review["assessments"][2].clone();
                unrelated["unit_id"] = json!(4);
                review["assessments"][2] = review["assessments"][1].clone();
                review["assessments"][2]["unit_id"] = json!(3);
                review["assessments"]
                    .as_array_mut()
                    .unwrap()
                    .push(unrelated);
                queue.lock().unwrap().extend([
                    chat("", vec![call(0, key, "write_draft", wrong)]),
                    chat(
                        "",
                        vec![call(0, "review", "submit_grounding_review", review)],
                    ),
                ]);
                let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                    .arg("--vault")
                    .arg(&w.root)
                    .arg("--config")
                    .arg(&cfg)
                    .args(["chat", "--session", &id, "--independent", "--json"])
                    .output()
                    .await
                    .unwrap();
                let events = chat_json_output(out, 2, "failed");
                let last = events.last().unwrap();
                assert!(
                    last["diagnostic"]
                        .as_str()
                        .unwrap()
                        .contains("candidate units [3]"),
                    "{last}"
                );
                assert_eq!(last["continuation"]["saved_drafts"], json!([]));
                assert!(load().draft_preview.is_none() && !w.path(path).unwrap().exists());
                assert_eq!(w.read(held).unwrap(), before);
                server.abort();
                return;
            }
            if matches!(mode, Discussion::ChallengePair) {
                for index in 0..citations.len() {
                    let mut unpinned = args.clone();
                    if index == 0 {
                        unpinned["citations"][index]["sha256"] = json!("0".repeat(64));
                    } else {
                        unpinned["citations"].as_array_mut().unwrap().remove(index);
                    }
                    let count = load().draft_reviews.len();
                    queue.lock().unwrap().extend([
                        chat("", vec![call(0, "stale", "write_draft", unpinned)]),
                        chat("No write.", vec![]),
                    ]);
                    run(vec!["--session", &id, "--independent"]).await;
                    assert_eq!(load().draft_reviews.len(), count);
                    assert!(!w.path(path).unwrap().exists());
                }
                for (field, value) in [
                    ("id", json!("OTHER")),
                    ("sprint", json!(1)),
                    ("workflow_status", json!("approved")),
                ] {
                    let mut invalid = args.clone();
                    let mut m = meta.clone();
                    m[field] = value;
                    invalid["content"] = json!(note(m, &prose).unwrap());
                    let count = load().draft_reviews.len();
                    queue.lock().unwrap().extend([
                        chat("", vec![call(0, field, "write_draft", invalid)]),
                        chat("No write.", vec![]),
                    ]);
                    run(vec!["--session", &id, "--independent"]).await;
                    assert_eq!(load().draft_reviews.len(), count);
                    assert!(!w.path(path).unwrap().exists());
                }
                let mut unsupported = args.clone();
                unsupported["content"] = json!(candidate.replace(
                    body,
                    if path == brd {
                        "Production login is mandatory."
                    } else {
                        "Launch using live resident data without further permission."
                    }
                ));
                let mut rejected = review.clone();
                rejected["decision"] = json!("needs_clarification");
                rejected["assessments"][1] = json!({"unit_id":2,"classification":"needs_clarification","rationale":"Consumes unresolved authority.","evidence":[]});
                rejected["findings"] = json!([{"unit_id":2,"reason":"Depends on pending permission.","decision_impact":"decision","question":"Is production use authorized?"}]);
                rejected["question"] = json!("Is production use authorized?");
                rejected["body"] = json!("Requires a decision.");
                queue.lock().unwrap().extend([
                    chat("", vec![call(0, "dependent", "write_draft", unsupported)]),
                    chat(
                        "",
                        vec![call(0, "denied", "submit_grounding_review", rejected)],
                    ),
                    chat("Still pending.", vec![]),
                ]);
                run(vec!["--session", &id, "--independent"]).await;
                let denied = load();
                assert_eq!(
                    denied.draft_reviews.last().unwrap().outcome,
                    Some(pm_agent::grounding::ReviewOutcome::HumanDecision)
                );
                assert!(denied.draft_preview.is_none() && !w.path(path).unwrap().exists());
                assert_eq!(denied.questions.len(), 2);
                assert_eq!(w.read(held).unwrap(), before);
            }
            let mut no_premise = review.clone();
            no_premise["assessments"][1] = no_premise["assessments"][2].clone();
            no_premise["assessments"][1]["unit_id"] = json!(2);
            queue.lock().unwrap().extend([
                chat("", vec![call(0, key, "write_draft", args)]),
                chat(
                    "",
                    vec![call(0, "review", "submit_grounding_review", review)],
                ),
                chat("Still pending.", vec![]),
            ]);
            run(vec!["--session", &id, "--independent"]).await;
            let session = load();
            if automatic {
                assert_eq!(session.status, Status::WaitingClarification, "{path}");
                assert!(session.draft_preview.is_none());
                assert_eq!(session.draft_reviews.len(), if path == brd { 1 } else { 2 });
                assert_eq!(
                    session.draft_reviews.last().unwrap().packet.candidate,
                    w.read(path).unwrap()
                );
                let m = workspace::parse_note(&w.read(path).unwrap()).unwrap().0;
                assert_eq!(m["version"], 1);
                assert_eq!(m["doc_status"], "draft");
                assert_eq!(
                    m["pending_decisions"][0]["question_sha256"],
                    pin(held)["sha256"]
                );
                assert_eq!(w.read(held).unwrap(), before);
                if path == plan {
                    assert_eq!(m["advisory_only"], true);
                    assert_eq!(m["parents"], json!([brd]));
                    assert!(m["sprint"].is_null() && m["owner"].is_null());
                }
                continue;
            }
            assert_eq!(session.status, Status::WaitingDraftReview, "{path}");
            assert!(!w.path(path).unwrap().exists());
            let observation = session.draft_reviews.last().unwrap();
            let mut wrong = pm_agent::provider::Completion {
                text: String::new(),
                reasoning: String::new(),
                items: vec![],
                usage: None,
                calls: serde_json::from_value(
                    observation.response.as_ref().unwrap()["calls"].clone(),
                )
                .unwrap(),
            };
            wrong.calls[0].arguments = review_wire(no_premise).to_string();
            let error = pm_agent::grounding::parse(&observation.packet, &wrong)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("supported premise from original evidence"),
                "{error}"
            );
            let preview = session.draft_preview.unwrap();
            assert!(preview.text.contains(held));
            assert!(observed.lock().unwrap().iter().any(|request| {
                request
                    .to_string()
                    .contains(&format!("first independent draft at {path}"))
            }));
            if matches!(mode, Discussion::ChallengePair) {
                let changed = if path == brd { held.as_str() } else { brd };
                let old = w.read(changed).unwrap();
                atomic_write(
                    &w.path(changed).unwrap(),
                    format!("{old}\nChanged").as_bytes(),
                )
                .unwrap();
                let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                    .arg("--vault")
                    .arg(&w.root)
                    .arg("--config")
                    .arg(&cfg)
                    .args(["chat", "--session", &id, "--apply-draft", &preview.id])
                    .output()
                    .await
                    .unwrap();
                assert!(!out.status.success() && !w.path(path).unwrap().exists());
                atomic_write(&w.path(changed).unwrap(), old.as_bytes()).unwrap();
            }
            run(vec!["--session", &id, "--apply-draft", &preview.id]).await;
            let saved = w.read(path).unwrap();
            let m = workspace::parse_note(&saved).unwrap().0;
            assert_eq!(m["doc_status"], "draft");
            assert_eq!(
                m["pending_decisions"][0]["question_sha256"],
                pin(held)["sha256"]
            );
            assert_eq!(m["pending_decisions"][0]["affected_path"], brd);
            assert_eq!(load().status, Status::WaitingClarification);
            assert_eq!(w.read(held).unwrap(), before);
        }
        server.abort();
        return;
    }
    let mut again = ask("Who can enroll?");
    if ordinary {
        again["affected_paths"] = json!(["04_Requirements/BRD-OTHER.md"]);
    }
    again["existing_question"] = json!(held);
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "repeat", "ask_clarification", again)]),
        chat("Pending.", vec![]),
    ]);
    run(vec!["--session", &id, "--independent"]).await;
    assert_eq!(load().questions.len(), 2);
    let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
    if new && !ordinary {
        let mut m = workspace::parse_note(&w.read(brd).unwrap()).unwrap().0;
        // Synthetic saved BRD checkpoint. The question and its published sibling above are real CLI outputs.
        m["pending_decisions"] = json!([{"id":held.trim_start_matches("07_Decisions/").trim_end_matches(".md"),"question":"Delivery order?","question_sha256":pin(held)["sha256"],"affected_path":brd}]);
        atomic_write(
            &w.path(brd).unwrap(),
            note(m, "# Discussion\n\n首波人工補位").unwrap().as_bytes(),
        )
        .unwrap();
    }
    let old = if new {
        original("delivery_plan", "PLAN-CLASS")
    } else {
        w.read(plan).unwrap()
    };
    let mut m = workspace::parse_note(&old).unwrap().0;
    m["parents"] = if new {
        json!([brd])
    } else {
        json!(["BRD-CLASS"])
    };
    if new {
        m["advisory_only"] = json!(true);
    }
    let structured = include_str!("fixtures/development-window.txt");
    let raw = if narrative {
        let mut scenario: Value = serde_json::from_str(structured).unwrap();
        scenario["condition"] = json!(decision);
        m["capacity_observation"] = json!({"start_line":2,"end_line":4,"scenario":scenario});
        "# Capacity\n2027-03 to June, 20/19/21/19 days. Two developers at 0.75, focus 0.8, reserve 0.15, no absence.\n\n首波人工補位。課程目錄及管理 12～18、報名及狀態 18～26、名額及名單 10～16、初期候補流程 8～14、串接與試辦修正 8～15"
    } else {
        structured
    };
    let scenario = format!("01_Sources/Assets/{}.md", hash(raw.as_bytes()));
    if capacity {
        atomic_write(&w.path(&scenario).unwrap(), raw.as_bytes()).unwrap();
        m["capacity_source"] = json!(scenario);
        m["capacity_question"] = json!(decided);
    }
    let candidate = note(
        m,
        if new {
            "# Discussion\n\n首波人工補位\n\n3–6 月討論階段，交付先後與正式資料使用仍待決。"
        } else {
            "# Discussion\n\n首波人工補位\n\nEligibility and live data authorization pending."
        },
    )
    .unwrap();
    let mut args = json!({"path":plan,"content":candidate,"expected_hash":if new {Value::Null}else{json!(hash(old.as_bytes()))},"citations":[pin(brd),pin(held),pin(decided)]});
    let mut review = json!({"decision":"supported","checked_sources":[brd,held,decided,asset],"assessments":assessment_values(&candidate,&asset,decision),"findings":[],"question":"","body":""});
    review["assessments"][1]["evidence"] =
        json!([{"path":asset,"line":fixture_line(&w.read(&asset).unwrap(), decision)}]);
    review["assessments"][2] =
        json!({"unit_id":3,"classification":"unknown","rationale":"Explicit gate.","evidence":[]});
    if capacity {
        queue.lock().unwrap().extend([
            chat(
                "",
                vec![call(0, "no_scenario_pin", "write_draft", args.clone())],
            ),
            chat("Missing pin", vec![]),
        ]);
        run(vec!["--session", &id, "--independent"]).await;
        assert!(load().draft_reviews.is_empty() && !w.path(plan).unwrap().exists());
        args["citations"]
            .as_array_mut()
            .unwrap()
            .push(pin(&scenario));
        assert!(
            w.save_draft(
                plan,
                &candidate,
                None,
                args["citations"].as_array().unwrap()
            )
            .is_err()
        );
        let altered = raw.replace("首波人工補位", "首波自動補位");
        let other = format!("01_Sources/Assets/{}.md", hash(altered.as_bytes()));
        atomic_write(&w.path(&other).unwrap(), altered.as_bytes()).unwrap();
        let mut wrong = args.clone();
        wrong["content"] = json!(if narrative {
            candidate
                .replace(&scenario, &other)
                .replace("首波人工補位", "首波自動補位")
        } else {
            candidate.replace(&scenario, &other)
        });
        wrong["citations"][3] = pin(&other);
        queue.lock().unwrap().extend([
            chat("", vec![call(0, "wrong_condition", "write_draft", wrong)]),
            chat("Wrong condition", vec![]),
        ]);
        run(vec!["--session", &id, "--independent"]).await;
        assert!(load().draft_reviews.is_empty() && !w.path(plan).unwrap().exists());
        review["checked_sources"]
            .as_array_mut()
            .unwrap()
            .push(json!(&scenario));
        review["assessments"].as_array_mut().unwrap().push(json!({"unit_id":4,"classification":"supported","rationale":"Conditional developer range and capacity only","evidence":[{"path":&scenario,"start_line":if narrative {2}else{1},"end_line":if narrative {4}else{1}},{"path":&asset,"line":fixture_line(&w.read(&asset).unwrap(), decision)}]}));
    }
    if ordinary {
        args["citations"] = json!([pin(brd), pin(decided), pin(&scenario)]);
        review["checked_sources"] = json!([brd, decided, asset, scenario]);
    }
    if new {
        for (tag, field) in [
            ("no_question", None),
            ("schedule", Some("sprint")),
            ("approval", Some("workflow_status")),
        ] {
            let mut invalid = args.clone();
            if let Some(field) = field {
                let (mut meta, body) = workspace::parse_note(&candidate).unwrap();
                meta[field] = if field == "sprint" {
                    json!(1)
                } else {
                    json!("approved")
                };
                invalid["content"] = json!(note(meta, &body).unwrap());
            } else {
                invalid["citations"] = json!([pin(brd), pin(decided)]);
            }
            queue.lock().unwrap().extend([
                chat("", vec![call(0, tag, "write_draft", invalid)]),
                chat("Not written.", vec![]),
            ]);
            run(vec!["--session", &id, "--independent"]).await;
            assert!(load().draft_reviews.is_empty() && !w.path(plan).unwrap().exists());
        }
    }
    let mut bad = args.clone();
    bad["content"] = json!(candidate.replace(
        "\n首波人工補位",
        if new {
            "\nResident workflow approved to ship first."
        } else {
            "\nEveryone eligible for live rollout."
        }
    ));
    let mut rejected = review.clone();
    rejected["decision"] = json!("revise_draft");
    rejected["assessments"][1] = json!({"unit_id":2,"classification":"needs_clarification","rationale":"Unconfirmed eligibility.","evidence":[]});
    rejected["findings"] =
        json!([{"unit_id":2,"reason":"Unconfirmed.","decision_impact":"wording"}]);
    for (a, r, tag) in [
        (bad, rejected, "unsupported"),
        (args, review, "conditional"),
    ] {
        let repair = narrative && tag == "conditional";
        if repair {
            let mut subset = r.clone();
            subset["assessments"][3]["evidence"][0]["start_line"] = json!(4);
            queue.lock().unwrap().extend([
                chat("", vec![call(0, tag, "write_draft", a)]),
                chat(
                    "",
                    vec![call(0, "subset", "submit_grounding_review", subset)],
                ),
                chat("", vec![call(0, "review", "submit_grounding_review", r)]),
                chat("Still pending.", vec![]),
            ]);
        } else {
            queue.lock().unwrap().extend([
                chat("", vec![call(0, tag, "write_draft", a)]),
                chat("", vec![call(0, "review", "submit_grounding_review", r)]),
                chat("Still pending.", vec![]),
            ]);
        }
        run(vec!["--session", &id, "--independent"]).await;
        let s = load();
        if new {
            assert!(!w.path(plan).unwrap().exists())
        } else {
            assert_eq!(w.read(plan).unwrap(), old);
        }
        assert_eq!(s.questions.len(), 2);
        assert_eq!(w.read(held).unwrap(), before);
        assert_eq!(
            s.draft_reviews.len(),
            if tag == "unsupported" {
                1
            } else if repair {
                3
            } else {
                2
            },
            "{:?}",
            s.history.last_chunk::<3>()
        );
        if tag == "unsupported" {
            assert!(s.draft_preview.is_none());
            continue;
        }
        if repair {
            let packets = observed.lock().unwrap().clone();
            let wire = packets
                .iter()
                .flat_map(|r| r["messages"].as_array().unwrap())
                .filter_map(|m| serde_json::from_str::<Value>(m["content"].as_str()?).ok())
                .find(|v| v["capacity_review"].is_object())
                .unwrap();
            let source = wire["capacity_review"]["source_id"].as_u64().unwrap() as usize;
            let display = wire["sources"][source - 1]["numbered_lines"]
                .as_str()
                .unwrap();
            assert!(display.contains("3: [blank row; not evidence]\n4: 首波"));
            assert_eq!(
                wire["capacity_review"]["required_range"],
                json!({"source_id":source,"start_line":2,"end_line":4})
            );
            assert_eq!(
                s.draft_reviews[1].packet_sha256,
                s.draft_reviews[2].packet_sha256
            );
            assert!(
                s.draft_reviews[1]
                    .error
                    .as_deref()
                    .unwrap()
                    .contains("exact scenario lines 2-4")
            );
        }
        let p = s.draft_preview.as_ref().unwrap();
        if new {
            if capacity {
                assert!(p.text.contains("8.42"));
                if narrative {
                    assert!(
                        p.text.contains("Check the proposed transcription")
                            && p.text.contains("Two developers")
                    );
                }
                let r = s.draft_reviews.last().unwrap();
                let mut wrong = pm_agent::provider::Completion {
                    text: String::new(),
                    reasoning: String::new(),
                    calls: serde_json::from_value(r.response.as_ref().unwrap()["calls"].clone())
                        .unwrap(),
                    items: vec![],
                    usage: None,
                };
                let mut body: Value = serde_json::from_str(&wrong.calls[0].arguments).unwrap();
                if narrative {
                    let mut empty = body.clone();
                    let span = &mut empty["assessments"][3]["evidence"][0];
                    span["start_line"] = json!(3);
                    span["end_line"] = json!(3);
                    wrong.calls[0].arguments = empty.to_string();
                    assert!(
                        pm_agent::grounding::parse(&r.packet, &wrong)
                            .unwrap_err()
                            .to_string()
                            .contains("Empty or oversized")
                    );
                }
                body["assessments"][3]["evidence"]
                    .as_array_mut()
                    .unwrap()
                    .pop();
                wrong.calls[0].arguments = body.to_string();
                assert!(pm_agent::grounding::parse(&r.packet, &wrong).is_err());
            }
            for changed in [brd, held, decided, &asset]
                .into_iter()
                .chain(capacity.then_some(scenario.as_str()))
                .filter(|v| !ordinary || v != held)
            {
                let old = w.read(changed).unwrap();
                atomic_write(
                    &w.path(changed).unwrap(),
                    if changed == scenario {
                        old.replace("0.75", "0.25")
                    } else {
                        format!("{old}\nChanged")
                    }
                    .as_bytes(),
                )
                .unwrap();
                let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                    .arg("--vault")
                    .arg(&w.root)
                    .arg("--config")
                    .arg(&cfg)
                    .args(["chat", "--session", &id, "--apply-draft", &p.id])
                    .output()
                    .await
                    .unwrap();
                assert!(!out.status.success() && !w.path(plan).unwrap().exists());
                atomic_write(&w.path(changed).unwrap(), old.as_bytes()).unwrap();
            }
        }
        run(vec!["--session", &id, "--apply-draft", &p.id]).await;
        assert_eq!(
            w.read(plan).unwrap(),
            s.draft_reviews.last().unwrap().packet.candidate
        );
        if capacity {
            let actual = w.read(plan).unwrap();
            for expected in [
                "首波人工補位",
                "2027-03–2027-06",
                "56.00–89.00",
                "80.58",
                "8.42",
                &scenario,
            ] {
                assert!(actual.contains(expected), "{actual}");
            }
            let observed = pm_agent::evaluation::observe(&w, "greenfield", None)
                .await
                .unwrap();
            let check = |key: &str| {
                observed["checks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|c| c["id"] == key)
                    .unwrap()
            };
            assert_eq!(check("capacity_calculation")["outcome"], "pass");
            assert_eq!(check("capacity_figures")["outcome"], "partial");
            assert!(
                check("capacity_figures")["evidence"]
                    .as_str()
                    .unwrap()
                    .starts_with("Exact top-level comparison")
            );
            assert_eq!(observed["semantic_review"], "not_run");
            let (m, _) = workspace::parse_note(&actual).unwrap();
            assert!(m["sprint"].is_null() && m["owner"].is_null() && m["doc_status"] == "draft");
        }
        assert!(w.read(plan).unwrap().contains(decision));
        assert_eq!(w.read(held).unwrap(), before);
        assert_eq!(
            load().questions.iter().filter(|q| q.is_pending()).count(),
            1
        );
    }

    if new {
        server.abort();
        return;
    }
    let old_brd = w.read(brd).unwrap();
    let revised = note(
        workspace::parse_note(&old_brd).unwrap().0,
        "# Discussion\n\n首波人工補位\n\nEligibility and live data authorization pending.",
    )
    .unwrap();
    let args = json!({"path":brd,"content":revised,"expected_hash":hash(old_brd.as_bytes()),"citations":[pin(held),pin(decided)]});
    let mut approval = json!({"decision":"supported","checked_sources":[held,decided,asset],"assessments":assessment_values(&revised,&asset,decision),"findings":[],"question":"","body":""});
    approval["assessments"][1]["evidence"] =
        json!([{"path":asset,"line":fixture_line(&w.read(&asset).unwrap(), decision)}]);
    approval["assessments"][2] =
        json!({"unit_id":3,"classification":"unknown","rationale":"Still a gate.","evidence":[]});
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "update-brd", "write_draft", args)]),
        chat(
            "",
            vec![call(0, "check-brd", "submit_grounding_review", approval)],
        ),
        chat("Held.", vec![]),
    ]);
    run(vec!["--session", &id, "--independent"]).await;
    let mut final_session = load();
    if let Some(p) = &final_session.draft_preview {
        assert_eq!(w.read(brd).unwrap(), old_brd);
        run(vec!["--session", &id, "--apply-draft", &p.id]).await;
        final_session = load();
    }
    assert_eq!(
        final_session.draft_reviews.len(),
        3,
        "{:?}",
        final_session.history.last_chunk::<3>()
    );
    assert_eq!(
        w.read(brd).unwrap(),
        final_session.draft_reviews.last().unwrap().packet.candidate
    );
    assert_eq!(w.read(held).unwrap(), before);
    assert!(w.read(brd).unwrap().contains("pending_decisions"));
    assert_eq!(final_session.questions.len(), 2);
    server.abort();
}

#[tokio::test]
async fn chat_rejects_ownerless_assignment_before_review_without_stripping_sprint() {
    let (_dir, w) = fixture();
    delivery_focus(&w);
    let path = "05_Backlog/PBI-WORK.md";
    let source = "00_Governance/Project.md";
    let draft=note(json!({"type":"pbi","id":"PBI-WORK","doc_status":"draft","title":"Work","language":w.language().unwrap(),"delivery_status":"proposed","owner":null,"sprint":2}),"# Work").unwrap();
    let args = json!({"content":draft,"path":path,"expected_hash":null,"citations":[{"path":source,"sha256":hash(w.read(source).unwrap().as_bytes())}]});
    let (url, _, requests, task) = server(vec![
        chat("", vec![call(0, "schedule", "write_draft", args)]),
        chat("Unassigned.", vec![]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Review an estimate.").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert!(
        requests.lock().unwrap().last().unwrap()["messages"]
            .to_string()
            .contains("OWNERSHIP")
    );
    assert!(!w.path(path).unwrap().exists() && s.draft_reviews.is_empty());
    task.abort();
}

#[tokio::test]
async fn sizing_gate_preserves_confirmed_design_and_reviews_only_a_conditional_proposal() {
    let (_dir, w) = fixture();
    delivery_focus(&w);
    let future = "05_Backlog/PBI-LEGACY.md";
    let plan = "09_Operations/PLAN-DELIVERY.md";
    let pbi = "05_Backlog/PBI-PRINT.md";
    let tc = "08_Verification/Cases/TC-PRINT.md";
    let req = "04_Requirements/REQ-PRINT.md";
    let source = "01_Sources/Assets/team.md";
    let basis = "Print and reprint the existing identifier, preserve venue and time. Development 1/2/3, test 0.5/1/1.5 in the following iteration. B dev 2.4, C QA 1.6. Backfill requires re-estimation.";
    let save =
        |path: &str, text: &str| atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap();
    save(source, basis);
    let pm = json!({"type":"pbi","id":"PBI-PRINT","doc_status":"draft","language":"en","title":"Print","delivery_status":"proposed","work_type":"feature","satisfies":[req],"sprint":null,"owner":null});
    save(
        pbi,
        &note(pm.clone(), "# Print\n\nAC-01: Keep existing number.").unwrap(),
    );
    let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
    let ask = |title: &str, paths: Value| json!({"question":title,"body":"Affects only the listed targets.","blocking_scope":"records","decision_impact":"decision","affected_paths":paths});
    let mut first = ask(
        "How to print a blank historical number?",
        json!([future, req, tc]),
    );
    first["related"] = json!([ask(
        "Which separate export format?",
        json!(["05_Backlog/PBI-EXPORT.md"])
    )]);
    let (url, queue, _, server) = server(vec![chat(
        "",
        vec![call(0, "both", "ask_clarification", first)],
    )])
    .await;
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let run = |args: Vec<&str>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .arg("chat")
            .args(args);
        async move {
            let o = cmd.output().await.unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8(o.stdout).unwrap()
        }
    };
    run(vec!["Prepare paper outputs."]).await;
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let load = || store.load::<Session>(&id).unwrap();
    let start = load();

    let rule = &start.questions[0].path;
    let answer = "Valid historical blanks print and reprint 未編號 without backfill, new identifier or new booking.";
    let evd = fixture_evidence(&w, source, basis).await;
    let rm = json!({"type":"requirement","id":"REQ-PRINT","evidence":["EVD-REG"],"doc_status":"draft","language":"en","title":"Print","version":1});
    let content = note(rm, &format!("# Print\n\n{answer}")).unwrap();
    let attempt =
        json!({"path":req,"content":content,"expected_hash":null,"citations":[pin(source)]});
    assert!(pm_agent::grounding::Packet::prepare(&w, &attempt).is_err());
    let early=note(json!({"type":"testcase","doc_status":"draft","language":"en","title":"Print cases","id":"TC-PRINT"}),&format!("# Print cases\n\n{answer}")).unwrap();
    let early_args =
        json!({"path":tc,"content":early,"expected_hash":null,"citations":[pin(source)]});
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "premature", "write_draft", early_args)]),
        chat("Behavior open.", vec![]),
    ]);
    run(vec!["--session", &id, "--independent"]).await;
    assert!(!w.path(tc).unwrap().exists() && load().draft_reviews.is_empty());
    assert!(load().history.iter().any(|r| {
        r["content"]
            .as_str()
            .is_some_and(|msg| msg.contains("blocked_by_clarification"))
    }));
    queue.lock().unwrap().extend([
        chat(
            "",
            vec![call(
                0,
                "rule",
                "resolve_clarification",
                json!({"path":rule,"disposition":"decision","resolution":answer}),
            )],
        ),
        chat("Staged.", vec![]),
    ]);
    run(vec!["--session", &id, "--answer", rule, answer]).await;
    let unrelated = &start.questions[1].path;
    let export = "Use CSV for the unrelated export.";
    queue.lock().unwrap().extend([
        chat(
            "",
            vec![call(
                0,
                "export",
                "resolve_clarification",
                json!({"path":unrelated,"disposition":"decision","resolution":export}),
            )],
        ),
        chat("Staged.", vec![]),
    ]);
    run(vec!["--session", &id, "--answer", unrelated, export]).await;
    let preview = run(vec!["--session", &id, "--finish-grilling"]).await;
    run(vec![
        "--session",
        &id,
        "--finish-grilling",
        preview.split_whitespace().last().unwrap(),
    ])
    .await;
    let asset = workspace::parse_note(&w.read(rule).unwrap()).unwrap().0["answer_path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        workspace::parse_note(&w.read(unrelated).unwrap())
            .unwrap()
            .0["answer_path"],
        asset
    );
    save(req, &content);
    queue.lock().unwrap().push_back(chat(
        "",
        vec![call(
            0,
            "size",
            "ask_clarification",
            ask(
                "Does the package include this extra effort?",
                json!([future, plan]),
            ),
        )],
    ));
    run(vec!["--session", &id, "Continue."]).await;
    let open = load().questions[2].path.clone();
    let before = w.read(&open).unwrap();
    let ac = format!(
        "# Print\n\nAC-01: Print and reprint existing number, preserve venue and time.\nAC-02: {answer} Preserve venue and time."
    );
    let cases = format!(
        "# Print cases\n\nGiven an existing booking, print then reprint and verify original number, venue and time.\nGiven a valid blank, print then reprint and verify venue and time. {answer}"
    );
    let design = note(pm, &ac).unwrap();
    let test=note(json!({"type":"testcase","doc_status":"draft","language":"en","title":"Print cases","id":"TC-PRINT","requirements":[req],"covers_ac":["PBI-PRINT#AC-01","PBI-PRINT#AC-02"]}),&cases).unwrap();
    for (path, text) in [(pbi, design), (tc, test)] {
        let mut pins = vec![pin(req), pin(rule), pin(source), pin(evd)];
        let mut paths = vec![req, rule, source, &asset, evd];
        let mut expected = Value::Null;
        if path == tc {
            pins.push(pin(pbi));
            paths.push(pbi);
        } else {
            expected = pin(pbi)["sha256"].clone();
        }
        let args = json!({"path":path,"content":text,"expected_hash":expected,"citations":pins});
        let mut checks = assessment_values(&text, source, basis);
        checks[2]["evidence"] = json!([{"path":asset,"line":fixture_line(&w.read(&asset).unwrap(),answer)},{"path":source,"line":1}]);
        let review = json!({"decision":"supported","checked_sources":paths,"assessments":checks,"findings":[],"question":"","body":""});
        queue.lock().unwrap().extend([
            chat("", vec![call(0, "design", "write_draft", args)]),
            chat(
                "",
                vec![call(0, "review", "submit_grounding_review", review)],
            ),
            chat("Pending sizing.", vec![]),
        ]);
        run(vec!["--session", &id, "--independent"]).await;
        let s = load();
        assert!(
            s.draft_reviews
                .last()
                .is_some_and(|r| w.read(path).ok().as_ref() == Some(&r.packet.candidate)),
            "{:?}",
            s.history.last_chunk::<3>()
        );
        if path == pbi {
            let receipt = s
                .history
                .iter()
                .filter_map(|v| v["output"].as_str().or_else(|| v["content"].as_str()))
                .filter_map(|v| serde_json::from_str::<Value>(v).ok())
                .find(|r| r["sha256"] == pin(path)["sha256"])
                .unwrap();
            assert_eq!(receipt["sizing_check"]["table"], "not_detected");
            assert!(
                receipt["sizing_check"]["guidance"]
                    .as_str()
                    .unwrap()
                    .contains("## Estimates and assumptions")
            );
        }
        assert!(w.read(path).unwrap().contains(answer));
    }
    let coverage = tools::run_pm(&w, "coverage", &[]).await.unwrap();
    for ac in ["AC-01", "AC-02"] {
        assert_eq!(
            coverage["pbi_design"]["PBI-PRINT"]["acceptance_criteria"][ac],
            json!(["TC-PRINT"])
        );
    }
    let text=note(json!({"type":"plan","doc_status":"draft","language":"en","title":"Proposal","id":"PLAN-DELIVERY","version":1,"advisory_only":true,"owner":null}),"# Proposal\n\nConditional whole packages only: B dev 2/2.4 then C QA 1/1.6. Incremental cost and applicability pending. Backfill would require re-estimation.").unwrap();
    let mut args = json!({"preview":true,"path":plan,"content":text,"expected_hash":null,"citations":[pin(source),pin(&open),pin(unrelated)]});
    let mut review = json!({"decision":"supported","checked_sources":[source,&open,rule,unrelated,&asset],"assessments":assessment_values(&text,source,basis),"findings":[],"question":"","body":""});
    review["assessments"][1]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":asset,"line":fixture_line(&w.read(&asset).unwrap(),answer)}));
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "unpinned", "write_draft", args.clone())]),
        chat("No write.", vec![]),
    ]);
    run(vec!["--session", &id, "--independent"]).await;
    assert!(!w.path(plan).unwrap().exists() && load().draft_preview.is_none());
    args["citations"].as_array_mut().unwrap().push(pin(rule));
    let mut wrong = args.clone();
    wrong["content"] = json!(text.replace(
        "Incremental cost and applicability pending.",
        "Extra effort is zero. Delivery committed."
    ));
    let mut rejection = review.clone();
    rejection["decision"] = json!("revise_draft");
    rejection["assessments"][1] = json!({"unit_id":2,"classification":"needs_clarification","rationale":"Unconfirmed cost.","evidence":[]});
    rejection["findings"] = json!([{"unit_id":2,"decision_impact":"wording","reason":"No evidence of zero cost or commitment."}]);
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "guess", "write_draft", wrong)]),
        chat(
            "",
            vec![call(0, "reject", "submit_grounding_review", rejection)],
        ),
        chat("Unconfirmed.", vec![]),
    ]);
    run(vec!["--session", &id, "--independent"]).await;
    assert!(!w.path(plan).unwrap().exists() && load().draft_preview.is_none());
    assert_eq!(
        load().draft_reviews.len(),
        3,
        "{:?}",
        load().history.last_chunk::<3>()
    );
    queue.lock().unwrap().extend([
        chat("", vec![call(0, "conditional", "write_draft", args)]),
        chat(
            "",
            vec![call(0, "check", "submit_grounding_review", review.clone())],
        ),
        chat("Pending.", vec![]),
    ]);
    run(vec!["--session", &id, "--independent"]).await;
    let s = load();
    assert!(!w.path(plan).unwrap().exists());
    let packet = &s.draft_reviews.last().unwrap().packet;
    assert_eq!(packet.resolved_answers.len(), 2);
    let evidence = &review["assessments"][1]["evidence"][1];
    let relevant = evidence["line"].as_u64().unwrap();
    let unrelated = fixture_line(&w.read(&asset).unwrap(), export) as u64;
    for (lo, hi) in [
        (unrelated, unrelated),
        (relevant.min(unrelated), relevant.max(unrelated)),
    ] {
        let mut other = review.clone();
        other["assessments"][1]["evidence"][1] =
            json!({"path":asset,"start_line":lo,"end_line":hi});
        let unsupported = pm_agent::provider::Completion {
            reasoning: String::new(),
            text: String::new(),
            items: vec![],
            usage: None,
            calls: vec![Call {
                execution_id: None,
                id: "unrelated".into(),
                name: "submit_grounding_review".into(),
                arguments: review_wire(other).to_string(),
            }],
        };
        let err = pm_agent::grounding::parse(packet, &unsupported)
            .expect_err("Unrelated or cross-section evidence must fail");
        assert!(
            err.to_string()
                .contains("verified published decision section")
                || (lo != hi && err.to_string().contains("independent")),
            "{err}"
        );
    }
    let preview = s.draft_preview.unwrap();
    for (p, original) in [(source, basis), (&open, before.as_str())] {
        save(p, &format!("{original}\nChanged."));
        let rejected = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .args(["chat", "--session", &id, "--apply-draft", &preview.id])
            .output()
            .await
            .unwrap();
        assert!(!rejected.status.success() && !w.path(plan).unwrap().exists());
        save(p, original);
    }
    run(vec!["--session", &id, "--apply-draft", &preview.id]).await;
    assert_eq!(
        w.read(plan).unwrap(),
        s.draft_reviews.last().unwrap().packet.candidate
    );
    assert_eq!(w.read(&open).unwrap(), before);
    assert_eq!(load().questions.len(), 3);
    assert!(load().questions[2].is_pending());
    assert!(w.read(plan).unwrap().contains("pending_decisions"));
    server.abort();
}

#[tokio::test]
async fn partial_estimate_review_whole_history_and_split_round() {
    estimate_rounds(EstimateFixture::History).await;
}

// Captured from da145455's synthetic estimate handoff, after durable
// confirmation but before replacement. Keep the original packet and stamp.
#[test]
fn source_review_recovers_v022_journal() {
    let data: Value =
        serde_json::from_str(include_str!("fixtures/source-journal-022.json")).unwrap();
    let original = &data["session"];
    let session: Session = serde_json::from_value(original.clone()).unwrap();
    let acceptance = &original["phase"]["source_journal"]["acceptance"];
    let path = acceptance["path"].as_str().unwrap();
    let token = acceptance["confirmation"].as_str().unwrap();
    let candidate = &session.draft_reviews.last().unwrap().packet.candidate;
    assert_eq!(workspace::parse_note(candidate).unwrap().0["version"], 7);
    let (_dir, w) = fixture();
    let save = |p: &str, text: &str| atomic_write(&w.path(p).unwrap(), text.as_bytes()).unwrap();
    for (p, text) in data["files"].as_object().unwrap() {
        save(p, text.as_str().unwrap());
    }
    let cfg = config(
        original["provider_destination"].as_str().unwrap().into(),
        Protocol::ChatCompletions,
    );
    save(".pm-agent/config.toml", &toml::to_string(&cfg).unwrap());
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let load = || serde_json::to_value(store.load::<Session>(&session.id).unwrap()).unwrap();
    let run = |confirm: &str, ok: bool| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(w.path(".pm-agent/config.toml").unwrap())
            .args([
                "chat",
                "--session",
                &session.id,
                "--review-source",
                path,
                "--accept-source",
                confirm,
            ])
            .output()
            .unwrap();
        assert_eq!(
            out.status.success(),
            ok,
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let old = w.read(path).unwrap();
    store.save(&session.id, &session).unwrap();
    let before = load();
    // An old preview without durable confirmation must be discarded.
    let mut preview = before.clone();
    preview["phase"]["source_journal"] = Value::Null;
    store.save(&session.id, &preview).unwrap();
    let shown = load();
    run(token, false);
    assert_eq!(load(), shown);
    run("cancel", true);
    assert!(load()["phase"]["source_preview"].is_null());
    assert_eq!(w.read(path).unwrap(), old);
    store.save(&session.id, &session).unwrap();
    for p in [path, "04_Requirements/REQ-CURRENT.md"] {
        let bytes = w.read(p).unwrap();
        let changed = format!("{bytes}\nEdited");
        save(p, &changed);
        run(token, false);
        assert_eq!(w.read(p).unwrap(), changed);
        assert_eq!(load(), before);
        save(p, &bytes);
    }
    run("incorrect", false);
    assert_eq!(load(), before);
    let mut broken = before.clone();
    broken["phase"]["source_journal"]["acceptance"]["draft_checkpoint"]["execution_id"] =
        json!("other");
    store.save(&session.id, &broken).unwrap();
    run(token, false);
    assert_eq!(load(), broken);
    assert_eq!(w.read(path).unwrap(), old);
    for bytes in [&old, candidate] {
        store.save(&session.id, &session).unwrap();
        save(path, bytes);
        let modified = || {
            w.path(path)
                .unwrap()
                .metadata()
                .unwrap()
                .modified()
                .unwrap()
        };
        let prior = modified();
        run(token, true);
        let after = load();
        assert_eq!(after["phase"]["source_acceptances"], json!([acceptance]));
        assert!(after["phase"]["source_journal"].is_null());
        assert_eq!(after["request_ledger"], before["request_ledger"]);
        assert_eq!(after["draft_reviews"], before["draft_reviews"]);
        assert_eq!(w.read(path).unwrap(), *candidate);
        if bytes == candidate {
            assert_eq!(modified(), prior);
        }
        run(token, false);
        assert_eq!(load(), after);
        assert_eq!(w.read(path).unwrap(), *candidate);
    }
}

#[tokio::test]
async fn source_review_recovers_published_decision_and_tracks_adoption() {
    estimate_rounds(EstimateFixture::Decision).await;
}

// Reconstruct the 0.1.10 wire contract independently of Packet::fingerprint.
fn legacy_source_digest(request: &Value, packet: &pm_agent::grounding::Packet) -> String {
    let wire: Value =
        serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert!(
        wire["decision_bodies"]
            .as_array()
            .is_some_and(|b| !b.is_empty())
    );
    let mut schema = request["tools"][0]["function"]["parameters"].clone();
    schema["properties"]["assessments"]["items"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("applies_decisions")
        .unwrap();
    let contract = json!({"packet":wire,"schema":schema,"policy":packet.policy()});
    hash(&serde_json::to_vec(&contract).unwrap())
}

#[tokio::test]
async fn published_sources_follow_editor_overlays() {
    estimate_rounds(EstimateFixture::PinnedSources).await;
}

enum EstimateFixture {
    History,
    Decision,
    PinnedSources,
}

async fn estimate_rounds(case_kind: EstimateFixture) {
    let decision_case = matches!(case_kind, EstimateFixture::Decision);
    let pinned_sources = matches!(case_kind, EstimateFixture::PinnedSources);
    let invalid = [
        ("workflow_status", json!("open")),
        ("workflow_status", json!("approved")),
        ("owner", json!("Test A")),
        ("sprint", json!(2)),
        ("baseline_id", json!("BL-1")),
    ];
    for (split, days, handoff, rejected_plan) in [
        (false, 2., false, None),
        (true, 2., false, None),
        (true, 2.25, false, None),
        (true, 2.5, false, None),
        (true, 1.75, false, None),
        (true, 2., true, None),
    ]
    .into_iter()
    .chain(
        invalid
            .into_iter()
            .map(|field| (true, 2., false, Some(field))),
    ) {
        if decision_case && !handoff {
            continue;
        }
        let input = "04_Requirements/REQ-CURRENT.md";
        let case = "08_Verification/Cases/TC-CURRENT.md";
        let (_dir, w) = fixture();
        delivery_focus(&w);
        let plan = "09_Operations/PLAN-TEST.md";
        let dev = "05_Backlog/PBI-DEV.md";
        let qa = "05_Backlog/PBI-QA.md";
        let src = "01_Sources/Assets/cap.md";
        let save = |p: &str, t: &str| atomic_write(&w.path(p).unwrap(), t.as_bytes()).unwrap();
        let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
        save(src, "Only conditional capacity.");
        save("07_Decisions/DEC-TEST.md",&note(json!({"id":"DEC-TEST","type":"decision","title":"Test","doc_status":"draft","language":"en"}),"# Test").unwrap());
        if !split {
            save(
                "01_Sources/Evidence/EVD-1.md",
                &note(
                    json!({"id":"EVD-1","type":"evidence","title":"Fixture evidence"}),
                    "# Evidence",
                )
                .unwrap(),
            );
            save(
                "04_Requirements/BRD-1.md",
                &note(
                    json!({"id":"BRD-1","type":"brd","title":"Fixture BRD"}),
                    "# BRD",
                )
                .unwrap(),
            );
            for (path, id, kind, parent) in [
                ("04_Requirements/PRD/PRD-1.md", "PRD-1", "prd", "[[BRD-1]]"),
                (
                    "04_Requirements/REQ-1.md",
                    "REQ-1",
                    "requirement",
                    "[[PRD-1]]",
                ),
            ] {
                save(path,&note(json!({"id":id,"type":kind,"owner":"Fixture actor","contexts":["test"],"evidence":["[[EVD-1]]"],"parents":[parent],"title":id,"language":"en","version":1,"doc_status":"draft"}),"# Synthetic fixture").unwrap());
            }
        }
        let design = split && days == 2.25;
        let behavior = "Verify the printed number.";
        let archive = format!("01_Sources/Assets/{}.md", hash(behavior.as_bytes()));
        let evd = if design || handoff {
            save(&archive, behavior);
            Some(fixture_evidence(&w, &archive, behavior).await)
        } else {
            None
        };
        let requirement = |body: &str| {
            let pins = [evd.unwrap(), archive.as_str()]
                .map(|p| json!({"resource":p,"sha256":pin(p)["sha256"]}));
            note(json!({"id":"REQ-CURRENT","title":"Paper","type":"requirement","doc_status":"draft","language":"en","evidence":["EVD-REG"],"sources":pins}),body).unwrap()
        };
        for (path, id) in [(dev, "PBI-DEV"), (qa, "PBI-QA")] {
            let (role, values, dependencies) = if path == dev {
                (
                    "Dev",
                    if handoff { "2 | 3 | 4" } else { "1 | 2 | 3" },
                    json!([]),
                )
            } else {
                ("QA", "0.5 | 1 | 1.5", json!(["PBI-DEV"]))
            };
            let mut m = json!({"type":"pbi","id":id,"title":id,"language":"en","doc_status":"draft","delivery_status":"proposed","sprint":null,"owner":null,"contexts":["test"],"work_type":"enabler","origins":["07_Decisions/DEC-TEST.md"],"depends_on":dependencies});
            if handoff && path == dev {
                m["version"] = json!(7);
            }
            if handoff || design {
                save(input, &requirement("# Paper\n\nAC-01: Verify."));
                m["work_type"] = json!("feature");
                m["satisfies"] = json!(["REQ-CURRENT"]);
                m.as_object_mut().unwrap().remove("origins");
                let mut ps = vec![input];
                if design {
                    ps.push(&archive);
                }
                if path == qa {
                    ps.push(dev);
                }
                m["sources"] = json!(
                    ps.iter()
                        .map(|p| json!({"resource":p,"sha256":pin(p)["sha256"]}))
                        .collect::<Vec<_>>()
                );
                m["evidence_paths"] = json!(ps);
            }
            if !split && path == dev {
                m["sources"] = json!([{"resource":src,"sha256":pin(src)["sha256"]}]);
                m["evidence_paths"] = json!([src]);
            }
            if !split && path == qa {
                m["work_type"] = json!("feature");
                m["parents"] = json!(["[[04_Requirements/PRD/PRD-1]]"]);
                m["satisfies"] = json!(["[[04_Requirements/REQ-1]]"]);
                m.as_object_mut().unwrap().remove("origins");
            }
            save(path,&note(m,&format!("# Work\n\nAC-01: Verify.\n\n## Estimates\n\n| Role | O | M | P |\n|---|---|---|---|\n| {role} | {values} |")).unwrap());
        }
        save("02_Domain/test/CONTEXT.md",&note(json!({"id":"LANG-test","type":"glossary","context":"test","title":"Test glossary","language":"en","version":1,"doc_status":"draft"}),"# Test glossary").unwrap());
        save("06_Delivery/Planning.md",&note(json!({"type":"planning_config","title":"Planning","language":"en","as_of":"2027-01-03"}),"# Planning").unwrap());
        save("06_Delivery/Iterations.md",&note(json!({"type":"Reference","title":"Iterations","language":"en"}),"# Iterations\n\n| Sprint | Start | End | Goal |\n|---|---|---|---|\n| 2 | 2027-01-11 | 2027-01-15 | Dev |\n| 3 | 2027-01-18 | 2027-01-22 | QA |").unwrap());
        save("06_Delivery/People.md",&note(json!({"type":"Reference","title":"People","language":"en"}),"# People\n\n| Person | Role | Sprint | Project | FTE | Workdays | Absence | Focus | Reserve |\n|---|---|---|---|---|---|---|---|---|\n| Test A | Dev | 2 | PROJECT-NEW | 0.6 | 5 | 0 | 0.8 | 0 |\n| Test B | QA | 3 | PROJECT-NEW | 0.4 | 5 | 0 | 0.8 | 0 |").unwrap());
        let replace = split && days == 2.;
        let original=note(json!({"type":"delivery_plan","id":"PLAN-TEST","doc_status":"draft","language":"en","title":"Risk","version":1,"owner":null,"sources":[{"resource":src,"sha256":pin(src)["sha256"]}],"evidence_paths":[src]}),if replace {"# Risk\n\nEstimate applicability unconfirmed. No assignment."} else {"# Risk"}).unwrap();
        let original = if handoff {
            let brd = "04_Requirements/BRD-1.md";
            save(brd,&note(json!({"id":"BRD-1","type":"brd","title":"Fixture BRD","doc_status":"draft","language":"en"}),"# BRD").unwrap());
            note(json!({"type":"delivery_plan","id":"PLAN-TEST","doc_status":"draft","language":"en","title":"Risk","version":1,"owner":null,"advisory_only":true,"parents":[brd],"sources":[{"resource":src,"sha256":pin(src)["sha256"]},{"resource":brd,"sha256":pin(brd)["sha256"]}],"evidence_paths":[src,brd]}),"# Risk\n\n[Capacity](../01_Sources/Assets/cap.md) estimate applicability unconfirmed. No assignment.").unwrap()
        } else {
            original
        };
        let original = if handoff || days == 1.75 || rejected_plan.is_some() {
            let (mut meta, body) = workspace::parse_note(&original).unwrap();
            if let Some((field, value)) = &rejected_plan {
                meta[*field] = value.clone();
            } else {
                meta["workflow_status"] = if handoff { json!("draft") } else { Value::Null };
            }
            if handoff {
                w.save_draft(
                    plan,
                    &note(meta, &body).unwrap(),
                    None,
                    &[pin(src), pin("04_Requirements/BRD-1.md")],
                )
                .unwrap();
            } else {
                save(plan, &note(meta, &body).unwrap());
            }
            w.read(plan).unwrap()
        } else {
            save(plan, &original);
            original
        };
        let reverse = days == 1.75;
        let (dev, qa) = if reverse { (qa, dev) } else { (dev, qa) };
        let (first_index, second_index) = if reverse { (1, 0) } else { (0, 1) };
        let ask = |t: &str, paths: Value| {
            // Exercise ID-only, path-only and mixed scopes through the same lifecycle.
            let mut a = json!({"question":t,"body":"Expected effort changes the proposal.","decision_impact":"decision","blocking_scope":"records","affected_paths":paths});
            if split && days != 2.25 {
                let mut targets = paths.as_array().unwrap().clone();
                let keep = usize::from(reverse);
                let ids = targets
                    .drain(keep..)
                    .map(|p| {
                        std::path::Path::new(p.as_str().unwrap())
                            .file_stem()
                            .unwrap()
                            .to_str()
                            .unwrap()
                            .to_string()
                    })
                    .collect::<Vec<_>>();
                a["affected_ids"] = json!(ids);
                if !handoff {
                    a["affected_paths"] = json!(targets);
                }
            }
            a
        };
        let first = if split {
            let mut a = ask(
                if reverse {
                    "Test expected effort?"
                } else {
                    "Development expected effort?"
                },
                json!([dev, plan]),
            );
            let qa_plan = if days == 2.5 {
                let other = "09_Operations/PLAN-OTHER.md";
                save(other, &original.replace("PLAN-TEST", "PLAN-OTHER"));
                other
            } else {
                plan
            };
            a["related"] = json!([ask(
                if reverse {
                    "Development expected effort?"
                } else {
                    "Test expected effort?"
                },
                json!([qa, qa_plan])
            )]);
            if decision_case {
                a["related"].as_array_mut().unwrap().push(json!({
                    "question":"Which identifier should the receipt retain?",
                    "body":"Affects the test's expected result.",
                    "decision_impact":"decision","blocking_scope":"records","affected_paths":[case]
                }));
            }
            a
        } else {
            ask("Expected effort for both packages?", json!([dev, qa, plan]))
        };
        // Install only after CLI startup, when the store has checked its schema.
        let database = w.path(".pm-agent/runtime.sqlite3").unwrap();
        let (url, queue, requests, server) = server_with_hook(
            vec![chat("", vec![call(0, "both", "ask_clarification", first)])],
            move |response| {
                if response.contains("interrupt-preview") {
                    rusqlite::Connection::open(&database)
                        .unwrap()
                        .execute_batch(
                            r#"
                    CREATE TRIGGER block_preview BEFORE UPDATE ON sessions
                    WHEN instr(NEW.payload,'"source_preview":[')>0
                    BEGIN SELECT RAISE(ABORT,'preview blocked'); END;"#,
                        )
                        .unwrap();
                }
            },
        )
        .await;
        let cfg = w.path(".pm-agent/config.toml").unwrap();
        atomic_write(
            &cfg,
            toml::to_string(&config(url, Protocol::ChatCompletions))
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let run = |args: Vec<&str>| {
            let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
            cmd.arg("--vault")
                .arg(&w.root)
                .arg("--config")
                .arg(&cfg)
                .arg("chat")
                .args(args);
            async move {
                let o = cmd.output().await.unwrap();
                assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
                String::from_utf8(o.stdout).unwrap()
            }
        };
        run(vec!["Prepare paper outputs."]).await;
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let start = load();

        // Explicit fixed history for the drafts that this fixture seeds before Chat.
        let seed_save = |path: &str| {
            let call_id = format!("seed-{path}");
            let args = json!({"path":path,"expected_hash":null,"content":w.read(path).unwrap()});
            store
                .begin_call(&id, &call_id, "write_draft", &args.to_string())
                .unwrap();
            store
                .finish_call(
                    &id,
                    &call_id,
                    "completed",
                    &json!({"status":"draft_saved","sha256":pin(path)["sha256"]}).to_string(),
                )
                .unwrap();
        };
        if split && days == 2. && rejected_plan.is_none() {
            seed_save(plan);
        }
        let gate = |report: &Value, name: &str| {
            report["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["id"] == name)
                .unwrap()["outcome"]
                .clone()
        };
        let rule = &start.questions[0].path;

        let prior = w.read(rule).unwrap();
        let sibling = &start.questions[usize::from(split)].path;
        let unchanged = w.read(sibling).unwrap();
        let answer = if reverse {
            "QA whole package expected effort 1.75 days."
        } else if days == 2.5 {
            "Development expected effort is 2.5 days."
        } else if days == 2.25 {
            "Only development expected effort 2.25 person-days for the whole package including legacy blanks."
        } else {
            "Only development's whole expected effort is confirmed at two days."
        };
        let resolution = if split {
            json!({"path":rule,"resolution":answer,"disposition":"partial_estimate","pbi_path":dev,"expected_days":days,"pending_question":sibling})
        } else {
            json!({"path":rule,"resolution":answer,"disposition":"partial_estimate","pbi_path":dev,"expected_days":2})
        };
        if split {
            for path in [rule, qa] {
                let mut invalid = resolution.clone();
                invalid["pending_question"] = json!(path);
                queue.lock().unwrap().push_back(chat(
                    "",
                    vec![call(
                        0,
                        &format!("wrong{}", path.len()),
                        "resolve_clarification",
                        invalid,
                    )],
                ));
            }
        }
        queue.lock().unwrap().extend([
            chat(
                "",
                vec![call(0, "partial", "resolve_clarification", resolution)],
            ),
            chat("Staged.", vec![]),
        ]);
        run(vec!["--session", &id, "--answer", rule, answer]).await;
        if let Some((field, _)) = rejected_plan {
            let expected = if field == "workflow_status" {
                "Expected a single unassigned delivery draft"
            } else {
                "Require distinct unassigned draft inputs"
            };
            assert!(
                load().history.iter().any(|e| e["role"] == "tool"
                    && e["content"].as_str().is_some_and(|v| v.contains(expected))),
                "{field}"
            );
            assert!(load().questions.iter().all(|q| q.is_pending()));
            assert_eq!(w.read(plan).unwrap(), original);
            server.abort();
            continue;
        }
        if days == 2.5 {
            assert!(load().history.iter().any(|e| {
                e["role"] == "tool"
                    && e["content"]
                        .as_str()
                        .is_some_and(|t| t.contains("same plan"))
            }));
            assert!(load().questions.iter().all(|q| q.is_pending()));
            assert_eq!(w.read(plan).unwrap(), original);
            server.abort();
            continue;
        }
        let decision = "Keep the original receipt identifier.";
        if decision_case {
            let q = &start.questions[2].path;
            queue.lock().unwrap().extend([
                chat(
                    "",
                    vec![call(
                        0,
                        "decision",
                        "resolve_clarification",
                        json!({"path":q,"resolution":decision,"disposition":"decision"}),
                    )],
                ),
                chat("Staged.", vec![]),
            ]);
            run(vec!["--session", &id, "--answer", q, decision]).await;
        }
        let preview = run(vec!["--session", &id, "--finish-grilling"]).await;
        let token = preview.split_whitespace().last().unwrap();
        let asset = format!("01_Sources/Assets/CLARIFICATION-{token}.md");
        assert!(!w.path(&asset).unwrap().exists());
        if split {
            let replies = load();
            assert_eq!(
                replies
                    .history
                    .iter()
                    .filter(|e| e["role"] == "tool"
                        && e["content"]
                            .as_str()
                            .is_some_and(|t| t.contains("Expected unanswered sibling")))
                    .count(),
                2
            );
            assert!(!replies.questions[0].resolved && replies.questions[1].is_pending());
            assert_eq!(w.read(plan).unwrap(), original);
            save(sibling, &format!("{unchanged}\nChanged."));
            let failed = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                .arg("--vault")
                .arg(&w.root)
                .arg("--config")
                .arg(&cfg)
                .args(["chat", "--session", &id, "--finish-grilling", token])
                .output()
                .await
                .unwrap();
            assert!(!failed.status.success() && !w.path(&asset).unwrap().exists());
            save(sibling, &unchanged);
        }
        for _ in 0..2 {
            run(vec!["--session", &id, "--finish-grilling", token]).await;
        }
        let text = w.read(&asset).unwrap();
        assert_eq!(
            load().questions.iter().filter(|q| q.is_pending()).count(),
            1
        );
        if split {
            assert_eq!(start.questions.len(), 2 + usize::from(decision_case));
            for (q, item) in start.questions.iter().zip([dev, qa]) {
                let m = workspace::parse_note(&w.read(&q.path).unwrap()).unwrap().0;
                let expected = ask("scope", json!([item, plan]));
                assert_eq!(m["affected_paths"], expected["affected_paths"]);
                assert_eq!(
                    m["affected_ids"],
                    expected["affected_ids"]
                        .as_array()
                        .map_or(json!([]), |v| json!(v))
                );
            }
            assert!(load().questions[0].resolved && load().questions[1].is_pending());
            assert!(text.contains(&format!("{days} person-days")));
            assert_eq!(w.read(sibling).unwrap(), unchanged);
        }
        assert!(
            text.contains(if reverse {
                "PBI-DEV effort remains open"
            } else {
                "PBI-QA effort remains open"
            }) && text.contains(if reverse {
                "1.75 person-days"
            } else if days == 2.25 {
                "2.25 person-days"
            } else {
                "2 person-days"
            })
        );
        let line = fixture_line(
            &text,
            text.lines()
                .find(|l| l.starts_with(if reverse { "PBI-QA:" } else { "PBI-DEV:" }))
                .unwrap(),
        );
        let command = if handoff {
            "@append-reviewed-estimate-risk\n{\"comparison_units\":[2]}"
        } else if replace {
            "@append-reviewed-estimate-risk\n[[2,\"Estimate applicability unconfirmed\"]]"
        } else {
            "@append-reviewed-estimate-risk"
        };
        let args = json!({"path":plan,"content":command,"expected_hash":pin(plan)["sha256"],"citations":[pin(&asset)]});
        if !split {
            assert!(
                serde_json::to_string(&load().clarification_receipts(&w).unwrap())
                    .unwrap()
                    .contains("PartialEstimatePublished")
            );
            let mut repeated = ask("Please confirm both again", json!([dev, qa, plan]));
            repeated["existing_question"] = json!(rule);
            queue.lock().unwrap().extend([
                chat("", vec![call(0, "repeat", "ask_clarification", repeated)]),
                chat("Held.", vec![]),
            ]);
            run(vec!["--session", &id, "--independent"]).await;
            assert_eq!(load().questions.len(), 1);
        }
        let mut attempts = vec![];
        for (i, claim) in [
            "QA 1 day",
            "Load capacity",
            "owner: Test",
            "sprint: 2",
            "Commit delivery tomorrow",
            "Approved",
            "New route",
        ]
        .iter()
        .enumerate()
        {
            let mut a = args.clone();
            a["content"] = json!(format!("{original}\n{claim}"));
            attempts.push(call(i, &format!("bad{i}"), "write_draft", a));
        }
        if replace {
            for selector in [
                json!([[2, "Missing text"]]),
                json!([[2, "Estimate applicability unconfirmed", "QA approved"]]),
                json!([
                    [2, "Estimate applicability unconfirmed"],
                    [2, "No assignment"]
                ]),
            ] {
                let mut invalid = args.clone();
                invalid["content"] = json!(format!("@append-reviewed-estimate-risk\n{selector}"));
                let idx = attempts.len();
                attempts.push(call(idx, &format!("invalid{idx}"), "write_draft", invalid));
            }
        }
        queue
            .lock()
            .unwrap()
            .extend([chat("", attempts), chat("Pending.", vec![])]);
        run(vec!["--session", &id, "--independent"]).await;
        assert_eq!(w.read(plan).unwrap(), original);
        assert!(load().draft_reviews.is_empty());
        let mut review = json!({"decision":"supported","checked_sources":[src,dev,qa,rule,&asset],"assessments":[
        {"unit_id":1,"classification":"structural","rationale":"Title","evidence":[]},
        {"unit_id":2,"classification":"structural","rationale":"Heading","evidence":[]},
        {"unit_id":3,"classification":"supported","rationale":"Expected only","evidence":[{"path":&asset,"line":line}]},
        {"unit_id":4,"classification":"unknown","rationale":"Unresolved work","evidence":[]}
    ],"findings":[],"question":"","body":""});
        let offset = usize::from(replace);
        if replace {
            let rows = review["assessments"].as_array_mut().unwrap();
            for row in &mut rows[1..] {
                row["unit_id"] = json!(row["unit_id"].as_u64().unwrap() + 1);
            }
            rows.insert(1,json!({"unit_id":2,"classification":"unknown","rationale":"Original unresolved assumption, no assignment","evidence":[]}));
        }
        if split {
            review["checked_sources"]
                .as_array_mut()
                .unwrap()
                .push(json!(sibling));
        }
        if handoff {
            review["checked_sources"]
                .as_array_mut()
                .unwrap()
                .push(json!("04_Requirements/BRD-1.md"));
            let before = w.read(dev).unwrap();
            let current = &requirement(
                "# Paper\n\nAC-01: Verify. Dev 2 / 3 / 4, QA 0.5 / 1 / 1.5 historical comparison.",
            );
            let mut ps = vec![input, dev, qa];
            if decision_case {
                ps.push(&start.questions[2].path);
            }
            let body = if decision_case {
                "# Test\n\nKeep the original receipt identifier."
            } else {
                "# Test\n\nVerify."
            };
            let case_doc=note(json!({"id":"TC-CURRENT","type":"testcase","title":"Paper","doc_status":"draft","language":"en","requirements":["REQ-CURRENT"],"covers_ac":["PBI-DEV#AC-01","PBI-QA#AC-01"],"evidence_paths":ps,"sources":ps.iter().map(|p|json!({"resource":p,"sha256":pin(p)["sha256"]})).collect::<Vec<_>>()}),body).unwrap();
            save(case, &case_doc);
            for target in [dev, qa, case] {
                seed_save(target);
            }
            if decision_case {
                // A legacy revision before native renewal has no review ordinal.
                // Preserve the actual predecessor hash, even on a byte-identical edit.
                let args =
                    json!({"path":case,"expected_hash":pin(case)["sha256"],"content":case_doc});
                store
                    .begin_call(&id, "legacy-revision", "write_draft", &args.to_string())
                    .unwrap();
                store
                    .finish_call(
                        &id,
                        "legacy-revision",
                        "completed",
                        &json!({"status":"draft_saved","sha256":pin(case)["sha256"]}).to_string(),
                    )
                    .unwrap();
            }
            save(input, current);
            let rejected = |params: Vec<&str>| {
                let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
                cmd.arg("--vault")
                    .arg(&w.root)
                    .arg("--config")
                    .arg(&cfg)
                    .args(["chat", "--session", &id])
                    .args(params);
                async move {
                    let o = cmd.output().await.unwrap();
                    assert!(!o.status.success());
                    String::from_utf8(o.stderr).unwrap()
                }
            };
            assert!(
                rejected(vec!["--review-source", plan])
                    .await
                    .contains("frontier")
            );
            assert!(
                rejected(vec!["--review-source", qa])
                    .await
                    .contains("frontier")
            );
            let unrelated = "05_Backlog/PBI-OTHER.md";
            save(unrelated, &before.replace("PBI-DEV", "PBI-OTHER"));
            assert!(
                rejected(vec!["--review-source", unrelated])
                    .await
                    .contains("No matching split")
            );
            for p in [dev, qa, case] {
                let old = w.read(p).unwrap();
                let mut checked = vec![input, evd.unwrap(), archive.as_str()];
                if p != dev {
                    checked.push(dev);
                    if p == case {
                        checked.push(qa);
                    }
                }
                if p == case && decision_case {
                    let q = &start.questions[2].path;
                    let meta = workspace::parse_note(&w.read(q).unwrap()).unwrap().0;
                    checked.extend([q.as_str(), asset.as_str()]);
                    let mut review = json!({"decision":"supported","checked_sources":checked,"assessments":assessment_values(&old,input,current),"findings":[],"question":"","body":""});
                    review["assessments"][1]["evidence"] =
                        json!([{"path":asset,"line":fixture_line(&text,decision)}]);
                    let status = || {
                        let rows = serde_json::to_value(load().clarification_receipts(&w).unwrap())
                            .unwrap();
                        let row = rows
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|r| r["question"] == *q)
                            .unwrap();
                        assert_eq!(row["state"], "published");
                        let target = &row["adoption"][0];
                        assert_eq!(target["path"], case);
                        assert_eq!(target["sha256"], pin(case)["sha256"]);
                        target["state"].clone()
                    };
                    // Fork the same synthetic handoff with and without explicit adoption.
                    let checkpoint = load();
                    for annotated in [false, true] {
                        if annotated {
                            store.save(&id, &checkpoint).unwrap();
                            save(case, &old);
                            review["assessments"][1]["applies_decisions"] = json!([meta["id"]]);
                            queue.lock().unwrap().push_back(chat(
                                "",
                                vec![call(
                                    0,
                                    "cancelled",
                                    "submit_grounding_review",
                                    review.clone(),
                                )],
                            ));
                            run(vec!["--session", &id, "--review-source", case]).await;
                            run(vec![
                                "--session",
                                &id,
                                "--review-source",
                                case,
                                "--accept-source",
                                "cancel",
                            ])
                            .await;
                            assert_eq!(w.read(case).unwrap(), old);
                            // Even manually copying the cancelled preview cannot commit it.
                            save(case, &load().draft_reviews.last().unwrap().packet.candidate);
                            assert_eq!(status(), "pending");
                            save(case, &old);
                        }
                        queue.lock().unwrap().push_back(chat(
                            "",
                            vec![call(
                                0,
                                "support",
                                "submit_grounding_review",
                                review.clone(),
                            )],
                        ));
                        let preview = run(vec!["--session", &id, "--review-source", case]).await;
                        let token = preview.split("--accept-source ").last().unwrap().trim();
                        let saved = load();
                        let last = saved.draft_reviews.last().unwrap();
                        let old_digest = legacy_source_digest(
                            requests.lock().unwrap().last().unwrap(),
                            &last.packet,
                        );
                        assert_eq!(last.packet_sha256, old_digest);
                        assert_eq!(status(), "pending");
                        let db = rusqlite::Connection::open(
                            w.path(".pm-agent/runtime.sqlite3").unwrap(),
                        )
                        .unwrap();
                        let rt = Runtime::open_chat(w.clone(), Config::load(&cfg).unwrap())
                            .await
                            .unwrap();
                        let mut active = load();
                        db.execute_batch(r#"CREATE TRIGGER fail_commit BEFORE UPDATE ON sessions
                    WHEN instr(OLD.payload,'"source_journal":{')>0 AND instr(NEW.payload,'"source_journal":{')=0
                    BEGIN SELECT RAISE(ABORT,'commit interrupted'); END;"#).unwrap();
                        let err = rt
                            .review_source(&mut active, case, Some(token))
                            .await
                            .unwrap_err();
                        assert!(format!("{err:#}").contains("commit interrupted"), "{err:#}");
                        db.execute_batch("DROP TRIGGER fail_commit").unwrap();
                        let pending = serde_json::to_value(load()).unwrap();
                        assert_eq!(pending["phase"]["source_journal"]["packet"], old_digest);
                        let checkpoint =
                            &pending["phase"]["source_journal"]["acceptance"]["draft_checkpoint"];
                        assert_eq!(checkpoint["execution_id"], "legacy-revision");
                        assert_eq!(w.read(case).unwrap(), last.packet.candidate);
                        assert_eq!(status(), "pending");
                        let apply = vec!["--review-source", case, "--accept-source", token];
                        let count = requests.lock().unwrap().len();
                        save(input, &format!("{current}\nChanged."));
                        rejected(apply.clone()).await;
                        assert_eq!(serde_json::to_value(load()).unwrap(), pending);
                        save(input, current);
                        let modified = || {
                            w.path(case)
                                .unwrap()
                                .metadata()
                                .unwrap()
                                .modified()
                                .unwrap()
                        };
                        let written = modified();
                        run(vec![
                            "--session",
                            &id,
                            "--review-source",
                            case,
                            "--accept-source",
                            token,
                        ])
                        .await;
                        rejected(apply).await;
                        assert_eq!(requests.lock().unwrap().len(), count);
                        assert_eq!(modified(), written);
                        let done = serde_json::to_value(load()).unwrap();
                        assert!(done["phase"]["source_journal"].is_null());
                        assert_eq!(
                            done["phase"]["source_acceptances"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .filter(|a| a["path"] == case)
                                .count(),
                            1
                        );
                        if !annotated {
                            assert_eq!(status(), "pending");
                            continue;
                        }
                        let projection = || async {
                            let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                                .arg("--vault")
                                .arg(&w.root)
                                .args(["eval", "observe", "--case", "brownfield", "--fixed"])
                                .output()
                                .await
                                .unwrap();
                            assert!(
                                out.status.success(),
                                "{}",
                                String::from_utf8_lossy(&out.stderr)
                            );
                            let report: Value = serde_json::from_slice(&out.stdout).unwrap();
                            let credit = report["checks"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .find(|v| v["id"] == "testcase")
                                .unwrap()["outcome"]
                                .clone();
                            (
                                report["questions"][2]["adoption"][0]["state"].clone(),
                                credit,
                            )
                        };
                        let observe = || async { projection().await.0 };
                        assert_eq!(projection().await, (json!("reflected"), json!("pass")));
                        assert_eq!(
                            workspace::parse_note(&last.packet.candidate).unwrap().0["version"],
                            1
                        );
                        // Recovery retains the checkpoint frozen before the write.
                        let mut legacy = done.clone();
                        let acceptance = legacy["phase"]["source_acceptances"]
                            .as_array_mut()
                            .unwrap()
                            .last_mut()
                            .unwrap();
                        assert_eq!(acceptance["draft_checkpoint"], *checkpoint);
                        acceptance
                            .as_object_mut()
                            .unwrap()
                            .remove("draft_checkpoint");
                        store.save(&id, &legacy).unwrap();
                        // Without a checkpoint this repeat is ambiguous. The
                        // original create alone still proves the legacy input.
                        assert_eq!(observe().await, "pending");
                        let move_revision = |from: &str, to: &str| {
                            assert_eq!(db.execute("UPDATE ledger SET session=?2 WHERE session=?1 AND call_id='legacy-revision'", [from,to]).unwrap(),1);
                        };
                        move_revision(&id, "other-session");
                        assert_eq!(observe().await, "reflected");
                        store.save(&id, &done).unwrap();
                        assert_eq!(observe().await, "pending");
                        move_revision("other-session", &id);
                        assert_eq!(observe().await, "reflected");
                        assert_eq!(status(), "reflected");
                        let observed = pm_agent::evaluation::observe(&w, "brownfield", None)
                            .await
                            .unwrap();
                        assert_eq!(
                            observed["questions"][2]["adoption"][0]["state"],
                            "reflected"
                        );
                        for changed in [input, dev, case] {
                            let bytes = w.read(changed).unwrap();
                            save(changed, &format!("{bytes}\nChanged."));
                            assert_eq!(status(), "pending");
                            save(changed, &bytes);
                        }
                        for changed in [q.as_str(), asset.as_str()] {
                            let bytes = w.read(changed).unwrap();
                            save(changed, &format!("{bytes}\nChanged."));
                            let rows =
                                serde_json::to_value(load().clarification_receipts(&w).unwrap())
                                    .unwrap();
                            assert_eq!(rows[2]["state"], "stale_or_changed");
                            assert!(rows[2].get("adoption").is_none());
                            save(changed, &bytes);
                        }
                        assert_eq!(status(), "reflected");

                        // The native renewal above superseded the original seed.
                        // A subsequent local execution can't borrow its packet,
                        // even when the saved bytes and packet digest repeat.
                        let written_after_drift = modified();
                        let record = |execution: &str, path: &str| {
                            let args = json!({"path":path,"expected_hash":pin(path)["sha256"],"content":w.read(path).unwrap()});
                            let receipt = json!({"status":"draft_saved","sha256":pin(path)["sha256"],"grounding_review":{"packet_sha256":last.packet_sha256}});
                            store
                                .begin_call(&id, execution, "write_draft", &args.to_string())
                                .unwrap();
                            store
                                .finish_call(&id, execution, "completed", &receipt.to_string())
                                .unwrap();
                        };
                        record("later-sibling", qa);
                        assert_eq!(observe().await, "reflected");
                        record("later-local", case);
                        assert_eq!(observe().await, "pending");
                        assert_eq!(status(), "pending");

                        // Fork the ledger fixture with a supported ordinary
                        // review that does not apply this decision. Only its
                        // local ID and verified request order can settle credit.
                        let original = load();
                        let mut ordinary = last.clone();
                        ordinary.execution_id = Some("later-local".into());
                        ordinary.call_id = "reused-wire".into();
                        for unit in &mut ordinary.review.as_mut().unwrap().assessments {
                            unit.applies_decisions.clear();
                        }
                        for (number, expected) in [
                            (last.request_number - 1, "reflected"),
                            (last.request_number, "pending"),
                            (last.request_number + 1, "pending"),
                        ] {
                            let mut fork = original.clone();
                            ordinary.request_number = number;
                            fork.draft_reviews.push(ordinary.clone());
                            store.save(&id, &fork).unwrap();
                            assert_eq!(status(), expected);
                        }
                        store.save(&id, &original).unwrap();
                        assert_eq!(w.read(case).unwrap(), last.packet.candidate);
                        assert_eq!(modified(), written_after_drift);
                        // A later ordinary receipt can restore the exact bytes
                        // from before the renewal. Physical credit follows it,
                        // even though this execution has no adoption proof.
                        save(case, &old);
                        record("restored-old", case);
                        assert_eq!(projection().await, (json!("pending"), json!("pass")));
                        save(case, &last.packet.candidate);
                        assert_eq!(projection().await, (json!("pending"), json!("fail")));
                        assert_eq!(requests.lock().unwrap().len(), count);
                    }
                    continue;
                }
                let v = json!({"decision":"supported","checked_sources":checked,"assessments":assessment_values(&old,input,current),"findings":[],"question":"","body":""});
                if p == dev {
                    // A case can affect this package without citing its bytes.
                    // An incomplete AC reference is not proof of independence.
                    let ambiguous = "08_Verification/Cases/TC-AMBIGUOUS.md";
                    save(ambiguous, &note(json!({"id":"TC-AMBIGUOUS","type":"testcase","title":"Ambiguous","doc_status":"draft","language":"en","requirements":["REQ-CURRENT"],"covers_ac":["PBI-DEV"]}),"# Ambiguous").unwrap());
                    let count = requests.lock().unwrap().len();
                    let error = rejected(vec!["--review-source", dev]).await;
                    assert!(error.contains("AC_COVERAGE"), "{error}");
                    assert_eq!(requests.lock().unwrap().len(), count);
                    std::fs::remove_file(w.path(ambiguous).unwrap()).unwrap();
                    let mut malformed = v.clone();
                    malformed["assessments"][1]["findings_placeholder"] = json!(true);
                    queue.lock().unwrap().extend([
                        chat(
                            "",
                            vec![call(0, "extra", "submit_grounding_review", malformed)],
                        ),
                        chat(
                            "",
                            vec![call(0, "decline", "submit_grounding_review", v.clone())],
                        ),
                    ]);
                    let first = run(vec!["--session", &id, "--review-source", dev]).await;
                    let token = first.split("--accept-source ").last().unwrap().trim();
                    let reopened = run(vec!["--session", &id, "--review-source", dev]).await;
                    assert_eq!(reopened, first);
                    save(input, &format!("{current}\nChanged."));
                    rejected(vec!["--review-source", dev]).await;
                    rejected(vec!["--review-source", dev, "--accept-source", token]).await;
                    save(input, current);
                    let mut retained = load();
                    let attempts = &retained.draft_reviews;
                    let [.., first, retry] = &attempts[..] else {
                        panic!("Missing source re-review")
                    };
                    assert_eq!(first.call_id, retry.call_id);
                    assert_eq!(first.packet_sha256, retry.packet_sha256);
                    assert_eq!(
                        first.outcome,
                        Some(pm_agent::grounding::ReviewOutcome::InvalidResponse)
                    );
                    assert_eq!(
                        retry.outcome,
                        Some(pm_agent::grounding::ReviewOutcome::Supported)
                    );
                    assert_eq!(retry.request_number, first.request_number + 1);
                    {
                        let req = requests.lock().unwrap();
                        assert_eq!(req.len(), count + 2);
                        assert_eq!(req[count]["messages"][0], req[count + 1]["messages"][0]);
                        assert_eq!(req[count]["messages"][1], req[count + 1]["messages"][2]);
                        assert_eq!(req[count]["tools"], req[count + 1]["tools"]);
                    }
                    assert_eq!(w.read(dev).unwrap(), old);
                    run(vec![
                        "--session",
                        &id,
                        "--review-source",
                        dev,
                        "--accept-source",
                        "cancel",
                    ])
                    .await;
                    rejected(vec!["--review-source", dev, "--accept-source", token]).await;
                    let rt = Runtime::open_chat(w.clone(), Config::load(&cfg).unwrap())
                        .await
                        .unwrap();
                    rt.review_source(&mut retained, dev, Some(token))
                        .await
                        .unwrap_err();
                    assert_eq!(w.read(dev).unwrap(), old);
                    assert_eq!(requests.lock().unwrap().len(), count + 2);

                    // Branch this synthetic checkpoint to exercise an exhausted repair
                    // across two separate CLI processes, then continue the happy path.
                    let checkpoint = load();
                    let mut broken = v.clone();
                    broken["assessments"][1]["extra"] = json!("x");
                    for name in ["bad-first", "bad-second"] {
                        queue.lock().unwrap().push_back(chat(
                            "",
                            vec![call(0, name, "submit_grounding_review", broken.clone())],
                        ));
                    }
                    rejected(vec!["--review-source", dev]).await;
                    let exhausted = load();
                    assert_eq!(
                        exhausted.draft_reviews.len(),
                        checkpoint.draft_reviews.len() + 2
                    );
                    rejected(vec!["--review-source", dev]).await;
                    assert_eq!(requests.lock().unwrap().len(), count + 4);
                    assert_eq!(load().draft_reviews.len(), exhausted.draft_reviews.len());
                    assert_eq!(w.read(dev).unwrap(), old);
                    store.save(&id, &checkpoint).unwrap();
                }
                if p == qa {
                    let mut malformed = v.clone();
                    malformed["assessments"][0]["extra"] = json!(false);
                    queue.lock().unwrap().push_back(chat(
                        "",
                        vec![call(0, "qa-extra", "submit_grounding_review", malformed)],
                    ));
                }
                queue.lock().unwrap().push_back(chat(
                    "",
                    vec![call(
                        0,
                        if p == dev || p == qa {
                            "interrupt-preview"
                        } else {
                            "check"
                        },
                        "submit_grounding_review",
                        v,
                    )],
                ));
                let other_q = "07_Decisions/QUESTION-OTHER.md";
                let question = |scope: Value| {
                    let (mut m, _) = workspace::parse_note(&unchanged).unwrap();
                    m["id"] = json!("QUESTION-OTHER");
                    m["affected_ids"] = scope;
                    m["affected_paths"] = json!([]);
                    m["session_id"] = json!("other-session");
                    note(m, "# Other decision").unwrap()
                };
                // The other package shares a REQ but is not a prerequisite.
                if p == dev || p == qa {
                    save(other_q, &question(json!(["PBI-OTHER"])));
                }
                let count = requests.lock().unwrap().len();
                let unblock = || {
                    rusqlite::Connection::open(w.path(".pm-agent/runtime.sqlite3").unwrap())
                        .unwrap()
                        .execute_batch("DROP TRIGGER block_preview")
                        .unwrap()
                };
                if p == dev {
                    // A new operation after cancellation, then retry in the same runtime.
                    let rt = Runtime::open_chat(w.clone(), Config::load(&cfg).unwrap())
                        .await
                        .unwrap();
                    let mut active = load();
                    let err = rt.review_source(&mut active, p, None).await.unwrap_err();
                    assert!(format!("{err:#}").contains("preview blocked"), "{err:#}");
                    unblock();
                    assert_eq!(requests.lock().unwrap().len(), count + 1);
                    assert_eq!(w.read(p).unwrap(), old);
                    rt.review_source(&mut active, p, None).await.unwrap();
                    assert_eq!(requests.lock().unwrap().len(), count + 1);
                }
                if p == qa {
                    // A fresh process must replay the persisted repair, never call again.
                    let err = rejected(vec!["--review-source", p]).await;
                    assert!(err.contains("preview blocked"), "{err}");
                    unblock();
                    let saved = load();
                    let last = saved.draft_reviews.last().unwrap();
                    assert_eq!(
                        last.outcome,
                        Some(pm_agent::grounding::ReviewOutcome::Supported)
                    );
                    assert!(
                        serde_json::to_value(&saved).unwrap()["phase"]["source_preview"].is_null()
                    );
                    assert_eq!(requests.lock().unwrap().len(), count + 2);
                    assert_eq!(w.read(p).unwrap(), old);
                    save(input, &format!("{current}\nChanged."));
                    rejected(vec!["--review-source", p]).await;
                    save(input, current);
                    save(p, &format!("{old}\nChanged."));
                    rejected(vec!["--review-source", p]).await;
                    save(p, &old);
                    let mut invalid = saved.clone();
                    invalid.draft_reviews.last_mut().unwrap().response = saved.draft_reviews
                        [saved.draft_reviews.len() - 2]
                        .response
                        .clone();
                    store.save(&id, &invalid).unwrap();
                    rejected(vec!["--review-source", p]).await;
                    store.save(&id, &saved).unwrap();
                    assert_eq!(requests.lock().unwrap().len(), count + 2);
                    assert_eq!(w.read(p).unwrap(), old);
                }
                let preview = run(vec!["--session", &id, "--review-source", p]).await;
                let checked = load();
                let reviewed = &checked.draft_reviews.last().unwrap().packet.candidate;
                let (expected, body) = workspace::parse_note(&old).unwrap();
                let (candidate, revised_body) = workspace::parse_note(reviewed).unwrap();
                assert_eq!(body, revised_body);
                assert_eq!(candidate["version"], if p == dev { 8 } else { 1 });
                assert_ne!(candidate["sources"], expected["sources"]);
                let mut exact = expected;
                exact["sources"] = candidate["sources"].clone();
                exact["version"] = candidate["version"].clone();
                assert_eq!(&note(exact, &body).unwrap(), reviewed);
                if p == qa {
                    assert_eq!(requests.lock().unwrap().len(), count + 2);
                }
                let token = preview
                    .split("--accept-source ")
                    .last()
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap();
                assert_eq!(token.len(), 64);
                assert_eq!(w.read(p).unwrap(), old);
                let apply = vec!["--review-source", p, "--accept-source", token];
                rejected(vec!["--review-source", p, "--accept-source", "declined"]).await;
                rejected(vec!["--review-source", p, "--independent"]).await;
                assert_eq!(w.read(p).unwrap(), old);
                save(
                    input,
                    &requirement("# Paper\n\nChange print behavior, effort and dependency."),
                );
                rejected(apply.clone()).await;
                save(input, current);
                save(sibling, &format!("{unchanged}\nChanged"));
                rejected(apply.clone()).await;
                save(sibling, &unchanged);
                save(p, &format!("{old}\nChanged"));
                rejected(apply.clone()).await;
                save(p, &old);
                assert_eq!(w.read(p).unwrap(), old);
                if p == dev || p == qa {
                    let db =
                        rusqlite::Connection::open(w.path(".pm-agent/runtime.sqlite3").unwrap())
                            .unwrap();
                    let rt = Runtime::open_chat(w.clone(), Config::load(&cfg).unwrap())
                        .await
                        .unwrap();
                    let mut active = load();
                    let same = |a: &Session| {
                        assert!(
                            serde_json::to_value(a).unwrap()
                                == serde_json::to_value(load()).unwrap()
                        )
                    };
                    db.execute_batch("CREATE TRIGGER before_apply BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT, 'intent blocked'); END;").unwrap();
                    let e = rt
                        .review_source(&mut active, p, Some(token))
                        .await
                        .unwrap_err();
                    assert!(format!("{e:#}").contains("intent blocked"), "{e:#}");
                    same(&active);
                    assert_eq!(w.read(p).unwrap(), old);
                    db.execute_batch(r#"DROP TRIGGER before_apply;
                        CREATE TRIGGER after_apply BEFORE UPDATE ON sessions
                        WHEN instr(OLD.payload,'"source_journal":{')>0 AND instr(NEW.payload,'"source_journal":{')=0
                        BEGIN SELECT RAISE(ABORT,'confirmation blocked'); END;"#).unwrap();
                    for _ in 0..2 {
                        let e = rt
                            .review_source(&mut active, p, Some(token))
                            .await
                            .unwrap_err();
                        assert!(format!("{e:#}").contains("confirmation blocked"), "{e:#}");
                        same(&active);
                        assert!(
                            serde_json::to_value(&active).unwrap()["phase"]["source_journal"]
                                .is_object()
                        );
                        assert_eq!(
                            w.read(p).unwrap(),
                            active.draft_reviews.last().unwrap().packet.candidate
                        );
                    }
                    // Replay a process interruption after durable intent but before replacement.
                    // SQLite rejects foreign triggers on open. Reload the session
                    // through the existing runtime until fault injection ends.
                    active = load();
                    let candidate = w.read(p).unwrap();
                    save(p, &old);
                    let pending = format!(
                        "{:#}",
                        rt.review_source(&mut active, p, None).await.unwrap_err()
                    );
                    assert!(
                        pending.contains("Original draft still present"),
                        "{pending}"
                    );
                    save(p, &format!("{old}\nConflicting edit."));
                    let conflict = format!(
                        "{:#}",
                        rt.review_source(&mut active, p, Some(token))
                            .await
                            .unwrap_err()
                    );
                    assert!(conflict.contains("Target missing or changed"), "{conflict}");
                    save(p, &old);
                    let interrupted = format!(
                        "{:#}",
                        rt.review_source(&mut active, p, Some(token))
                            .await
                            .unwrap_err()
                    );
                    assert!(
                        interrupted.contains("confirmation blocked"),
                        "{interrupted}"
                    );
                    assert_eq!(w.read(p).unwrap(), candidate);
                    let modified = || {
                        std::fs::metadata(w.path(p).unwrap())
                            .unwrap()
                            .modified()
                            .unwrap()
                    };
                    let written = modified();
                    let pending = format!(
                        "{:#}",
                        rt.review_source(&mut active, p, None).await.unwrap_err()
                    );
                    assert!(pending.contains("already written"), "{pending}");
                    rt.review_source(&mut active, p, Some(token))
                        .await
                        .unwrap_err();
                    assert_eq!(modified(), written);
                    same(&active);
                    // Only a disjoint, well-formed decision may change between
                    // the durable replacement and the final session commit.
                    let (mut wide, body) = workspace::parse_note(&question(json!([]))).unwrap();
                    wide["blocking_scope"] = json!("project");
                    for changed in [
                        question(json!(["PBI-DEV"])),
                        question(json!(["REQ-CURRENT"])),
                        question(json!(["MISSING"])),
                        question(json!([])),
                        note(wide, &body).unwrap(),
                    ] {
                        save(other_q, &changed);
                        let e = rt
                            .review_source(&mut active, p, Some(token))
                            .await
                            .unwrap_err();
                        assert!(
                            format!("{e:#}").contains("already written")
                                && !format!("{e:#}").contains("confirmation blocked"),
                            "{e:#}"
                        );
                        same(&active);
                    }
                    let capture = "01_Sources/Assets/USER-other.txt";
                    save(capture, "Only for the separate package.");
                    save(other_q, &question(json!(["PBI-OTHER"])));
                    pm_agent::clarification::record_answer(&w, other_q, "other-session", capture)
                        .unwrap();
                    let other_update = w.read(other_q).unwrap();
                    if p == dev {
                        save(other_q, &format!("{other_update}\nNew unrelated detail."));
                    } else {
                        pm_agent::clarification::resolve(
                            &w,
                            other_q,
                            "other-session",
                            "Separate scope only.",
                        )
                        .unwrap();
                        std::fs::remove_file(w.path(capture).unwrap()).unwrap();
                        let stats = pm_agent::validation::run(&w, false).unwrap();
                        assert!(stats["findings"].as_array().unwrap().iter().any(|f| f["file"] == other_q && f["code"] == "CLARIFICATION_SCOPE"));
                    }
                    let entry = pm_agent::clarification::Snapshot::load(&w)
                        .entries
                        .into_iter()
                        .find(|q| q.document.path == other_q)
                        .unwrap();
                    assert!(entry.problem.is_some() && entry.answer.is_none());
                    assert!(
                        pm_agent::clarification::blockers(&w, unrelated, None, &[])
                            .unwrap()
                            .iter()
                            .any(|b| b.path == other_q)
                    );
                    let stale = w.read(other_q).unwrap();
                    for changed in ["PBI-DEV", "MISSING"] {
                        save(other_q, &stale.replace("PBI-OTHER", changed));
                        let e = rt
                            .review_source(&mut active, p, Some(token))
                            .await
                            .unwrap_err();
                        assert!(
                            format!("{e:#}").contains("Cannot verify Question scope"),
                            "{e:#}"
                        );
                        same(&active);
                    }
                    save(other_q, &stale);
                    db.execute_batch("DROP TRIGGER after_apply").unwrap();
                    let pending = rejected(vec!["--review-source", p]).await;
                    assert!(pending.contains("already written"), "{pending}");
                    // The replacement is on disk, but recovery has not committed it.
                    let unfinished = pm_agent::evaluation::observe(&w, "brownfield", None)
                        .await
                        .unwrap();
                    assert_eq!(gate(&unfinished, "pbi"), "fail");
                    let duplicate = "04_Requirements/REQ-DUP.md";
                    save(duplicate, current);
                    rejected(apply.clone()).await;
                    std::fs::remove_file(w.path(duplicate).unwrap()).unwrap();
                    rejected(vec!["--independent"]).await;
                    rejected(vec!["--review-source", p, "--accept-source", "cancel"]).await;
                    for target in [
                        input,
                        p,
                        plan,
                        rule,
                        sibling,
                        &asset,
                        case,
                        "04_Requirements/BRD-1.md",
                    ] {
                        let original = w.read(target).unwrap();
                        let altered = format!("{original}\nOther.");
                        save(target, &altered);
                        rejected(apply.clone()).await;
                        assert_eq!(w.read(target).unwrap(), altered);
                        save(target, &original);
                    }
                    same(&active);
                    if p == dev {
                        save(p, &old);
                        rt.review_source(&mut active, p, Some(token)).await.unwrap();
                        assert_eq!(w.read(p).unwrap(), candidate);
                        same(&active);
                        assert_eq!(
                            serde_json::to_value(&active).unwrap()["phase"]["source_acceptances"]
                                .as_array()
                                .unwrap()
                                .len(),
                            1
                        );
                        rejected(apply).await;
                        std::fs::remove_file(w.path(other_q).unwrap()).unwrap();
                        continue;
                    }
                }
                let modified = || {
                    std::fs::metadata(w.path(p).unwrap())
                        .unwrap()
                        .modified()
                        .unwrap()
                };
                let before_retry = modified();
                run(vec![
                    "--session",
                    &id,
                    "--review-source",
                    p,
                    "--accept-source",
                    token,
                ])
                .await;
                if p == qa {
                    assert_eq!(modified(), before_retry);
                    assert_eq!(
                        serde_json::to_value(load()).unwrap()["phase"]["source_acceptances"]
                            .as_array()
                            .unwrap()
                            .len(),
                        2
                    );
                }
                assert_eq!(
                    w.read(p).unwrap(),
                    load().draft_reviews.last().unwrap().packet.candidate
                );
                rejected(apply).await;
                if p == qa {
                    assert_eq!(requests.lock().unwrap().len(), count + 2);
                    assert_eq!(modified(), before_retry);
                }
                assert_eq!(w.read(plan).unwrap(), original);
                assert_eq!(w.read(sibling).unwrap(), unchanged);
            }
            if decision_case {
                server.abort();
                return;
            }
            assert_ne!(before, w.read(dev).unwrap());
            assert_eq!(
                w.read(unrelated).unwrap(),
                before.replace("PBI-DEV", "PBI-OTHER")
            );
            std::fs::remove_file(w.path(unrelated).unwrap()).unwrap();
            let observed = pm_agent::evaluation::observe(&w, "brownfield", None)
                .await
                .unwrap();
            assert_eq!(gate(&observed, "pbi"), "pass");
            assert_eq!(gate(&observed, "testcase"), "pass");
            let committed = load();
            for field in ["before", "after", "review", "confirmation", "missing"] {
                let mut state = serde_json::to_value(&committed).unwrap();
                let changes = state["phase"]["source_acceptances"].as_array_mut().unwrap();
                assert_eq!(changes.last().unwrap()["path"], case);
                if field == "missing" {
                    // A review alone, including a cancelled preview, has no receipt.
                    changes.pop();
                } else {
                    changes.last_mut().unwrap()[field] = json!("");
                }
                store.save(&id, &state).unwrap();
                let invalid = pm_agent::evaluation::observe(&w, "brownfield", None)
                    .await
                    .unwrap();
                assert_eq!(gate(&invalid, "testcase"), "fail", "{field}");
            }
            store.save(&id, &committed).unwrap();
            let accepted = w.read(case).unwrap();
            save(case, &format!("{accepted}\nUnreviewed edit."));
            let edited = pm_agent::evaluation::observe(&w, "brownfield", None)
                .await
                .unwrap();
            assert_eq!(gate(&edited, "testcase"), "fail");
            save(case, &accepted);
            let stats = pm_agent::validation::run(&w, false).unwrap();
            assert_eq!(stats["source_review"]["steps"], json!([]));
            // A separate stale package must remain visible in the Vault report
            // without redirecting this completed handoff to initial sizing.
            let other = "04_Requirements/REQ-OTHER.md";
            save(other, &current.replace("REQ-CURRENT", "REQ-OTHER"));
            let separate = before
                .replace("PBI-DEV", "PBI-OTHER")
                .replace("REQ-CURRENT", "REQ-OTHER");
            save(unrelated, &separate);
            let stats = pm_agent::validation::run(&w, false).unwrap();
            assert_eq!(stats["source_review"]["frontier"], json!([unrelated]));
            review["checked_sources"].as_array_mut().unwrap().extend([
                json!(input),
                json!(evd.unwrap()),
                json!(archive),
            ]);
        }
        if design {
            review["checked_sources"].as_array_mut().unwrap().extend([
                json!(input),
                json!(archive),
                json!(evd.unwrap()),
            ]);
        }
        queue
            .lock()
            .unwrap()
            .push_back(chat("", vec![call(0, "risk", "write_draft", args)]));
        if handoff {
            let mut extra = review.clone();
            extra["assessments"][1 + offset]["classification"] = json!("supported");
            for index in [1 + offset, 3 + offset] {
                extra["assessments"][index]["evidence"] =
                    review["assessments"][2 + offset]["evidence"].clone();
            }
            let pointer = w
                .read(rule)
                .unwrap()
                .lines()
                .position(|l| l.starts_with("resolution: "))
                .unwrap()
                + 1;
            extra["assessments"][2 + offset]["evidence"]
                .as_array_mut()
                .unwrap()
                .push(json!({"path":rule,"line":pointer}));
            queue.lock().unwrap().push_back(chat(
                "",
                vec![call(0, "risk-shape", "submit_grounding_review", extra)],
            ));
        }
        // The raw duplicate must survive in the observation, but count once
        // against the risk supplement's exact estimate requirement.
        let mut repeated = review.clone();
        let spans = repeated["assessments"][2 + offset]["evidence"]
            .as_array_mut()
            .unwrap();
        spans.push(spans[0].clone());
        queue.lock().unwrap().extend([
            chat(
                "",
                vec![call(0, "review", "submit_grounding_review", repeated)],
            ),
            chat("Pending.", vec![]),
        ]);
        run(vec!["--session", &id, "--independent"]).await;
        let session = load();
        if handoff {
            let attempts = session
                .draft_reviews
                .iter()
                .rev()
                .take(2)
                .collect::<Vec<_>>();
            assert_eq!(attempts[0].packet_sha256, attempts[1].packet_sha256);
            assert!(
                attempts[1]
                    .error
                    .as_deref()
                    .unwrap()
                    .contains("Risk supplement")
            );
            let prompts = requests.lock().unwrap();
            let prompt = prompts
                .iter()
                .rev()
                .find_map(|r| {
                    r["messages"][0]["content"]
                        .as_str()
                        .filter(|m| m.contains("Pinned old units"))
                })
                .unwrap();
            assert!(session.history.iter().any(|item| {
                item["role"] == "user"
                    && item["content"].as_str().is_some_and(|t| {
                        t.contains("Resume the verified risk update")
                            && !t.contains("Ask independently answerable")
                    })
            }));
            assert!(prompt.contains("Current source re-review complete"));
            assert!(prompt.contains(&pin(case)["sha256"].as_str().unwrap().to_owned()));
        }
        let preview = session.draft_preview.unwrap();
        let observation = session.draft_reviews.last().unwrap();
        let raw: Value = serde_json::from_str(
            observation.response.as_ref().unwrap()["calls"][0]["arguments"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            raw["assessments"][2 + offset]["evidence"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            observation.review.as_ref().unwrap().assessments[2 + offset]
                .evidence
                .len(),
            1
        );
        let packet = &observation.packet;
        let mut wrong = review.clone();
        wrong["assessments"][2 + offset]["evidence"][0]["line"] = json!(line + 1);
        let mut bad = pm_agent::provider::Completion {
            reasoning: String::new(),
            text: String::new(),
            items: vec![],
            usage: None,
            calls: vec![Call {
                execution_id: None,
                id: "wrong".into(),
                name: "submit_grounding_review".into(),
                arguments: review_wire(wrong).to_string(),
            }],
        };
        assert!(pm_agent::grounding::parse(packet, &bad).is_err());
        // A literal restatement of pending scope does not make it evidence.
        let pending_line = fixture_line(&text, &packet.units[3 + offset].text);
        for (i, lo, hi) in [
            (1, line, pending_line),
            (3, pending_line, pending_line),
            (2, line, pending_line),
        ] {
            let i = i + offset;
            let mut response = review.clone();
            response["assessments"][i]["classification"] = json!("supported");
            response["assessments"][i]["evidence"] =
                json!([{"path":asset,"start_line":lo,"end_line":hi}]);
            bad.calls[0].arguments = review_wire(response).to_string();
            let err = pm_agent::grounding::parse(packet, &bad).unwrap_err();
            assert!(
                err.to_string()
                    .contains(&format!("Risk supplement unit {}", i + 1)),
                "{err}"
            );
        }
        if handoff {
            // Replay the partial advisory plan with a capacity unit. A real
            // planning row alone cannot replace the original source.
            let mut p = packet.clone();
            let people = "06_Delivery/People.md";
            let content = w.read(people).unwrap();
            let n = content.lines().position(|l| l.contains("Test A")).unwrap() + 1;
            p.sources.push(pm_agent::grounding::Source {
                path: people.into(),
                sha256: hash(content.as_bytes()),
                content,
            });
            p.sources.sort_by(|a, b| a.path.cmp(&b.path));
            let mut r = review.clone();
            r["checked_sources"]
                .as_array_mut()
                .unwrap()
                .push(json!(people));
            r["assessments"][1]["classification"] = json!("supported");
            r["assessments"][1]["evidence"] = json!([{"path":people,"line":n}]);
            bad.calls[0].arguments = review_wire(r.clone()).to_string();
            let err = pm_agent::grounding::parse(&p, &bad).unwrap_err();
            assert!(
                err.to_string()
                    .contains("Planning-only evidence for units [2]"),
                "{err}"
            );
            r["assessments"][1]["evidence"]
                .as_array_mut()
                .unwrap()
                .push(json!({"path":src,"line":1}));
            bad.calls[0].arguments = review_wire(r).to_string();
            pm_agent::grounding::parse(&p, &bad).unwrap();
        }
        let mut substituted = packet.clone();
        substituted.candidate = substituted.candidate.replace(
            &packet.units[3 + offset].text,
            "QA confirmed at 1 day, delivery Friday.",
        );
        substituted.candidate_sha256 = hash(substituted.candidate.as_bytes());
        substituted.units = pm_agent::grounding::review_units(&substituted.candidate).unwrap();
        bad.calls[0].arguments = review_wire(review.clone()).to_string();
        assert!(pm_agent::grounding::parse(packet, &bad).is_ok());
        assert!(
            pm_agent::grounding::parse(&substituted, &bad)
                .unwrap_err()
                .to_string()
                .contains("pinned pending notice")
        );
        let mut bogus = bad;
        let mut unpinned = review_wire(review.clone());
        unpinned["assessments"][2 + offset]["evidence"][0]["source_id"] = json!(999);
        bogus.calls[0].arguments = unpinned.to_string();
        assert!(pm_agent::grounding::parse(packet, &bogus).is_err());
        assert_eq!(w.read(plan).unwrap(), original);
        let mut protected = vec![plan, src, dev, qa, rule, &asset, sibling];
        if handoff {
            protected.extend([input, case]);
        }
        for path in protected {
            let saved = w.read(path).unwrap();
            save(path, &format!("{saved}\nChanged."));
            let o = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                .arg("--vault")
                .arg(&w.root)
                .arg("--config")
                .arg(&cfg)
                .args(["chat", "--session", &id, "--apply-draft", &preview.id])
                .output()
                .await
                .unwrap();
            assert!(!o.status.success());
            save(path, &saved);
            assert_eq!(w.read(plan).unwrap(), original);
        }
        run(vec!["--session", &id, "--apply-draft", &preview.id]).await;
        assert_eq!(w.read(plan).unwrap(), packet.candidate);
        if handoff {
            let stats = pm_agent::validation::run(&w, false).unwrap();
            assert_eq!(
                stats["source_review"]["frontier"],
                json!(["05_Backlog/PBI-OTHER.md"])
            );
            // Restore the original population for the whole-project totals.
            for path in ["05_Backlog/PBI-OTHER.md", "04_Requirements/REQ-OTHER.md"] {
                std::fs::remove_file(w.path(path).unwrap()).unwrap();
            }
        }
        if replace {
            assert!(
                preview
                    .text
                    .contains("historical comparison only, see the confirmed expected value below")
            );
            let repeated = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                .arg("--vault")
                .arg(&w.root)
                .arg("--config")
                .arg(&cfg)
                .args(["chat", "--session", &id, "--apply-draft", &preview.id])
                .output()
                .await
                .unwrap();
            assert!(!repeated.status.success());
            assert_eq!(w.read(plan).unwrap(), packet.candidate);
        }
        let (m, b) = workspace::parse_note(&packet.candidate).unwrap();
        assert_eq!(m["version"], 2);
        if handoff {
            assert!(
                b.contains("Original wording: [Capacity](../01_Sources/Assets/cap.md) estimate applicability unconfirmed. No assignment.")
            );
        } else if replace {
            assert!(b.contains("historical comparison only, see the confirmed expected value below: “Estimate applicability unconfirmed”]. No assignment."));
        }
        assert!(
            m["owner"].is_null()
                && m["sprint"].is_null()
                && b.contains(if reverse {
                    "1.75 person-days"
                } else if days == 2.25 {
                    "2.25 person-days"
                } else {
                    "2 person-days"
                })
                && !b.contains("3 person-days")
        );
        if split {
            assert_eq!(w.read(sibling).unwrap(), unchanged);
            assert_eq!(
                m["pending_decisions"][0]["id"],
                workspace::parse_note(&unchanged).unwrap().0["id"]
            );
        } else {
            assert_eq!(w.read(rule).unwrap(), prior);
        }
        assert_eq!(w.read(&asset).unwrap(), text);
        assert_eq!(load().questions.len(), start.questions.len());
        assert!(load().questions.last().unwrap().is_pending());

        let cli = |args: &[&str]| {
            std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
                .arg("--vault")
                .arg(&w.root)
                .arg("--config")
                .arg(&cfg)
                .args(args)
                .output()
                .unwrap()
        };
        let success = |args: &[&str]| {
            let o = cli(args);
            assert!(
                o.status.success(),
                "{args:?} {}",
                String::from_utf8_lossy(&o.stderr)
            );
            serde_json::from_slice::<Value>(&o.stdout).unwrap()
        };
        let calculate = || success(&["pm", "plan"]);
        #[cfg(unix)]
        if design {
            let content=note(json!({"id":"TC-CURRENT","type":"testcase","title":"Paper","language":"en","doc_status":"draft","workflow_status":"draft","requirements":["REQ-CURRENT"],"covers_ac":["PBI-DEV#AC-01","PBI-QA#AC-01"]}),"# Paper\n\nVerify the printed number.").unwrap();
            let write = json!({"path":case,"content":content,"expected_hash":null,"citations":[pin(input),pin(dev),pin(qa),pin(&archive)]});
            let prepare = || pm_agent::grounding::Packet::prepare(&w, &write);
            assert!(prepare().is_err());
            let review = success(&["questions", "estimate-scope", sibling]);
            let digest = review["review_sha256"].as_str().unwrap();
            let confirm = ["questions", "estimate-scope", sibling, "--expect", digest];
            assert!(!cli(&confirm).status.success());
            let out = std::process::Command::new("python3")
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/reviews/execution_scope_pty.py"
                ))
                .arg(env!("CARGO_BIN_EXE_pm-agent"))
                .arg("--vault")
                .arg(&w.root)
                .args(confirm)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let packet = prepare().unwrap();
            let other = "07_Decisions/QUESTION-OTHER.md";
            let (mut meta, _) = workspace::parse_note(&unchanged).unwrap();
            meta["id"] = json!("QUESTION-OTHER");
            meta["title"] = json!("Which behavior?");
            meta["affected_ids"] = json!([]);
            for (path, blocked) in [(qa, true), ("07_Decisions/DEC-TEST.md", false)] {
                meta["affected_paths"] = json!([path]);
                save(other, &note(meta.clone(), "# Which behavior?").unwrap());
                assert_eq!(prepare().is_err(), blocked, "{path}");
            }
            std::fs::remove_file(w.path(other).unwrap()).unwrap();

            for path in [input, qa, sibling, &archive] {
                let old = w.read(path).unwrap();
                save(path, &format!("{old}\nChanged."));
                assert!(prepare().is_err());
                save(path, &old);
            }
            let mut no_origin = write.clone();
            no_origin["citations"].as_array_mut().unwrap().pop();
            assert!(pm_agent::grounding::Packet::prepare(&w, &no_origin).is_err());
            let checked = packet.sources.iter().map(|s| &s.path).collect::<Vec<_>>();
            let verdict = json!({"decision":"supported","checked_sources":checked,"assessments":assessment_values(&content,&archive,behavior),"findings":[],"question":"","body":""});
            queue.lock().unwrap().extend([
                chat("", vec![call(0, "tc", "write_draft", write.clone())]),
                chat(
                    "",
                    vec![call(0, "checktc", "submit_grounding_review", verdict)],
                ),
                chat("Designed.", vec![]),
            ]);
            let result = run(vec!["--session", &id, "--independent"]).await;
            assert_eq!(
                w.read(case).unwrap_or_default(),
                packet.candidate,
                "{result}"
            );
            assert_eq!(w.read(sibling).unwrap(), unchanged);
            assert!(
                requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|v| v.to_string().contains("case_design"))
            );
            let mut dropped = write.clone();
            dropped["expected_hash"] = pin(case)["sha256"].clone();
            dropped["content"] = json!(content.replace("\"PBI-DEV#AC-01\",", ""));
            assert!(pm_agent::grounding::Packet::prepare(&w, &dropped).is_err());
        }
        let f = calculate();
        if split && days == 2. && !handoff {
            let observed = pm_agent::evaluation::observe(&w, "brownfield", None)
                .await
                .unwrap();
            for key in ["partial_forecast", "no_assignments", "plan_revision"] {
                assert!(
                    observed["checks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|c| c["id"] == key && c["outcome"] == "pass"),
                    "{}",
                    observed["checks"]
                );
            }
            let approved = w.read(plan).unwrap();
            save(plan, &format!("{approved}\nUnapproved change."));
            let edited = pm_agent::evaluation::observe(&w, "brownfield", None)
                .await
                .unwrap();
            assert_eq!(gate(&edited, "plan_revision"), "fail");
            save(plan, &approved);
            // A prior save from another session cannot supply the predecessor.
            let db =
                rusqlite::Connection::open(w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let seed = format!("seed-{plan}");
            assert_eq!(
                db.execute(
                    "UPDATE ledger SET session='other' WHERE call_id=?1",
                    [&seed]
                )
                .unwrap(),
                1
            );
            let foreign = pm_agent::evaluation::observe(&w, "brownfield", None)
                .await
                .unwrap();
            assert_eq!(gate(&foreign, "plan_revision"), "fail");
            db.execute(
                "UPDATE ledger SET session=?1 WHERE call_id=?2",
                [&id, &seed],
            )
            .unwrap();
        }
        if handoff {
            let dev = &f["forecast"]["items"][0];
            assert_eq!(dev["historical_comparison"], 3.0);
            assert_eq!(dev["remaining"], 2.0);
            assert!(dev["original"].is_null());
            let caps = f["forecast"]["caps"].as_array().unwrap();
            assert!(
                !caps.is_empty()
                    && caps
                        .iter()
                        .all(|c| c["effort"] == 0.0 && c["items"] == json!([]))
            );
        }
        if split {
            assert_eq!(
                f["totals"],
                json!({"known_remaining":days,"pending_items":1,"total_remaining":null})
            );
            assert_eq!(
                f["forecast"]["items"][first_index]["assignment_status"],
                "expected_only_unassigned"
            );
            assert_eq!(
                f["forecast"]["items"][second_index]["assignment_status"],
                "pending_estimate"
            );
            assert_eq!(
                f["forecast"]["items"][second_index]["applicability"]["question"],
                *sibling
            );
            assert!(
                f["forecast"]["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|i| i["sprint"].is_null())
            );
            save(sibling, &format!("{unchanged}\nChanged."));
            assert_eq!(calculate()["totals"]["pending_items"], 2);
            save(sibling, &unchanged);
            let second = if reverse {
                "Development expected effort is 1.25 person-days."
            } else {
                "QA expected effort is 1.25 person-days."
            };
            let typed = days != 2.;
            let args = if typed {
                json!({"path":sibling,"resolution":second,"disposition":"expected_only","pbi_path":qa,"expected_days":1.25})
            } else {
                json!({"path":sibling,"resolution":second,"disposition":"decision"})
            };
            if typed {
                let mut wrong = args.clone();
                wrong["pbi_path"] = json!(dev);
                queue.lock().unwrap().push_back(chat(
                    "",
                    vec![call(0, "wrong-scope", "resolve_clarification", wrong)],
                ));
            }
            queue.lock().unwrap().extend([
                chat("", vec![call(0, "second", "resolve_clarification", args)]),
                chat("Staged.", vec![]),
            ]);
            run(vec!["--session", &id, "--answer", sibling, second]).await;
            let next = run(vec!["--session", &id, "--finish-grilling"]).await;
            assert_eq!(calculate()["totals"], f["totals"]);
            assert!(load().questions[1].is_pending());
            if typed {
                assert!(next.contains("1.25 person-days"));
                assert!(load().history.iter().any(|e| {
                    e["role"] == "tool"
                        && e["content"]
                            .as_str()
                            .is_some_and(|v| v.contains("outstanding split package"))
                }));
            }
            let token2 = next.split_whitespace().last().unwrap();
            if typed {
                for path in [plan, qa, rule, &asset, sibling] {
                    let old = w.read(path).unwrap();
                    save(path, &format!("{old}\nChanged."));
                    assert!(
                        !cli(&["chat", "--session", &id, "--finish-grilling", token2])
                            .status
                            .success()
                    );
                    save(path, &old);
                }
            }
            if typed {
                // Interrupt only the final session commit after the asset and
                // the resolved Question are written. Each CLI invocation reloads SQLite.
                let db = rusqlite::Connection::open(w.path(".pm-agent/runtime.sqlite3").unwrap())
                    .unwrap();
                let mut active = load();
                let same_as_disk = |session: &Session| {
                    assert!(
                        serde_json::to_value(session).unwrap()
                            == serde_json::to_value(load()).unwrap()
                    )
                };
                let current_asset = format!("01_Sources/Assets/CLARIFICATION-{token2}.md");
                db.execute_batch(
                    "CREATE TRIGGER interrupt_journal BEFORE UPDATE ON sessions
                    BEGIN SELECT RAISE(ABORT, 'interrupt journal'); END;",
                )
                .unwrap();
                let blocked = active
                    .finish_grilling(&w, &store, Some(token2))
                    .unwrap_err();
                assert!(format!("{blocked:#}").contains("interrupt journal"));
                same_as_disk(&active);
                assert!(!w.path(&current_asset).unwrap().exists());
                assert_eq!(w.read(sibling).unwrap(), unchanged);
                db.execute_batch("DROP TRIGGER interrupt_journal").unwrap();
                db.execute_batch(r#"CREATE TRIGGER interrupt_finish BEFORE UPDATE ON sessions
                    WHEN instr(OLD.payload, '"publishing":{') > 0 AND instr(NEW.payload, '"publishing":{') = 0
                    BEGIN SELECT RAISE(ABORT, 'interrupt final commit'); END;"#).unwrap();
                let confirm = || cli(&["chat", "--session", &id, "--finish-grilling", token2]);
                let stopped = active
                    .finish_grilling(&w, &store, Some(token2))
                    .unwrap_err();
                assert!(
                    format!("{stopped:#}").contains("interrupt final commit"),
                    "{stopped:#}"
                );
                same_as_disk(&active);
                assert!(serde_json::to_value(&active).unwrap()["phase"]["publishing"].is_object());
                // The TUI keeps the same session on error. A second failure
                // must not take the already-published success branch.
                let retry = active
                    .finish_grilling(&w, &store, Some(token2))
                    .unwrap_err();
                assert!(format!("{retry:#}").contains("interrupt final commit"));
                same_as_disk(&active);
                db.execute_batch("DROP TRIGGER interrupt_finish").unwrap();
                let resolved = w.read(sibling).unwrap();
                assert_eq!(
                    workspace::parse_note(&resolved).unwrap().0["workflow_status"],
                    "resolved"
                );
                assert!(load().questions[1].is_pending());
                // A changed history still passes the ordinary answer-basis
                // check. Recovery must require byte identity, not just a valid answer.
                let (meta, body) = workspace::parse_note(&resolved).unwrap();
                let publication = w.read(&current_asset).unwrap();
                for (key, value) in [
                    ("session_id", json!("another-session")),
                    ("answer_path", json!(&asset)),
                    ("previous_answers", json!([{"path":"changed"}])),
                    ("resolution_at", json!("2026-01-01T00:00:00Z")),
                ] {
                    let mut changed = meta.clone();
                    changed[key] = value;
                    save(sibling, &note(changed, &body).unwrap());
                    assert!(!confirm().status.success());
                    save(sibling, &resolved);
                }
                for target in [&current_asset, &asset, rule, plan, src, qa, sibling] {
                    let old = w.read(target).unwrap();
                    save(target, &format!("{old}\nExternal edit."));
                    assert!(!confirm().status.success());
                    save(target, &old);
                }
                assert_eq!(w.read(&current_asset).unwrap(), publication);
                assert!(load().questions[1].is_pending());
                if reverse {
                    // Process restart: use a new CLI instance.
                    let resumed = confirm();
                    assert!(
                        resumed.status.success(),
                        "{}",
                        String::from_utf8_lossy(&resumed.stderr)
                    );
                } else {
                    // TUI-style retry without reloading the retained Session.
                    for _ in 0..2 {
                        assert_eq!(
                            active.finish_grilling(&w, &store, Some(token2)).unwrap(),
                            format!("Saved {current_asset}")
                        );
                        same_as_disk(&active);
                    }
                }
                assert!(serde_json::to_value(load()).unwrap()["phase"]["publishing"].is_null());
                assert!(load().questions[1].resolved);
                assert_eq!(w.read(&current_asset).unwrap(), publication);
                assert_eq!(w.read(sibling).unwrap(), resolved);
            }
            run(vec!["--session", &id, "--finish-grilling", token2]).await;
            assert!(load().questions[1].resolved, "{next}");
            let after = calculate();
            assert_eq!(
                after["totals"],
                if typed {
                    json!({"known_remaining":days+1.25,"pending_items":0,"total_remaining":days+1.25})
                } else {
                    f["totals"].clone()
                }
            );
            let asset2 = format!("01_Sources/Assets/CLARIFICATION-{token2}.md");
            assert_ne!(asset, asset2);
            assert_eq!(
                std::fs::read_dir(w.path("01_Sources/Assets").unwrap())
                    .unwrap()
                    .flatten()
                    .filter(|p| p
                        .file_name()
                        .to_string_lossy()
                        .starts_with("CLARIFICATION-"))
                    .count(),
                2
            );
            let items = &after["forecast"]["items"];
            assert_eq!(items[first_index]["applicability"]["source"], asset);
            assert_eq!(items[second_index]["applicability"]["source"], asset2);
            assert_eq!(w.read(plan).unwrap(), packet.candidate);
            assert_eq!(w.read(&asset).unwrap(), text);
            for path in [sibling, rule, &asset, &asset2] {
                let old = w.read(path).unwrap();
                save(path, &format!("{old}\nChanged."));
                assert_eq!(calculate()["totals"]["pending_items"], 2);
                save(path, &old);
            }
            // Neither the original open pin nor a modified publication
            // can replace the committed forward transition.
            let resolved = w.read(sibling).unwrap();
            save(sibling, &unchanged);
            assert_eq!(calculate()["totals"]["pending_items"], 2);
            let (meta, body) = workspace::parse_note(&resolved).unwrap();
            for (key, value) in [
                ("session_id", json!("other-session")),
                ("answer_path", json!(&asset)),
                ("workflow_status", json!("withdrawn")),
                ("affected_paths", json!([dev, plan])),
            ] {
                let mut changed = meta.clone();
                changed[key] = value;
                save(sibling, &note(changed, &body).unwrap());
                assert_eq!(calculate()["totals"]["pending_items"], 2);
            }
            save(sibling, &resolved);
            for path in [dev, qa] {
                let (mut m, b) = workspace::parse_note(&w.read(path).unwrap()).unwrap();
                m["owner"] = json!("Synthetic owner");
                save(path, &note(m, &b).unwrap());
                assert!(
                    pm_agent::schedule::propose(
                        &w,
                        path,
                        &hash(w.read(path).unwrap().as_bytes()),
                        Some(3)
                    )
                    .err()
                    .is_some_and(|e| e.to_string().contains("ESTIMATE_APPLICABILITY"))
                );
            }
            assert_eq!(after["totals"], calculate()["totals"]);
            server.abort();
            continue;
        }
        assert_eq!(
            f["totals"],
            json!({"known_remaining":2.0,"pending_items":1,"total_remaining":null})
        );
        assert!(
            f["reports"][0]["content"]
                .as_str()
                .unwrap()
                .contains("Total unknown")
        );
        save(rule, &format!("{prior}\nChanged decision scope."));
        assert_eq!(calculate()["totals"]["pending_items"], 2);
        save(rule, &prior);
        let before = w.read(dev).unwrap();
        save(dev, &before.replace("1 | 2 | 3", "1 | 2 | 4"));
        assert_eq!(calculate()["totals"]["pending_items"], 2);
        save(dev, &before);
        save(&asset, &format!("{text}\nStale."));
        assert_eq!(calculate()["totals"]["pending_items"], 2);
        save(&asset, &text);
        for path in [dev, qa] {
            let (mut m, b) = workspace::parse_note(&w.read(path).unwrap()).unwrap();
            m["owner"] = json!("Synthetic control");
            save(path, &note(m, &b).unwrap());
        }
        assert_eq!(calculate()["totals"], f["totals"]);
        let spec = _dir.path().join("moves.json");
        std::fs::write(&spec,json!({"scenarios":[{"id":"Handoff","moves":[{"pbi":"PBI-DEV","sprint":2},{"pbi":"PBI-QA","sprint":3}]},{"id":"QA","moves":[{"pbi":"PBI-QA","sprint":3}]}]}).to_string()).unwrap();
        let compare =
            |batch: &str| success(&["scenario", "compare", spec.to_str().unwrap(), "--id", batch]);
        let simulation = compare("BEFORE");
        let h = &simulation["scenarios"]["Handoff"]["forecast"];
        assert!(
            h["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str().unwrap().contains("Historical comparison"))
        );
        assert_eq!(
            h["caps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["effort"].as_f64().unwrap())
                .sum::<f64>(),
            3.
        );
        for name in ["QA", "Handoff"] {
            let o = cli(&["scenario", "review", "BEFORE", name]);
            assert!(
                String::from_utf8_lossy(&o.stderr).contains("ESTIMATE_APPLICABILITY"),
                "{o:?}"
            );
        }
        let direct = |path: &str| {
            pm_agent::schedule::propose(&w, path, &hash(w.read(path).unwrap().as_bytes()), Some(3))
        };
        let blocked_assignment = |path: &str| {
            use pm_agent::editing::{Edit, Target};
            let before = w.read(path).unwrap();
            let (mut meta, body) = workspace::parse_note(&before).unwrap();
            meta["sprint"] = json!(3);
            let candidate = note(meta, &body).unwrap();
            let mut edit = Edit::load(&w, path).unwrap();
            edit.apply(&Target::Property("sprint".into()), "3").unwrap();
            for error in [
                direct(path).unwrap_err(),
                edit.preview(&w).unwrap_err(),
                w.save_draft(
                    path,
                    &candidate,
                    Some(&hash(before.as_bytes())),
                    &[pin(src)],
                )
                .unwrap_err(),
            ] {
                assert!(
                    format!("{error:#}").contains("ESTIMATE_APPLICABILITY"),
                    "{error:#}"
                );
            }
            assert_eq!(w.read(path).unwrap(), before);
        };
        blocked_assignment(qa);
        let other = "05_Backlog/PBI-OTHER.md";
        let independent = w
            .read(qa)
            .unwrap()
            .replace("PBI-QA", "PBI-OTHER")
            .replace("[\"PBI-DEV\"]", "[]");
        save(other, &independent);
        assert!(direct(other).is_ok());
        save(
            other,
            &independent.replace("depends_on: []", "depends_on: [\"PBI-QA\"]"),
        );
        blocked_assignment(other);
        std::fs::remove_file(w.path(other).unwrap()).unwrap();
        if pinned_sources {
            let (mut m, body) = workspace::parse_note(&w.read(qa).unwrap()).unwrap();
            m["sources"] = json!(
                [
                    "06_Delivery/People.md",
                    "06_Delivery/Iterations.md",
                    "06_Delivery/Planning.md",
                    dev
                ]
                .map(|path| json!({"resource":path,"sha256":pin(path)["sha256"]}))
            );
            save(qa, &note(m, &body).unwrap());
        }
        // A separate synthetic control explicitly confirms both whole tables.
        let both = "The existing Dev 1/2/3 and QA 0.5/1/1.5 apply to the full current scope.";
        queue.lock().unwrap().extend([
            chat(
                "",
                vec![call(
                    0,
                    "ranges",
                    "resolve_clarification",
                    json!({"path":rule,"disposition":"confirm_ranges","resolution":both}),
                )],
            ),
            chat("Staged.", vec![]),
        ]);
        run(vec!["--session", &id, "--answer", rule, both]).await;
        let preview = run(vec!["--session", &id, "--finish-grilling"]).await;
        assert!(
            preview.contains("0.5 | 1 | 1.5") && preview.contains("1 | 2 | 3"),
            "{preview}"
        );
        // Confirming an old preview after an assignment or an upstream
        // revision cannot establish a new three-point receipt.
        let confirm = || {
            cli(&[
                "chat",
                "--session",
                &id,
                "--finish-grilling",
                preview.split_whitespace().last().unwrap(),
            ])
        };
        let proposed = w.read(dev).unwrap();
        save(dev, &proposed.replace("sprint: null", "sprint: 2"));
        assert!(!confirm().status.success());
        save(dev, &proposed);
        let req = "04_Requirements/REQ-1.md";
        let initial_req = w.read(req).unwrap();
        save(req, &format!("{initial_req}\nDifferent requirement."));
        assert!(!confirm().status.success());
        save(req, &initial_req);
        assert!(direct(qa).is_err());
        run(vec![
            "--session",
            &id,
            "--finish-grilling",
            preview.split_whitespace().last().unwrap(),
        ])
        .await;
        assert_eq!(calculate()["totals"]["total_remaining"], 3.0);
        assert!(
            !cli(&["scenario", "review", "BEFORE", "Handoff"])
                .status
                .success()
        );
        if pinned_sources {
            use pm_agent::editing::{Edit, Target};
            for (path, target, value) in [
                ("06_Delivery/People.md", Target::Cell(0, 0, 4), "0.5"),
                (
                    "06_Delivery/Iterations.md",
                    Target::Cell(0, 0, 3),
                    "Revised goal",
                ),
                (
                    "06_Delivery/Planning.md",
                    Target::Property("as_of".into()),
                    "2027-01-04",
                ),
                (dev, Target::Property("owner".into()), "New owner"),
            ] {
                let before = w.read(path).unwrap();
                let mut edit = Edit::load(&w, path).unwrap();
                edit.apply(&target, value).unwrap();
                let preview = edit.preview(&w).unwrap();
                assert_eq!(w.read(path).unwrap(), before);
                let pending = |line: &&String| line.contains("Effort pending");
                let warnings: Vec<_> = preview.warnings.iter().filter(pending).collect();
                assert_eq!(warnings.len(), 1, "{path}: {:?}", preview.warnings);
                assert!(warnings[0].contains("PBI-QA"));
                edit.save(&w, &preview).unwrap();
                let after = calculate();
                let forecast = &after["forecast"];
                assert!(
                    forecast["messages"]
                        .as_array()
                        .unwrap()
                        .contains(&json!(warnings[0]))
                );
                assert_eq!(
                    forecast["items"][0]["applicability"]["state"],
                    "three_point"
                );
                assert_eq!(forecast["items"][0]["remaining"], 2.);
                assert_eq!(forecast["items"][1]["applicability"]["state"], "pending");
                assert!(forecast["items"][1]["remaining"].is_null());
                save(path, &before);
                assert_eq!(calculate()["totals"]["total_remaining"], 3.);
            }
            server.abort();
            return;
        }
        {
            use pm_agent::editing::{Edit, Target};
            let mut effort = Edit::load(&w, dev).unwrap();
            effort.apply(&Target::Cell(0, 0, 3), "4").unwrap();
            let preview = effort.preview(&w).unwrap();
            assert!(
                preview
                    .warnings
                    .iter()
                    .any(|line| line.contains("PBI-DEV: Effort pending")),
                "{:?}",
                preview.warnings
            );
            assert!(
                !preview
                    .warnings
                    .iter()
                    .any(|line| line.contains("PBI-QA: Effort pending"))
            );
            assert_eq!(w.read(dev).unwrap(), proposed);

            // Set aside the portable plan's pending-decision fallback.
            let portable = w.read(plan).unwrap();
            save(plan, &original);
            // Removing the local publication leaves the same three-point
            // table totals. No Markdown document or displayed delta changes.
            let mut capacity = Edit::load(&w, "06_Delivery/People.md").unwrap();
            capacity.apply(&Target::Cell(0, 0, 4), "0.5").unwrap();
            let reviewed = capacity.preview(&w).unwrap();
            assert!(
                !reviewed
                    .warnings
                    .iter()
                    .any(|line| line.contains("Effort pending"))
            );
            let db =
                rusqlite::Connection::open(w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let payload: String = db
                .query_row("SELECT payload FROM sessions WHERE id=?1", [&id], |r| {
                    r.get(0)
                })
                .unwrap();
            db.execute(
                "UPDATE sessions SET payload=json_remove(payload,'$.phase') WHERE id=?1",
                [&id],
            )
            .unwrap();
            let current = capacity.preview(&w).unwrap();
            assert_eq!(reviewed.planning_changes, current.planning_changes);
            assert_eq!(reviewed.warnings, current.warnings);
            assert!(capacity.save(&w, &reviewed).is_err());
            db.execute(
                "UPDATE sessions SET payload=?1 WHERE id=?2",
                [&payload, &id],
            )
            .unwrap();
            assert_eq!(
                reviewed.fingerprint().unwrap(),
                capacity.preview(&w).unwrap().fingerprint().unwrap()
            );
            save(plan, &portable);
        }
        compare("AFTER");
        let reviewed = success(&["scenario", "review", "AFTER", "Handoff"]);
        let token = reviewed["review_sha256"].as_str().unwrap();
        let answer = workspace::parse_note(&w.read(rule).unwrap()).unwrap().0["answer_path"]
            .as_str()
            .unwrap()
            .to_owned();
        let publication = w.read(&answer).unwrap();
        save(&answer, &format!("{publication}\nChanged."));
        assert!(
            !cli(&[
                "scenario",
                "apply",
                "AFTER",
                "Handoff",
                "--expect-review",
                token
            ])
            .status
            .success()
        );
        blocked_assignment(qa);
        for path in [dev, qa] {
            assert!(workspace::parse_note(&w.read(path).unwrap()).unwrap().0["sprint"].is_null());
        }
        save(&answer, &publication);
        success(&[
            "scenario",
            "apply",
            "AFTER",
            "Handoff",
            "--expect-review",
            token,
        ]);
        assert_eq!(
            calculate()["forecast"]["caps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["effort"].as_f64().unwrap())
                .sum::<f64>(),
            3.
        );
        {
            use pm_agent::editing::{Edit, Target};
            let source = w.read(src).unwrap();
            save(src, "Changed fixture source");
            assert_eq!(calculate()["totals"]["pending_items"], 1);
            assert!(direct(dev).is_err());
            save(src, &source);
            let assigned = w.read(qa).unwrap();
            for modified in [
                assigned.replace("depends_on: [\"PBI-DEV\"]", "depends_on: []"),
                assigned.replace("0.5 | 1 | 1.5", "0.5 | 1 | 2"),
            ] {
                assert_ne!(modified, assigned);
                save(qa, &modified);
                assert_eq!(calculate()["totals"]["known_remaining"], 2.);
                assert!(direct(qa).is_err());
                save(qa, &assigned);
            }
            save(req, &format!("{initial_req}\nChanged before baseline."));
            assert_eq!(calculate()["totals"]["pending_items"], 1);
            assert!(direct(qa).is_err());
            save(req, &initial_req);
            let mut ready = Edit::load(&w, dev).unwrap();
            for (k, v) in [
                ("delivery_status", "ready"),
                ("ready_by", "Synthetic team"),
                ("ready_at", "2027-01-04"),
                ("readiness_evidence", "[[07_Decisions/DEC-TEST]]"),
            ] {
                ready.apply(&Target::Property(k.into()), v).unwrap();
            }
            let preview = ready.preview(&w).unwrap();
            ready.save(&w, &preview).unwrap();
            assert_eq!(calculate()["totals"]["total_remaining"], 3.);
            let mut progress = Edit::load(&w, dev).unwrap();
            progress
                .apply(&Target::Property("delivery_status".into()), "in_progress")
                .unwrap();
            assert!(progress.preview(&w).is_err());
            progress.apply(&Target::AddRow(1), "").unwrap();
            for (column, value) in ["Dev", "0.5", "1", "1.5"].into_iter().enumerate() {
                progress.apply(&Target::Cell(1, 0, column), value).unwrap();
            }
            let preview = progress.preview(&w).unwrap();
            progress.save(&w, &preview).unwrap();
            let active = calculate();
            assert_eq!(active["forecast"]["items"][0]["original"], 2.);
            assert_eq!(active["forecast"]["items"][0]["remaining"], 1.);
            assert_eq!(active["forecast"]["caps"][0]["effort"], 1.);
            let original = w.read(dev).unwrap();
            for changed in [
                original.replace("1 | 2 | 3", "1 | 2 | 4"),
                original.replace("Verify.", "Changed scope."),
                original.replace("| Dev | 0.5", "| QA | 0.5"),
                original.replace("DEC-TEST.md", "DEC-OTHER.md"),
            ] {
                assert_ne!(changed, original);
                save(dev, &changed);
                let invalid = calculate();
                assert_eq!(invalid["totals"]["pending_items"], 1);
                assert_eq!(invalid["forecast"]["items"][1]["remaining"], 1.);
                assert!(direct(dev).is_err());
                save(dev, &original);
            }
            let ready_qa = || {
                let mut e = Edit::load(&w, qa).unwrap();
                for (k, v) in [
                    ("delivery_status", "ready"),
                    ("ready_by", "Synthetic team"),
                    ("ready_at", "2027-01-04"),
                    ("readiness_evidence", "[[07_Decisions/DEC-TEST]]"),
                    ("baseline_id", "BASE-TEST"),
                ] {
                    e.apply(&Target::Property(k.into()), v).unwrap();
                }
                e
            };
            use pm_agent::{baselines, records::Records};
            baselines::capture(
                &Records::load(&w).unwrap(),
                "BASE-TEST",
                &["PRD-1".into(), "REQ-1".into(), "LANG-test".into()],
            )
            .unwrap();
            assert!(ready_qa().preview(&w).is_err());
            let (_, sha) = baselines::load(&w, "BASE-TEST").unwrap();
            let approval = "07_Decisions/DEC-BASE.md";
            save(approval,&note(json!({"id":"DEC-BASE","type":"decision","title":"Synthetic approval fixture","language":"en","decision_type":"baseline_approval","baseline_id":"BASE-TEST","baseline_sha256":sha,"workflow_status":"accepted","decided_by":"Synthetic actor","decided_at":"2027-01-03T08:00:00Z","decision_evidence":["[[07_Decisions/DEC-TEST]]"]}),"# Synthetic approval fixture").unwrap());
            let qa_edit = ready_qa();
            let review = qa_edit.preview(&w).unwrap();
            qa_edit.save(&w, &review).unwrap();
            // A later working copy cannot replace the approved snapshot.
            save(req, &format!("{initial_req}\nA newer draft."));
            assert_eq!(calculate()["totals"]["total_remaining"], 2.);
            save(req, &initial_req);
            let approved = w.read(approval).unwrap();
            save(approval, &approved.replace("accepted", "rescinded"));
            assert_eq!(calculate()["totals"]["pending_items"], 1);
            save(approval, &approved);
            assert_eq!(w.read(&answer).unwrap(), publication);
            assert_eq!(calculate()["totals"]["total_remaining"], 2.);
        }
        save(
            &answer,
            &format!("{publication}\nChanged after assignment."),
        );
        let stale = calculate();
        assert!(
            stale["forecast"]["caps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|c| c["incomplete_items"].as_array().unwrap().len() == 1)
        );
        assert!(
            !stale["reports"][0]["content"]
                .as_str()
                .unwrap()
                .contains("Within capacity")
        );
        // The joint range confirmation is stale for both items. Other
        // demand still counts, and another Sprint retains a usable balance.
        let iterations = "06_Delivery/Iterations.md";
        save(
            iterations,
            &format!(
                "{}\n| 4 | 2027-01-25 | 2027-01-29 | Other |",
                w.read(iterations).unwrap().trim_end()
            ),
        );
        let people = "06_Delivery/People.md";
        save(
            people,
            &format!(
                "{}\n| Test C | QA | 4 | PROJECT-NEW | 0.4 | 5 | 0 | 0.8 | 0 |",
                w.read(people).unwrap().trim_end()
            ),
        );
        let (mut extra, body) = workspace::parse_note(&independent).unwrap();
        extra["sprint"] = json!(3);
        save(other, &note(extra, &body).unwrap());
        let mixed = calculate();
        let rows = &mixed["forecast"]["caps"];
        assert_eq!(rows[1]["effort"], 1.0);
        assert_eq!(rows[1]["incomplete_items"], json!(["PBI-QA"]));
        assert!(rows[2].get("incomplete_items").is_none());
        assert!(
            mixed["reports"][0]["content"]
                .as_str()
                .unwrap()
                .contains("| 4 | QA | 0.00 | 1.60 | 1.60 | Within capacity |")
        );
        server.abort();
    }
}

#[test]
fn overflow_across_groups() {
    let (_dir, w) = fixture();
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    let save = |p: &str, t: &str| atomic_write(&w.path(p).unwrap(), t.as_bytes()).unwrap();
    save("02_Domain/test/CONTEXT.md",&note(json!({"id":"LANG-test","type":"glossary","context":"test","title":"Test glossary","language":"en","version":1,"doc_status":"draft"}),"# Test glossary").unwrap());
    save("06_Delivery/Planning.md",&note(json!({"type":"planning_config","title":"Planning","language":"en","as_of":"2027-01-03"}),"# Planning").unwrap());
    save("06_Delivery/Iterations.md",&note(json!({"type":"Reference","title":"Iterations","language":"en"}),"# Iterations\n\n| Sprint | Start | End | Goal |\n|---|---|---|---|\n| 2 | 2027-01-11 | 2027-01-15 | Dev |\n| 3 | 2027-01-18 | 2027-01-22 | QA |").unwrap());
    save("06_Delivery/People.md",&note(json!({"type":"Reference","title":"People","language":"en"}),"# People\n\n| Person | Role | Sprint | Project | FTE | Workdays | Absence | Focus | Reserve |\n|---|---|---|---|---|---|---|---|---|\n| Test A | Dev | 2 | PROJECT-NEW | 0.6 | 5 | 0 | 0.8 | 0 |\n| Test B | QA | 3 | PROJECT-NEW | 0.4 | 5 | 0 | 0.8 | 0 |").unwrap());
    let cli = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .args(args)
            .output()
            .unwrap()
    };
    for i in 0..8 {
        let id = format!("PBI-LARGE-{i}");
        let sprint = if i < 4 { Some(2) } else { None };
        let m = json!({"id":id,"type":"pbi","language":"en","title":id,"delivery_status":"proposed","doc_status":"draft","sprint":sprint,"owner":"Control"});
        save(&format!("05_Backlog/{id}.md"),&note(m,"# Large\n\n## Estimates\n\n| Role | O | M | P |\n|---|---|---|---|\n| Dev | 2.5e307 | 2.5e307 | 2.5e307 |").unwrap());
    }
    let out = cli(&["pm", "plan"]);
    let f: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(f["totals"].is_null() && f["stderr"].as_str().unwrap().contains("overflow"));
}

#[test]
fn native_source_review_orders_evidence_before_consumers() {
    let (_dir, w) = fixture();
    let req = "04_Requirements/REQ-PAPER.md";
    let dev = "05_Backlog/PBI-DEV.md";
    let qa = "05_Backlog/PBI-QA.md";
    let tc = "08_Verification/Cases/TC-PAPER.md";
    let plan = "09_Operations/PLAN-PAPER.md";
    let put = |path: &str, kind: &str, parents: &[&str], body: &str| {
        let id = Path::new(path).file_stem().unwrap().to_str().unwrap();
        let mut m = json!({"id":id,"type":kind,"language":"en","doc_status":"draft","title":id,"version":1});
        if !parents.is_empty() {
            m["sources"] = json!(
                parents
                    .iter()
                    .map(|p| json!({"resource":p,"sha256":hash(w.read(p).unwrap().as_bytes())}))
                    .collect::<Vec<_>>()
            );
        }
        atomic_write(&w.path(path).unwrap(), note(m, body).unwrap().as_bytes()).unwrap();
    };
    let cli = |args: &[&str]| -> Value {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("pm")
            .args(args)
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["source_review"].clone()
    };
    put(req, "requirement", &[], "# Paper");
    put(dev, "pbi", &[req], "# Development");
    put(qa, "pbi", &[req, dev], "# Verification");
    put(tc, "testcase", &[req, dev, qa], "# Paper design");
    put(plan, "delivery_plan", &[dev, qa], "# Discussion");
    let old = hash(w.read(req).unwrap().as_bytes());
    put(req, "requirement", &[], "# Paper\n\nEvidence corrected.");
    let v = cli(&["validate"]);
    assert_eq!(v["frontier"], json!([dev]));
    assert_eq!(v["steps"][0]["issues"][0]["recorded"], old);
    assert_eq!(
        v["steps"][0]["issues"][0]["current"],
        hash(w.read(req).unwrap().as_bytes())
    );
    assert_eq!(v["steps"][1]["path"], qa);
    assert_eq!(v["steps"].as_array().unwrap().len(), 4);
    assert_eq!(v, cli(&["validate"]));
    assert_eq!(v, cli(&["impact", "REQ-PAPER"]));
    assert_eq!(v, cli(&["coverage"]));
    let mut args = grounding_args(&w, "Paper design.");
    args["citations"] = json!([{"path":plan,"sha256":hash(w.read(plan).unwrap().as_bytes())}]);
    let err = pm_agent::grounding::Packet::prepare(&w, &args)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains(dev) && err.contains("pm validate"), "{err}");
    put(dev, "pbi", &[req], "# Development");
    assert_eq!(cli(&["validate"])["frontier"], json!([qa]));
    put(qa, "pbi", &[req, dev], "# Verification");
    assert_eq!(cli(&["validate"])["frontier"], json!([tc, plan]));
    put(tc, "testcase", &[req, dev, qa], "# Paper design");
    put(plan, "delivery_plan", &[dev, qa], "# Discussion");
    assert_eq!(cli(&["validate"])["steps"], json!([]));
    std::fs::rename(
        w.path(req).unwrap(),
        w.path("04_Requirements/Renamed.md").unwrap(),
    )
    .unwrap();
    let missing = cli(&["validate"]);
    assert_eq!(missing["frontier"], json!([]));
    assert_eq!(missing["steps"][0]["issues"][0]["status"], "missing");
}

#[test]
fn source_review_quarantines_cycles_and_ambiguous_ids_without_polluting_other_branches() {
    let (_dir, w) = fixture();
    let a = "04_Requirements/REQ-A.md";
    let b = "04_Requirements/REQ-B.md";
    let c = "04_Requirements/REQ-C.md";
    let input = "01_Sources/Assets/changed.txt";
    atomic_write(&w.path(input).unwrap(), b"new").unwrap();
    let put = |p: &str, id: &str, src: &str| {
        let m = json!({"id":id,"type":"requirement","doc_status":"draft","title":id,"language":"en","sources":[{"resource":src,"sha256":hash(b"old")}]});
        atomic_write(&w.path(p).unwrap(), note(m, "# Test").unwrap().as_bytes()).unwrap();
    };
    put(a, "REQ-A", b);
    put(b, "REQ-B", a);
    put(c, "REQ-C", input);
    let run = || pm_agent::validation::run(&w, false).unwrap()["source_review"].clone();
    let result = run();
    assert_eq!(result["frontier"], json!([c]));
    assert_eq!(
        result["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["state"] == "cycle_or_downstream")
            .count(),
        2
    );
    let records = pm_agent::records::Records::load(&w).unwrap();
    let scoped = pm_agent::baselines::impact(&records, "REQ-C").unwrap();
    assert_eq!(
        scoped["source_review"]["steps"].as_array().unwrap().len(),
        1
    );
    let locked = "04_Requirements/REQ-LOCKED.md";
    let approved = note(json!({"id":"REQ-LOCKED","type":"requirement","doc_status":"approved","title":"Locked","language":"en","sources":[{"resource":input,"sha256":hash(b"old")}]}),"# Locked").unwrap();
    atomic_write(&w.path(locked).unwrap(), approved.as_bytes()).unwrap();
    let view = run();
    assert_eq!(view["frontier"], json!([c]));
    assert!(
        view["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["path"] == locked && s["state"] == "controlled_review")
    );
    assert_eq!(w.read(locked).unwrap(), approved);
    put("04_Requirements/other.md", "REQ-C", input);
    let result = run();
    assert_eq!(result["frontier"], json!([]));
    assert_eq!(
        result["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["state"] == "ambiguous_id")
            .count(),
        2
    );
}

#[tokio::test]
async fn source_review_resubmits_exact_candidates_through_native_chat() {
    let (_dir, w) = fixture();
    let source = "01_Sources/Assets/rule.txt";
    let req = "04_Requirements/REQ-PAPER.md";
    let dev = "05_Backlog/PBI-PAPER.md";
    let tc = "08_Verification/Cases/TC-PAPER.md";
    let plan = "09_Operations/PLAN-PAPER.md";
    let prd = "04_Requirements/PRD-PAPER.md";
    let save = |p: &str, s: &str| atomic_write(&w.path(p).unwrap(), s.as_bytes()).unwrap();
    let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
    let rule = "Keep the original identifier.";
    save(source, rule);
    let evd = fixture_evidence(&w, source, rule).await;
    let rows = [
        (req, "requirement", source),
        (dev, "pbi", req),
        (tc, "testcase", dev),
        (plan, "delivery_plan", tc),
        (prd, "prd", plan),
    ];
    let text = |p: &str, k: &str, parent: &str| {
        let id = Path::new(p).file_stem().unwrap().to_str().unwrap();
        let mut m = json!({"id":id,"type":k,"version":1,"title":id,"doc_status":"draft","language":w.language().unwrap(),"sources":[{"resource":parent,"sha256":pin(parent)["sha256"]}],"evidence_paths":[parent]});
        if p == req {
            m["evidence"] = json!(["EVD-REG"]);
            m["sources"]
                .as_array_mut()
                .unwrap()
                .push(json!({"resource":evd,"sha256":pin(evd)["sha256"]}));
            m["evidence_paths"].as_array_mut().unwrap().push(json!(evd));
        }
        if p == dev {
            m["delivery_status"] = json!("proposed");
            m["satisfies"] = json!(["REQ-PAPER"]);
        }
        if p == tc {
            m["requirements"] = json!(["REQ-PAPER"]);
            m["covers_ac"] = json!(["PBI-PAPER#AC-01"]);
        }
        let prefix = if p == dev { "AC-01: " } else { "" };
        note(m, &format!("# Paper\n\n{prefix}{rule}")).unwrap()
    };
    for (p, k, parent) in rows {
        save(p, &text(p, k, parent));
    }
    let unrelated = "09_Operations/UNRELATED.md";
    let missing = note(json!({"id":"UNRELATED","type":"delivery_plan","title":"Other","doc_status":"draft","language":"en","sources":[{"resource":"01_Sources/Assets/gone.txt","sha256":hash(b"old")}]}),"# Unrelated").unwrap();
    save(unrelated, &missing);
    let old = w.read(req).unwrap();
    save(req, &old.replace("# Paper", "# Corrected evidence"));
    let corrected = w.read(req).unwrap();
    let previous = w.read(prd).unwrap();
    let (url, queue, _, task) = server(vec![]).await;
    let cfg = config(url, Protocol::ChatCompletions);
    save(".pm-agent/config.toml", &toml::to_string(&cfg).unwrap());
    let mut paths = vec![source, req, evd];
    for (p, k, parent) in rows.into_iter().skip(1) {
        let review = pm_agent::validation::run(&w, false).unwrap();
        assert_eq!(review["source_review"]["frontier"], json!([p]));
        let content = text(p, k, parent);
        let args = json!({"preview":p==prd,"path":p,"expected_hash":pin(p)["sha256"],"citations":[pin(parent)],"content":content});
        let packet = pm_agent::grounding::Packet::prepare(&w, &args).unwrap();
        let verdict = json!({"decision":"supported","checked_sources":paths,"assessments":assessment_values(&content,source,rule),"findings":[],"question":"","body":""});
        queue.lock().unwrap().extend([
            chat("", vec![call(0, "submit", "write_draft", args)]),
            chat(
                "",
                vec![call(0, "review", "submit_grounding_review", verdict)],
            ),
            chat("Reviewed.", vec![]),
        ]);
        let out = json_chat(&w)
            .arg("Check the current evidence and revise the affected paper draft.")
            .output()
            .await
            .unwrap();
        if p == prd {
            let stream = chat_json_output(out, 0, "waiting_draft_review");
            let last = stream.last().unwrap();
            assert_eq!(previous, w.read(prd).unwrap());
            let apply = [
                "--session",
                last["session_id"].as_str().unwrap(),
                "--apply-draft",
                last["pending"]["preview_id"].as_str().unwrap(),
            ];
            chat_json_output(
                json_chat(&w).args(apply).output().await.unwrap(),
                0,
                "completed",
            );
            assert!(
                !json_chat(&w)
                    .args(apply)
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
        } else {
            chat_json_output(out, 0, "completed");
        }
        assert_eq!(w.read(p).unwrap(), packet.candidate, "{p}");
        paths.push(p);
    }
    assert_eq!(w.read(req).unwrap(), corrected);
    assert_eq!(w.read(source).unwrap(), rule);
    let result = tools::run_pm(&w, "coverage", &[]).await.unwrap();
    assert_eq!(
        result["source_review"]["steps"].as_array().unwrap().len(),
        1
    );
    assert_eq!(result["source_review"]["steps"][0]["path"], unrelated);
    assert_eq!(w.read(unrelated).unwrap(), missing);
    assert_eq!(
        result["coverage"][0]["design_freshness"]["TC-PAPER"]["status"],
        "current"
    );
    assert_eq!(result["coverage"][0]["passed_runs"], json!([]));
    task.abort();
}

#[test]
fn source_review_manual_questions_are_not_positive_evidence() {
    use pm_agent::{grounding, provider::Completion};
    let (_dir, w) = fixture();
    for path in [
        "07_Decisions/QUESTION-local.md",
        "07_Decisions/Manual/Choice.md",
    ] {
        let text = note(
            json!({"id":"QUESTION-local","type":"question","workflow_status":"open"}),
            "# Which rule?\n\nProposed only.",
        )
        .unwrap();
        atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap();
        let mut args = grounding_args(&w, "The proposed rule is approved.");
        args["citations"] = json!([{"path":path,"sha256":hash(text.as_bytes())}]);
        let packet = grounding::Packet::prepare(&w, &args).unwrap();
        let completion=Completion{reasoning:String::new(),text:String::new(),calls:vec![Call{execution_id:None,id:"review".into(),name:"submit_grounding_review".into(),arguments:review_wire(json!({"decision":"supported","checked_sources":[path],"assessments":assessment_values(&packet.candidate,path,&text),"findings":[],"question":"","body":""})).to_string()}],items:vec![],usage:None};
        assert!(
            grounding::parse(&packet, &completion)
                .unwrap_err()
                .to_string()
                .contains("independent")
        );
        assert_eq!(w.read(path).unwrap(), text);
        std::fs::remove_file(w.path(path).unwrap()).unwrap();
    }
}

#[test]
fn enabler_origin_type_is_checked_before_review_or_waiting_on_estimates() {
    let (_dir, w) = fixture();
    let target = "05_Backlog/PBI-TEST-ORIGIN.md";
    for (kind, id) in [("prd", "PRD-ORIGIN"), ("requirement", "REQ-ORIGIN")] {
        let path = format!("04_Requirements/{id}.md");
        let content = note(
            json!({"type":kind,"id":id,"title":"Print","language":"en","doc_status":"draft"}),
            "# Print",
        )
        .unwrap();
        atomic_write(&w.path(&path).unwrap(), content.as_bytes()).unwrap();
        let candidate = note(json!({"type":"pbi","work_type":"enabler","delivery_status":"proposed","id":"PBI-TEST-ORIGIN","title":"Check","language":"en","doc_status":"draft","origins":[path]}),"# Check").unwrap();
        let args = json!({"path":target,"content":candidate,"expected_hash":null,"citations":[{"path":path,"sha256":hash(content.as_bytes())}]});
        let result = pm_agent::grounding::Packet::prepare(&w, &args);
        if kind == "prd" {
            assert!(format!("{:#}", result.unwrap_err()).contains("WORK_ORIGIN"));
        } else {
            result.unwrap();
        }
        assert!(!w.path(target).unwrap().exists());
    }
}

#[tokio::test]
async fn blank_locator_does_not_turn_editorial_rejection_into_evidence() {
    for mode in [
        "revision",
        "supported",
        "twice",
        "out_of_range",
        "empty",
        "empty_twice",
    ] {
        let (_dir, w) = fixture();
        let source = "01_Sources/Assets/grounding.txt";
        let claim = if mode == "revision" {
            "Print numbers.\nNo tests have ever run."
        } else {
            "Print numbers.\nExecution status unknown."
        };
        let mut args = grounding_args(&w, claim);
        let original = "# Print\n\nPrint numbers.";
        atomic_write(&w.path(source).unwrap(), original.as_bytes()).unwrap();
        args["citations"][0]["sha256"] = json!(hash(original.as_bytes()));
        let packet = pm_agent::grounding::Packet::prepare(&w, &args).unwrap();
        let mut bad = json!({"decision":"revise_draft","checked_sources":[source],"question":"","body":"","findings":[{"unit_id":3,"decision_impact":"wording","reason":"Report only the missing evidence."}],"assessments":[
 {"unit_id":1,"classification":"structural","rationale":"Heading","evidence":[]},
 {"unit_id":2,"classification":"supported","rationale":"Print","evidence":[{"path":source,"line":2}]},
 {"unit_id":3,"classification":"needs_clarification","rationale":"Unsupported absence","evidence":[]}]});
        if mode == "out_of_range" {
            bad["assessments"][1]["evidence"][0]["line"] = json!(99);
        }
        let repair = matches!(mode, "supported" | "twice" | "empty" | "empty_twice");
        if mode.starts_with("empty") {
            bad["assessments"][1]["evidence"] = json!([]);
        }
        if repair {
            bad["decision"] = json!("supported");
            bad["findings"] = json!([]);
            bad["assessments"][2] = json!({"unit_id":3,"classification":"unknown","rationale":"Not confirmed","evidence":[]});
        }
        let review = |v| chat("", vec![call(0, "check", "submit_grounding_review", v)]);
        let mut script = vec![
            chat("", vec![call(0, "first", "write_draft", args)]),
            review(bad.clone()),
        ];
        if repair {
            if matches!(mode, "supported" | "empty") {
                bad["assessments"][1]["evidence"] = json!([{"path":source,"line":3}]);
            }
            script.push(review(bad));
        }
        script.push(chat("Done", vec![]));
        let (url, _, requests, task) = server(script).await;
        let cfg = config(url, Protocol::ChatCompletions);
        let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "prd").unwrap();
        rt.input(&mut s, "Prepare draft.").unwrap();
        let (tx, _rx) = events();
        let result = rt.run(&mut s, None, &tx, &CancellationToken::new()).await;
        assert_eq!(
            result.is_ok() && s.status != Status::Failed,
            matches!(mode, "revision" | "supported" | "empty"),
            "{mode} {:?}",
            s.error
        );
        assert_eq!(s.draft_reviews.len(), if repair { 2 } else { 1 });
        assert_eq!(
            s.draft_reviews[0].outcome,
            Some(pm_agent::grounding::ReviewOutcome::InvalidResponse)
        );
        assert!(s.draft_reviews[0].review.is_none() && s.questions.is_empty());
        if mode == "revision" {
            let history = serde_json::to_string(&s.history).unwrap();
            assert!(
                history.contains("revision_required")
                    && history.contains("Report only the missing evidence.")
            );
            assert_eq!(requests.lock().unwrap().len(), 3);
        }
        if matches!(mode, "supported" | "empty") {
            assert_eq!(
                s.draft_reviews[0].packet_sha256,
                s.draft_reviews[1].packet_sha256
            );
            assert_eq!(
                s.draft_reviews[1].outcome,
                Some(pm_agent::grounding::ReviewOutcome::Supported)
            );
        }
        if matches!(mode, "supported" | "empty") {
            assert_eq!(w.read(&packet.path).unwrap(), packet.candidate);
        } else {
            assert!(!w.path(&packet.path).unwrap().exists(), "{mode}");
        }
        task.abort();
    }
}

fn response_items(items: Value) -> String {
    format!(
        "data: {}\n\n",
        json!({"type":"response.completed","response":{"status":"completed","output":items,"usage":{"input_tokens":10,"output_tokens":2,"total_tokens":12}}})
    )
}

fn response_message(text: &str) -> Value {
    json!({"type":"message","role":"assistant","phase":"final_answer","status":"completed","content":[{"type":"output_text","text":text}]})
}

#[tokio::test]
async fn responses_empty_after_publication_requires_manual_continue() {
    publication_reply(false, false, false).await;
}

#[tokio::test]
async fn responses_repeated_publication_request_reports_pending_draft() {
    for compact in [false, true] {
        publication_reply(true, compact, false).await;
    }
}

#[tokio::test]
async fn decision_draft_compaction_and_blank() {
    publication_reply(false, true, true).await;
}

async fn publication_reply(repeated: bool, compact: bool, selected: bool) {
    let target = if selected {
        "04_Requirements/BRD-ROOM.md"
    } else if !repeated {
        "04_Requirements/PRD-ROOM.md"
    } else {
        "04_Requirements/REQ-ROOM.md"
    };
    let (_dir, w) = fixture();
    let tool = |name: &str, args: Value| {
        response_items(
            json!([{"type":"function_call","call_id":name,"name":name,"arguments":args.to_string()}]),
        )
    };
    let (url,queue,requests,task)=server(vec![tool("ask_clarification",json!({"question":"Which room is in scope?","body":"Room choice affects the booking scope.","decision_impact":"decision","blocking_scope":"records","affected_paths":[target]}))]).await;
    let cfg = config(url, Protocol::Responses);
    let path = w.path(".pm-agent/response.toml").unwrap();
    atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "workflow").unwrap();
    if compact {
        rt.input(&mut s, "Read prior context.").unwrap();
        compact_fixture_exchange(
            &mut s.history,
            &Protocol::Responses,
            "old",
            Some(json!({"content":"prior ".repeat(120_000)})),
        );
    }
    rt.input(&mut s, "Confirm room scope.").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::WaitingClarification, "{:?}", s.error);
    let question = s.questions[0].path.clone();
    rt.answer(&mut s, &question, "Room A only.").unwrap();
    let staged = "Room A staged. Please run /finish-grilling.";
    queue.lock().unwrap().extend([
        tool(
            "resolve_clarification",
            json!({"path":question,"disposition":"decision","resolution":"Room A only."}),
        ),
        format!(
            "data: {}\n\n{}",
            json!({"type":"response.output_text.delta","delta":staged}),
            response_items(json!([response_message(staged)]))
        ),
        if repeated {
            response_items(json!([response_message(staged)]))
        } else {
            response_items(json!([{"type":"reasoning","summary":[]},response_message("   ")]))
        },
        response_items(json!([response_message("Recovered.")])),
    ]);
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    confirm_phase(&w, &rt.store, &mut s);
    let receipts = s.clarification_receipts(&w).unwrap();
    assert!(receipts[0].has_pending_draft());
    let receipt = serde_json::to_value(&receipts[0]).unwrap();
    assert_eq!(receipt["adoption"][0]["path"], target);
    assert!(receipt.get("draft_paths").is_none());
    let options = s.draft_options(&w).unwrap();
    assert_eq!(options.available.len(), 1);
    assert_eq!(options.available[0].target(), target);
    assert!(options.blocked.is_empty(), "{:?}", options.blocked);
    let published = w.read(&question).unwrap();
    let prior = rt.store.calls(&s.id).unwrap().len();
    let resume = || {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&path)
            .args(["chat", "--session", &s.id, "--json"]);
        cmd
    };
    if selected {
        let id = workspace::parse_note(&published).unwrap().0["id"].clone();
        let events = chat_json_output(
            resume()
                .args(["--decision-draft", "create", id.as_str().unwrap(), target])
                .output()
                .await
                .unwrap(),
            2,
            "failed",
        );
        let last = events.last().unwrap();
        let op = &last["continuation"]["decision_draft"];
        assert_eq!(last["turn_result"], "empty");
        assert_eq!(last["task"]["state"], "recoverable");
        assert_eq!(op["state"], "pending");
        assert_eq!(last["task"]["kind"], "decision_draft");
        assert_eq!(
            op["selection"]["question_sha256"],
            hash(published.as_bytes())
        );
        assert_eq!(op["selection"]["action"], "create");
        assert_eq!(op["selection"]["target"], target);
        assert_eq!(op["selection"]["expected_hash"], Value::Null);
        let request = requests.lock().unwrap().last().unwrap().clone();
        assert!(
            request["instructions"]
                .as_str()
                .unwrap()
                .contains("Operator-selected draft operation")
        );
        let end: Session = rt.store.load(&s.id).unwrap();
        assert!(end.context_checkpoint.is_some());
        assert_eq!(
            serde_json::to_value(end.continuation(&w).unwrap()).unwrap()["decision_draft"],
            *op
        );
        queue
            .lock()
            .unwrap()
            .push_front(response_items(json!([response_message("")])));
        let empty = chat_json_output(resume().output().await.unwrap(), 2, "failed");
        let repeated = empty.last().unwrap();
        assert_eq!(repeated["terminal"]["empty_streak"], 2, "{repeated}");
        assert!(
            repeated["diagnostic"]
                .as_str()
                .unwrap()
                .contains("Repeated empty")
        );
        assert_eq!(repeated["continuation"]["decision_draft"], *op);
        assert_eq!(repeated["task"]["id"], last["task"]["id"]);
        assert_eq!(rt.store.calls(&s.id).unwrap().len(), prior);
        let events = chat_json_output(resume().output().await.unwrap(), 0, "completed");
        let resumed = events.last().unwrap();
        assert_eq!(resumed["continuation"]["decision_draft"], *op);
        assert_eq!(resumed["task"]["id"], last["task"]["id"]);
        assert_eq!(resumed["turn_result"], "paused");
        assert!(
            requests.lock().unwrap().last().unwrap()["instructions"]
                .as_str()
                .unwrap()
                .contains("Operator-selected draft operation")
        );
        assert_eq!(w.read(&question).unwrap(), published);
        assert!(!w.path(target).unwrap().exists());
        task.abort();
        return;
    }
    if repeated {
        let before = s.history.clone();
        let events = chat_json_output(resume().output().await.unwrap(), 0, "completed");
        let last = events.last().unwrap();
        let receipt = &last["clarification_receipts"][0];
        let id = workspace::parse_note(&published).unwrap().0["id"].clone();
        assert_eq!(receipt["question_id"], id);
        assert_eq!(receipt["section"], id);
        assert_eq!(receipt["question_sha256"], hash(published.as_bytes()));
        let asset = receipt["answer_path"].as_str().unwrap();
        assert_eq!(
            receipt["answer_sha256"],
            hash(w.read(asset).unwrap().as_bytes())
        );
        assert_eq!(receipt["state"], "published");
        let request = requests.lock().unwrap().last().unwrap().clone();
        let system = request["instructions"].as_str().unwrap();
        assert!(system.contains("Do not ask again"));
        assert!(
            system
                .contains(&serde_json::to_string(&s.clarification_receipts(&w).unwrap()).unwrap())
        );
        assert!(
            !request["input"]
                .to_string()
                .contains("staged_for_phase_review")
        );
        assert_eq!(
            request["input"].as_array().unwrap().last().unwrap(),
            &response_message(staged)
        );
        let end: Session = rt.store.load(&s.id).unwrap();
        assert_eq!(end.context_checkpoint.is_some(), compact);
        assert_eq!(&end.history[..before.len()], before);
        assert_eq!(end.last_output, staged);
        assert_eq!(w.read(&question).unwrap(), published);
        assert_eq!(rt.store.calls(&s.id).unwrap().len(), prior);
        assert_eq!(requests.lock().unwrap().len(), 4);
        assert_eq!(last["continuation"]["outcome"], "reply");
        assert_eq!(last["continuation"]["saved_drafts"], json!([]));
        assert_eq!(
            last["continuation"]["review_published_targets"],
            json!([{"question_id":id,"path":"04_Requirements/REQ-ROOM.md"}])
        );
        let summary = end.continuation(&w).unwrap().unwrap().summary().unwrap();
        assert!(summary.contains("already published") && summary.contains("adoption pending"));
        let legacy = |session: &Session| {
            let mut saved = serde_json::to_value(session).unwrap();
            saved["phase"]
                .as_object_mut()
                .unwrap()
                .remove("published_at");
            let prior: Session = serde_json::from_value(saved).unwrap();
            serde_json::to_value(prior.continuation(&w).unwrap()).unwrap()
        };
        assert_eq!(legacy(&end), last["continuation"]);
        let mut unrelated = resume();
        unrelated.arg("Summarize the inventory only.");
        let events = chat_json_output(unrelated.output().await.unwrap(), 0, "completed");
        let next = events.last().unwrap();
        assert_eq!(
            next["clarification_receipts"],
            last["clarification_receipts"]
        );
        assert_eq!(
            next["continuation"],
            json!({"outcome":"reply","saved_drafts":[]})
        );
        let reopened: Session = rt.store.load(&s.id).unwrap();
        assert_eq!(legacy(&reopened), next["continuation"]);
        assert_eq!(
            serde_json::to_value(reopened.continuation(&w).unwrap()).unwrap(),
            next["continuation"]
        );
        assert_eq!(w.read(&question).unwrap(), published);
        assert_eq!(rt.store.calls(&s.id).unwrap().len(), prior);
        assert_eq!(requests.lock().unwrap().len(), 5);
        atomic_write(&w.path(asset).unwrap(), b"changed").unwrap();
        let stale = serde_json::to_value(end.continuation(&w).unwrap()).unwrap();
        assert!(stale.get("review_published_targets").is_none());
        task.abort();
        return;
    }
    let events = chat_json_output(resume().output().await.unwrap(), 2, "failed");
    let last = events.last().unwrap();
    let message = last["diagnostic"].as_str().unwrap();
    assert!(
        message.contains("No output") && message.contains("/continue") && message.contains(&s.id)
    );
    assert_eq!(last["continuation"]["outcome"], "no_output");
    let receipt = &last["clarification_receipts"];
    assert_eq!(receipt[0]["state"], "published");
    let saved: Session = rt.store.load(&s.id).unwrap();
    assert_eq!(requests.lock().unwrap().len(), 4);
    assert_eq!(saved.status, Status::Failed);
    assert_eq!(saved.history.last(), Some(&response_message("   ")));
    assert_eq!(saved.usage.unwrap().total_tokens, Some(12));
    assert_eq!(last["terminal"]["empty_streak"], 1);
    assert_eq!(last["terminal"]["final_bytes"], 3);
    assert_eq!(last["terminal"]["tool_calls"], 0);
    assert_eq!(last["terminal"]["published"], 1);
    assert_eq!(last["terminal"]["pending_targets"], 1);
    queue.lock().unwrap().push_front(response_items(json!([{"type":"reasoning","summary":[],"encrypted_content":"opaque-test-only"},response_message("")])));
    let again = chat_json_output(resume().output().await.unwrap(), 2, "failed");
    let again = again.last().unwrap();
    assert_eq!(again["task"]["id"], last["task"]["id"]);
    assert_eq!(again["continuation"]["outcome"], "no_output");
    assert_eq!(again["terminal"]["empty_streak"], 2);
    assert_eq!(again["terminal"]["final_bytes"], 0);
    assert_eq!(
        again["terminal"]["context_sha256"],
        last["terminal"]["context_sha256"]
    );
    assert!(!again.to_string().contains("opaque-test-only"));
    assert_eq!(again["clarification_receipts"], *receipt);
    assert_eq!(rt.store.calls(&s.id).unwrap().len(), prior);
    assert_eq!(requests.lock().unwrap().len(), 5);
    let events = chat_json_output(resume().output().await.unwrap(), 0, "completed");
    assert_eq!(events.last().unwrap()["terminal"]["empty_streak"], 0);
    assert_eq!(events.last().unwrap()["continuation"]["outcome"], "reply");
    assert_eq!(events.last().unwrap()["clarification_receipts"], *receipt);
    assert_eq!(events.last().unwrap()["status"], "completed");
    assert_eq!(
        events
            .iter()
            .filter_map(|e| e["text"].as_str())
            .collect::<String>(),
        "Recovered."
    );
    let end: Session = rt.store.load(&s.id).unwrap();
    assert_eq!(end.last_output, "Recovered.");
    assert_eq!(
        end.history
            .iter()
            .filter(|v| **v == response_message("Recovered."))
            .count(),
        1
    );
    assert_eq!(end.request_ledger.unwrap().requests.len(), 6);
    assert_eq!(w.read(&question).unwrap(), published);
    assert_eq!(rt.store.calls(&s.id).unwrap().len(), prior);
    assert_eq!(requests.lock().unwrap().len(), 6);
    task.abort();
}

#[tokio::test]
async fn responses_cli_distinguishes_empty_refusal_and_terminal_text() {
    let (_dir, w) = fixture();
    let done = response_items(json!([response_message("Visible.")]));
    let (url,_,requests,task)=server(vec![
        response_items(json!([response_message("")])),
        response_items(json!([{"type":"message","role":"assistant","content":[{"type":"refusal","refusal":"Declined."}]}])),
        response_items(json!([{"type":"message","role":"assistant","content":[{"type":"refusal","refusal":"Declined."}]}])),
        done.clone(),
        format!("data: {}\n\n{done}",json!({"type":"response.output_text.delta","delta":"Visible."})),
    ]).await;
    let path = w.path(".pm-agent/response.toml").unwrap();
    atomic_write(
        &path,
        toml::to_string(&config(url, Protocol::Responses))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let run = || {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&path)
            .args(["chat", "Synthetic request."]);
        cmd
    };
    let empty = run().output().await.unwrap();
    let diagnostic = String::from_utf8(empty.stderr).unwrap();
    assert_eq!(empty.status.code(), Some(2));
    assert!(
        diagnostic.contains("No output") && diagnostic.contains("/continue"),
        "{diagnostic}"
    );
    let refusal = run().output().await.unwrap();
    let diagnostic = String::from_utf8(refusal.stderr).unwrap();
    assert_eq!(refusal.status.code(), Some(2));
    assert!(
        diagnostic.contains("refused") && !diagnostic.contains("/continue"),
        "{diagnostic}"
    );
    let refused = chat_json_output(run().arg("--json").output().await.unwrap(), 2, "failed");
    assert_eq!(refused.last().unwrap()["turn_result"], "refused");
    assert_eq!(refused.last().unwrap()["task"]["state"], "recoverable");
    assert_eq!(
        refused.last().unwrap()["continuation"]["outcome"],
        "refused"
    );
    for _ in 0..2 {
        let visible = run().output().await.unwrap();
        assert!(visible.status.success());
        assert!(String::from_utf8_lossy(&visible.stderr).contains("no draft save verified"));
        assert_eq!(
            String::from_utf8(visible.stdout)
                .unwrap()
                .matches("Visible.")
                .count(),
            1
        );
    }
    assert_eq!(requests.lock().unwrap().len(), 5);
    task.abort();
}

async fn check_response_text(delta: Value, items: Value, visible: &str, answer: &str) {
    let (_dir, w) = fixture();
    let stream = format!("data: {delta}\n\n{}", response_items(items.clone()));
    let (url, _, requests, task) = server(vec![stream]).await;
    let cfg = config(url, Protocol::Responses);
    let path = w.path(".pm-agent/response.toml").unwrap();
    atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
    let rt = Runtime::open(w.clone(), cfg).await.unwrap();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .arg("--config")
        .arg(path)
        .args(["chat", "Synthetic request.", "--json"])
        .output()
        .await
        .unwrap();
    let events = if answer.is_empty() {
        let events = chat_json_output(output, 2, "failed");
        assert!(
            events.last().unwrap()["diagnostic"]
                .as_str()
                .unwrap()
                .contains("No output")
        );
        events
    } else {
        chat_json_output(output, 0, "completed")
    };
    let mut text = String::new();
    let mut replaced = false;
    for e in &events {
        match e["type"].as_str().unwrap() {
            "assistant.text.delta" => text.push_str(e["text"].as_str().unwrap()),
            "assistant.text.replace" => {
                assert!(!replaced);
                assert_eq!(e["previous_bytes"], text.len());
                text = e["text"].as_str().unwrap().to_owned();
                replaced = true;
            }
            _ => {}
        }
    }
    assert_eq!(
        replaced,
        !visible.starts_with(delta["delta"].as_str().unwrap())
    );
    assert_eq!(text, visible);
    let saved: Session = rt
        .store
        .load(events[0]["session_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(saved.last_output, answer);
    assert!(saved.history.ends_with(items.as_array().unwrap()));
    assert_eq!(requests.lock().unwrap().len(), 1);
    task.abort();
}

#[tokio::test]
async fn responses_reconcile_terminal_message_after_commentary() {
    let mut intro = response_message("Checking.");
    intro["phase"] = json!("commentary");
    intro["id"] = json!("intro");
    let delta = json!({"type":"response.output_text.delta","item_id":"intro","output_index":0,"content_index":0,"delta":"Checking."});
    check_response_text(
        delta,
        json!([intro, response_message("Final decision.")]),
        "Checking.Final decision.",
        "Final decision.",
    )
    .await;
}

#[tokio::test]
async fn responses_reconcile_terminal_suffix() {
    let delta = json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":"Final "});
    check_response_text(
        delta,
        json!([response_message("Final decision.")]),
        "Final decision.",
        "Final decision.",
    )
    .await;
}

#[tokio::test]
async fn responses_reconcile_content_parts_and_missing_coordinates() {
    let mut message = response_message("First.");
    message["content"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"output_text","text":"First."}));
    let delta = json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":"First."});
    check_response_text(delta, json!([message]), "First.First.", "First.First.").await;
    check_response_text(
        json!({"type":"response.output_text.delta","delta":"答"}),
        json!([response_message("答案")]),
        "答案",
        "答案",
    )
    .await;
    check_response_text(
        json!({"type":"response.output_text.delta","delta":"暫定"}),
        json!([response_message("取消")]),
        "取消",
        "取消",
    )
    .await;
}

#[tokio::test]
async fn responses_reconcile_commentary_is_not_an_answer() {
    let mut intro = response_message("Checking.");
    intro["phase"] = json!("commentary");
    let delta = json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":"Checking."});
    check_response_text(delta, json!([intro, response_message("")]), "Checking.", "").await;
}

#[tokio::test]
async fn brownfield_b_q1_tracks_reviewed_adoption() {
    check_brownfield(Protocol::ChatCompletions, None).await;
}

#[tokio::test]
async fn strict_responses_published_decision() {
    check_brownfield(Protocol::Responses, None).await;
}

#[tokio::test]
async fn decision_draft_brownfield_create() {
    check_brownfield(Protocol::ChatCompletions, Some(true)).await;
}

#[tokio::test]
async fn decision_draft_responses_create() {
    check_brownfield(Protocol::Responses, Some(true)).await;
}

#[tokio::test]
async fn decision_draft_save_without_applied_unit_stays_pending() {
    check_brownfield(Protocol::ChatCompletions, Some(false)).await;
}

#[tokio::test]
async fn decision_draft_greenfield_create_after_revision() {
    greenfield_create(RevisionFixture::Normal).await;
}

#[tokio::test]
async fn decision_draft_create_continue_without_held_question() {
    greenfield_create(RevisionFixture::NoHold).await;
}

#[tokio::test]
async fn decision_draft_create_without_origin_receipt() {
    greenfield_create(RevisionFixture::MissingReceipt).await;
}

#[tokio::test]
async fn decision_draft_old_question_does_not_attach_to_new_task() {
    greenfield_create(RevisionFixture::OtherTask).await;
}

#[tokio::test]
async fn decision_draft_token_limit_preserves_revision_and_repair() {
    greenfield_create(RevisionFixture::Budget).await;
}

#[tokio::test]
async fn changed_playbook_stops_the_inner_revision_before_resampling() {
    greenfield_create(RevisionFixture::ChangedPlaybook).await;
}

#[tokio::test]
async fn changed_guidance_blocks_repair_and_preview() {
    for case in [
        RevisionFixture::BeforeRepair,
        RevisionFixture::DuringRepair,
        RevisionFixture::Supported,
    ] {
        greenfield_create(case).await;
    }
}

#[tokio::test]
async fn selected_confirmation_preserves_preview_when_guidance_changes() {
    greenfield_create(RevisionFixture::Confirmation).await;
}

#[tokio::test]
async fn decision_draft_create_retry_adopts_on_revision() {
    greenfield_create(RevisionFixture::Retry).await;
}

#[tokio::test]
async fn decision_draft_repeated_retry_then_ordinary_successor() {
    for keep in [true, false] {
        greenfield_create(RevisionFixture::Successor { keep }).await;
    }
}

#[derive(Clone, Copy)]
enum RevisionFixture {
    Successor { keep: bool },
    Retry,
    NoHold,
    MissingReceipt,
    OtherTask,
    Confirmation,
    BeforeRepair,
    DuringRepair,
    Supported,
    Normal,
    Budget,
    ChangedPlaybook,
}

async fn greenfield_create(case: RevisionFixture) {
    let limited = matches!(case, RevisionFixture::Budget);
    let interrupt = matches!(case, RevisionFixture::ChangedPlaybook);
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        delivery_focus(&w);
        let target = "04_Requirements/BRD-CLASS-SIGNUP.md";
        let src = "01_Sources/Assets/G3.md";
        let fact = "Initial waitlist planning assumes manual backfill.";
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        let decision = "Use manual backfill for the initial waitlist. Only ranking exceptions and retention timing remain undecided.";
        let mut ask = json!({"question":"G-Q2: How should the first waitlist be filled?","body":"Affects signup.","blocking_scope":"records","decision_impact":"decision","affected_paths":[target],"related":[{"question":"Which login is required?","body":"Formal login is unresolved.","blocking_scope":"records","decision_impact":"decision","affected_paths":["04_Requirements/PRD-LOGIN.md"]}]});
        let successor = matches!(case, RevisionFixture::Successor { .. });
        let retry = successor || matches!(case, RevisionFixture::Retry);
        let no_hold = retry || matches!(case, RevisionFixture::NoHold);
        if no_hold {
            ask.as_object_mut().unwrap().remove("related");
        }
        let reply = |text: &str, calls| match protocol {
            Protocol::ChatCompletions => budget_chat(text, calls, json!({"total_tokens":12})),
            Protocol::Responses => fixture_reply(&protocol, text, calls),
        };
        let tool = |id, name, args| reply("", vec![call(0, id, name, args)]);
        let guide = "90_Agent/Playbooks/04-BRD.md";
        let original_guide = w.read(guide).unwrap();
        let file = w.path(guide).unwrap();
        let (url, queue, observed, server) =
            server_with_hook(vec![tool("ask", "ask_clarification", ask)], move |reply| {
                if match case {
                    RevisionFixture::BeforeRepair => reply.contains("unit_id_extra"),
                    RevisionFixture::DuringRepair => reply.contains("repair-final"),
                    RevisionFixture::Supported => reply.contains("support-final"),
                    _ => interrupt && reply.contains("Remove unsupported phase two schedule."),
                } {
                    let mut changed = std::fs::read(&file).unwrap();
                    changed.extend_from_slice(b"\nChanged while reviewing.\n");
                    atomic_write(&file, &changed).unwrap();
                }
            })
            .await;
        let cfg = config(url, protocol.clone());
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&cfg).unwrap().as_bytes(),
        )
        .unwrap();
        let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "workflow").unwrap();
        let objective = "Review course signup.\nDeliverables: BRD -> PLAN";
        rt.input(&mut s, objective).unwrap();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        let parent = serde_json::to_value(s.task_status(&w).unwrap()).unwrap();
        let q = s.questions[0].path.clone();
        if matches!(case, RevisionFixture::OtherTask) {
            rt.input(
                &mut s,
                "Independent new request.\nDeliverables: BRD -> PLAN",
            )
            .unwrap();
            queue
                .lock()
                .unwrap()
                .push_back(reply("Separate task.", vec![]));
            rt.run(&mut s, None, &events().0, &CancellationToken::new())
                .await
                .unwrap();
            assert_ne!(
                serde_json::to_value(s.task_status(&w).unwrap()).unwrap()["id"],
                parent["id"]
            );
        }
        let login = s.questions.get(1).map(|question| question.path.clone());
        let open = login.as_ref().map(|path| w.read(path).unwrap());
        for (path, answer, disposition) in std::iter::once((&q, decision, "decision")).chain(
            login
                .as_ref()
                .map(|path| (path, "Login pending", "deferred")),
        ) {
            rt.answer(&mut s, path, answer).unwrap();
            queue.lock().unwrap().extend([
                tool(
                    disposition,
                    "resolve_clarification",
                    json!({"path":path,"disposition":disposition,"resolution":answer}),
                ),
                reply("Recorded.", vec![]),
            ]);
            rt.run(&mut s, None, &events().0, &CancellationToken::new())
                .await
                .unwrap();
        }
        confirm_phase(&w, &rt.store, &mut s);
        let published = w.read(&q).unwrap();
        let meta = workspace::parse_note(&published).unwrap().0;
        let asset = meta["answer_path"].as_str().unwrap();
        let answer = w.read(asset).unwrap();
        let id = meta["id"].as_str().unwrap();
        let fixture = DecisionFixture {
            w: &w,
            session: &s.id,
            q: &q,
            queue: &queue,
            observed: &observed,
        };
        let content=note(json!({"id":"BRD-CLASS-SIGNUP","type":"brd","language":w.language().unwrap(),"version":1,"doc_status":"draft","title":"Course signup"}),&format!("# Course signup\n\n{decision}")).unwrap();
        let pin = |path: &str| json!({"path":path,"sha256":hash(w.read(path).unwrap().as_bytes())});
        let mut args = json!({"path":target,"expected_hash":null,"content":content,"citations":[pin(src),pin(&q)]});
        let mut review = json!({"decision":"supported","checked_sources":[src,q,asset],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
        review["assessments"][1]["evidence"] =
            json!([{"path":asset,"line":fixture_line(&answer,decision)}]);
        review["assessments"][1]["applies_decisions"] = json!([id]);
        if protocol == Protocol::Responses {
            review["decision_impact"] = Value::Null;
            review["assessments"][0]["applies_decisions"] = Value::Null;
        }
        decision_dependencies(&w, &mut args, &mut review).await;
        let mut select = ["--decision-draft", "create", id, target];
        if retry {
            let mut first = args.clone();
            let (mut meta, body) =
                workspace::parse_note(args["content"].as_str().unwrap()).unwrap();

            let mut initial = review.clone();
            initial["assessments"][1]["evidence"] = json!([{"path":src,"line":1}]);
            if protocol == Protocol::Responses {
                initial["assessments"][1]["applies_decisions"] = Value::Null;
            } else {
                initial["assessments"][1]
                    .as_object_mut()
                    .unwrap()
                    .remove("applies_decisions");
            }
            for version in 1..=if successor { 2 } else { 1 } {
                meta["version"] = json!(version);
                meta["title"] = json!(format!("Course signup revision {version}"));
                first["content"] =
                    json!(note(meta.clone(), &format!("# Course signup\n\n{fact}")).unwrap());
                let prior = w.read(target).ok();
                queue.lock().unwrap().extend([
                    tool("initial", "write_draft", first.clone()),
                    tool("initial-review", "submit_grounding_review", initial.clone()),
                ]);
                let preview = fixture.chat(&select, true).await;
                assert_eq!(preview["task"]["parent_id"], parent["id"]);
                assert_eq!(w.read(target).ok(), prior);
                let token = preview["pending"]["preview_id"].as_str().unwrap();
                let saved = fixture.chat(&["--apply-draft", token], true).await;
                assert_eq!(saved["continuation"]["decision_draft"]["state"], "pending");
                assert!(w.read(target).unwrap().contains(fact));
                select[1] = "revise";
                assert_eq!(
                    workspace::parse_note(&w.read(target).unwrap()).unwrap().0["version"],
                    version
                );
                first["expected_hash"] = pin(target)["sha256"].clone();
            }
            args["expected_hash"] = pin(target)["sha256"].clone();
            meta["version"] = json!(if successor { 3 } else { 2 });
            args["content"] = json!(note(meta, &body).unwrap());
        }
        let ordinary = (args.clone(), review.clone());
        let before = retry.then(|| w.read(target).unwrap());
        let n = observed.lock().unwrap().len();
        if matches!(case, RevisionFixture::MissingReceipt) {
            let db =
                rusqlite::Connection::open(w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            assert_eq!(db.execute("UPDATE ledger SET session='foreign' WHERE session=?1 AND name='ask_clarification'",[&s.id]).unwrap(),1);
        }
        if matches!(
            case,
            RevisionFixture::BeforeRepair
                | RevisionFixture::DuringRepair
                | RevisionFixture::Supported
        ) {
            let repair = !matches!(case, RevisionFixture::Supported);
            let mut script = vec![tool("candidate", "write_draft", args)];
            if repair {
                let mut malformed = review.clone();
                malformed["assessments"][1]["unit_id_extra"] = json!(true);
                script.push(tool("malformed", "submit_grounding_review", malformed));
            }
            script.push(tool(
                if repair {
                    "repair-final"
                } else {
                    "support-final"
                },
                "submit_grounding_review",
                review,
            ));
            queue.lock().unwrap().extend(script);
            let expected = n + 2 + usize::from(matches!(case, RevisionFixture::DuringRepair));
            let blocked = fixture.chat(&select, false).await;
            assert!(blocked.to_string().contains("Skills changed"));
            for retry in [false, true] {
                if retry {
                    let still_blocked = fixture.chat(&[], false).await;
                    assert!(still_blocked.to_string().contains("Skills changed"));
                }
                let saved = rt.store.load::<Session>(&s.id).unwrap();
                assert_eq!(observed.lock().unwrap().len(), expected);
                assert_eq!(
                    saved.request_ledger.as_ref().unwrap().requests.len(),
                    expected
                );
                assert!(saved.draft_preview.is_none() && !w.path(target).unwrap().exists());
            }
            atomic_write(&w.path(guide).unwrap(), original_guide.as_bytes()).unwrap();
            let ready = fixture.chat(&[], true).await;
            assert_eq!(ready["task"]["id"], blocked["task"]["id"]);
            assert_eq!(ready["task"]["state"], "waiting_for_confirmation");
            assert_eq!(observed.lock().unwrap().len(), n + 2 + usize::from(repair));
            assert!(!w.path(target).unwrap().exists());
            assert!(queue.lock().unwrap().is_empty());
            server.abort();
            continue;
        }
        let preview = if limited {
            // A blank locator plus a wording-only rejection can request
            // correction, but never supplies evidence or a supported receipt.
            let mut first = args.clone();
            let (metadata, _) = workspace::parse_note(args["content"].as_str().unwrap()).unwrap();
            first["content"] = json!(
                note(
                    metadata,
                    &format!("# Course signup\n\n{decision}\nPhase two is scheduled.")
                )
                .unwrap()
            );
            let schedule = "01_Sources/Assets/schedule.txt";
            atomic_write(&w.path(schedule).unwrap(), b"Waitlist\n\nManual backfill").unwrap();
            first["citations"]
                .as_array_mut()
                .unwrap()
                .push(pin(schedule));
            let mut rejected = review.clone();
            rejected["decision"] = json!("revise_draft");
            rejected["checked_sources"]
                .as_array_mut()
                .unwrap()
                .push(json!(schedule));
            rejected["assessments"][1]["evidence"]
                .as_array_mut()
                .unwrap()
                .push(json!({"path":schedule,"line":2}));
            let mut extra = json!({"unit_id":3,"classification":"needs_clarification","rationale":"Unsupported schedule","evidence":[]});
            let mut finding = json!({"unit_id":3,"decision_impact":"wording","reason":"Remove unsupported phase two schedule."});
            if protocol == Protocol::Responses {
                extra["applies_decisions"] = Value::Null;
                for key in ["question", "suggestion", "deferred_until"] {
                    finding[key] = Value::Null;
                }
            }
            rejected["assessments"].as_array_mut().unwrap().push(extra);
            rejected["findings"] = json!([finding]);
            let mut malformed = review.clone();
            malformed["assessments"][1]["unit_id_extra"] = json!(true);
            queue.lock().unwrap().extend([
                tool("phase", "write_draft", first),
                tool("reject", "submit_grounding_review", rejected),
                tool("correct", "write_draft", args),
                tool("malformed", "submit_grounding_review", malformed),
                tool("repair", "submit_grounding_review", review),
            ]);
            let cap = |attempts: usize| {
                let mut profile = cfg.clone();
                profile.session_limits.max_total_tokens = Some((n + attempts) as u64 * 12);
                atomic_write(
                    &w.path(".pm-agent/config.toml").unwrap(),
                    toml::to_string(&profile).unwrap().as_bytes(),
                )
                .unwrap();
            };
            cap(2);
            let paused = fixture.chat(&select, false).await;
            assert_eq!(paused["status"], "limit_reached", "{paused}");
            assert_eq!(
                paused["task"]["readiness"]["state"], "revise_required",
                "{paused}"
            );
            let mut saved = rt.store.load::<Session>(&s.id).unwrap();
            assert_eq!(saved.draft_reviews.len(), 1);
            assert!(saved.pending.is_empty() && saved.draft_preview.is_none());
            assert!(
                serde_json::to_string(&saved.history)
                    .unwrap()
                    .contains("revision_required")
            );
            compact_fixture_exchange(
                &mut saved.history,
                &protocol,
                "budget-history",
                Some(json!({"content":"archive ".repeat(95000)})),
            );
            rt.store.save(&s.id, &saved).unwrap();
            // Fork the paused operation with a higher ceiling. Each changed
            // input must stop before consuming the queued corrected proposal.
            cap(6);
            for changed in ["90_Agent/Playbooks/04-BRD.md", schedule, asset] {
                let path = w.path(changed).unwrap();
                let original = std::fs::read(&path).unwrap();
                atomic_write(
                    &path,
                    &[original.as_slice(), b"\nChanged after review.\n"].concat(),
                )
                .unwrap();
                let blocked = fixture.chat(&[], false).await;
                assert_eq!(blocked["task"]["id"], paused["task"]["id"]);
                assert_eq!(observed.lock().unwrap().len(), n + 2, "{changed}");
                assert!(!w.path(target).unwrap().exists());
                atomic_write(&path, &original).unwrap();
                rt.store.save(&s.id, &saved).unwrap();
            }
            // Reopen at the same ceiling, then stop after the corrected
            // proposal, the repairable response and the supported receipt.
            for attempts in [2, 3, 4, 5] {
                cap(attempts);
                let stopped = fixture.chat(&[], false).await;
                assert_eq!(stopped["status"], "limit_reached", "{stopped}");
                assert_eq!(stopped["task"]["id"], paused["task"]["id"]);
                assert_eq!(stopped["continuation"], paused["continuation"]);
                let reopened = rt.store.load::<Session>(&s.id).unwrap();
                assert_eq!(
                    reopened.request_ledger.as_ref().unwrap().requests.len(),
                    n + attempts
                );
                assert_eq!(
                    reopened.draft_reviews.len(),
                    attempts.saturating_sub(2).max(1)
                );
                assert_eq!(
                    pm_agent::budget::summary(reopened.request_ledger.as_ref())
                        .complete_total_tokens,
                    Some((n + attempts) as u64 * 12)
                );
                if attempts == 5 {
                    assert_eq!(
                        reopened.draft_reviews.last().unwrap().outcome,
                        Some(pm_agent::grounding::ReviewOutcome::Supported)
                    );
                }
                assert_eq!(observed.lock().unwrap().len(), n + attempts);
                assert!(!w.path(target).unwrap().exists());
                assert!(reopened.draft_preview.is_none());
                if attempts > 2 {
                    assert!(reopened.context_checkpoint.is_some());
                }
            }
            cap(6);
            let ready = fixture.chat(&[], true).await;
            assert_eq!(ready["task"]["id"], paused["task"]["id"]);
            assert_eq!(observed.lock().unwrap().len(), n + 5);
            ready
        } else {
            fixture.reject_schedule(
                &protocol,
                &args,
                &review,
                "Phase two will decide whether to adopt automatic backfill.",
            );
            queue.lock().unwrap().extend([
                tool("correct", "write_draft", args),
                tool("check", "submit_grounding_review", review),
            ]);
            let ready = if interrupt {
                let stopped = fixture.chat(&select, false).await;
                assert_eq!(observed.lock().unwrap().len(), n + 2);
                assert_eq!(
                    rt.store.load::<Session>(&s.id).unwrap().draft_reviews.len(),
                    1
                );
                assert!(!w.path(target).unwrap().exists());
                atomic_write(&w.path(guide).unwrap(), original_guide.as_bytes()).unwrap();
                let resumed = fixture.chat(&[], true).await;
                assert_eq!(resumed["task"]["id"], stopped["task"]["id"]);
                resumed
            } else {
                fixture.chat(&select, true).await
            };
            fixture.assert_revision(n + 2);
            ready
        };
        {
            let requests = observed.lock().unwrap();
            let reviewer = requests[n + 1].to_string();
            assert!(
                reviewer.contains("published_with_decision_bodies")
                    && reviewer.contains(id)
                    && reviewer.contains(decision)
                    && reviewer.contains("Deferring timing or exceptions")
            );
            if !limited {
                assert!(reviewer.contains("whether to adopt automatic backfill"));
            }
            let corrected = requests[n + 2].to_string();
            assert!(
                corrected.contains("Last revision evidence")
                    && corrected.contains("Remove unsupported phase two schedule.")
            );
            assert_eq!(requests[n]["tools"], requests[n + 2]["tools"]);
            assert!(
                !requests[n + 1]
                    .to_string()
                    .contains("Current application task")
            );
            assert!(
                requests
                    .iter()
                    .all(|request| request.get("previous_response_id").is_none())
            );
        }
        assert_eq!(preview["task"]["state"], "waiting_for_confirmation");
        assert_eq!(w.read(target).ok(), before);
        let token = preview["pending"]["preview_id"].as_str().unwrap();
        if matches!(case, RevisionFixture::Confirmation) {
            let path = w.path(guide).unwrap();
            let change = || {
                atomic_write(
                    &path,
                    format!("{original_guide}\nChanged before publication.").as_bytes(),
                )
                .unwrap()
            };
            let restore = || atomic_write(&path, original_guide.as_bytes()).unwrap();
            let load = || rt.store.load::<Session>(&s.id).unwrap();
            let original = load();
            let calls = rt.store.calls(&s.id).unwrap().len();
            let check = || {
                let current = load();
                let preview_json = serde_json::to_value(&current.draft_preview).unwrap();
                assert_eq!(current.status, Status::WaitingDraftReview);
                assert_eq!(preview_json["id"], token);
                assert!(preview_json["confirmed_at"].is_null());
                assert_eq!(current.pending, original.pending);
                assert_eq!(
                    current.task_status(&w).unwrap().unwrap().id,
                    preview["task"]["id"]
                );
                assert_eq!(rt.store.calls(&s.id).unwrap().len(), calls);
                assert_eq!(observed.lock().unwrap().len(), n + 4);
                assert!(!w.path(target).unwrap().exists());
            };
            let configure = |requests, tokens| {
                let mut profile = cfg.clone();
                profile.session_limits.max_requests = requests;
                profile.session_limits.max_total_tokens = tokens;
                atomic_write(
                    &w.path(".pm-agent/config.toml").unwrap(),
                    toml::to_string(&profile).unwrap().as_bytes(),
                )
                .unwrap();
            };
            configure(None, Some(1));
            let blocked = fixture.chat(&["--apply-draft", token], false).await;
            assert!(blocked.to_string().contains("token limit"));
            check();
            configure(None, None);
            let resumed = fixture.chat(&[], true).await;
            assert_eq!(resumed["pending"]["preview_id"], token);
            check();
            fixture
                .chat(&["--apply-draft", "invalid-preview"], false)
                .await;
            check();
            change();
            fixture.chat(&["--apply-draft", token], false).await;
            check();
            restore();
            let reopened = fixture.chat(&[], true).await;
            assert_eq!(reopened["pending"]["preview_id"], token);
            check();
            // Change the input between the CLI's confirmation and dispatch.
            let chat = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
            // A legacy limit pause persisted a timestamp but no dispatch.
            let mut legacy = load();
            chat.confirm_draft(&mut legacy, token).unwrap();
            legacy.status = Status::LimitReached;
            rt.store.save(&s.id, &legacy).unwrap();
            let recovered = fixture.chat(&[], true).await;
            assert_eq!(recovered["pending"]["preview_id"], token);
            check();

            // A second runtime can also enforce a stricter limit between
            // confirmation and dispatch.
            let mut reduced = cfg.clone();
            reduced.session_limits.max_total_tokens = Some(1);
            let guarded = Runtime::open_chat(w.clone(), reduced).await.unwrap();
            let mut paused = load();
            chat.confirm_draft(&mut paused, token).unwrap();
            guarded
                .run(&mut paused, None, &events().0, &CancellationToken::new())
                .await
                .unwrap();
            check();

            let mut cancelled = load();
            chat.confirm_draft(&mut cancelled, token).unwrap();
            let cancel = CancellationToken::new();
            cancel.cancel();
            chat.run(&mut cancelled, None, &events().0, &cancel)
                .await
                .unwrap();
            check();
            for input in [guide, src] {
                let mut pending = load();
                chat.confirm_draft(&mut pending, token).unwrap();
                check();
                let file = w.path(input).unwrap();
                let original = std::fs::read(&file).unwrap();
                atomic_write(
                    &file,
                    &[original.as_slice(), b"\nChanged after confirmation.\n"].concat(),
                )
                .unwrap();
                chat.run(&mut pending, None, &events().0, &CancellationToken::new())
                    .await
                    .unwrap();
                check();
                atomic_write(&file, &original).unwrap();
                check();
            }
            // Legacy request-count limits are ignored for interactive Chat.
            configure(Some(0), None);
        }
        let saved = fixture.chat(&["--apply-draft", token], true).await;
        assert_eq!(saved["task"]["id"], preview["task"]["id"]);
        assert_eq!(saved["continuation"]["decision_draft"]["state"], "adopted");
        let bytes = w.read(target).unwrap();
        assert!(bytes.contains(decision) && !bytes.contains("Phase two"));
        assert_eq!(
            saved["continuation"]["saved_drafts"][0]["sha256"],
            hash(bytes.as_bytes())
        );
        assert_eq!(w.read(&q).unwrap(), published);
        assert_eq!(w.read(asset).unwrap(), answer);
        assert_eq!(login.as_ref().map(|path| w.read(path).unwrap()), open);
        assert_eq!(observed.lock().unwrap().len(), n + 4 + usize::from(limited));
        if matches!(
            case,
            RevisionFixture::Normal
                | RevisionFixture::NoHold
                | RevisionFixture::Retry
                | RevisionFixture::Successor { .. }
                | RevisionFixture::OtherTask
                | RevisionFixture::MissingReceipt
        ) {
            if matches!(
                case,
                RevisionFixture::OtherTask | RevisionFixture::MissingReceipt
            ) {
                assert!(preview["task"].get("parent_id").is_none());
            } else {
                assert_eq!(preview["task"]["parent_id"], parent["id"]);
                queue
                    .lock()
                    .unwrap()
                    .push_back(reply("Continue planning.", vec![]));
                let resume: &[&str] = if no_hold { &[] } else { &["--independent"] };
                let next = fixture.chat(resume, true).await;
                assert_eq!(next["task"]["id"], parent["id"]);
                assert_eq!(
                    next["task"]["workflow"]["next"], "delivery_plan",
                    "{}",
                    next["task"]
                );
                assert_eq!(next["task"]["artifacts"][0]["state"], "reflected");
                let bytes = if let RevisionFixture::Successor { keep } = case {
                    assert_eq!(workspace::parse_note(&bytes).unwrap().0["version"], 3);
                    let (mut proposal, mut check) = ordinary;
                    let (mut meta, body) =
                        workspace::parse_note(proposal["content"].as_str().unwrap()).unwrap();
                    meta["version"] = json!(4);
                    meta["title"] = json!("Course signup revision four");
                    proposal["expected_hash"] = pin(target)["sha256"].clone();
                    let replacement = format!("# Course signup\n\n{fact}");
                    proposal["content"] =
                        json!(note(meta, if keep { &body } else { &replacement }).unwrap());
                    if !keep {
                        check["assessments"][1]["evidence"] = json!([{"path":src,"line":1}]);
                        if protocol == Protocol::Responses {
                            check["assessments"][1]["applies_decisions"] = Value::Null;
                        } else {
                            check["assessments"][1]
                                .as_object_mut()
                                .unwrap()
                                .remove("applies_decisions");
                        }
                    }
                    queue.lock().unwrap().extend([
                        tool("ordinary", "write_draft", proposal),
                        tool("ordinary-review", "submit_grounding_review", check),
                        reply("Edited.", vec![]),
                    ]);
                    let edit = fixture.chat(&[], keep).await;
                    assert_eq!(edit["task"]["id"], parent["id"]);
                    let current = w.read(target).unwrap();
                    assert_eq!(workspace::parse_note(&current).unwrap().0["version"], 4);
                    assert_eq!(current.contains(decision), keep);
                    if !keep {
                        assert_eq!(edit["task"]["state"], "blocked");
                        assert_eq!(edit["task"]["workflow"]["verified"], json!([]));
                        assert!(
                            !w.path("09_Operations/PLAN-CLASS-SIGNUP.md")
                                .unwrap()
                                .exists()
                        );
                        server.abort();
                        continue;
                    }
                    assert_eq!(edit["task"]["artifacts"][0]["state"], "reflected");
                    current
                } else {
                    bytes
                };
                if retry && !successor {
                    assert_eq!(next["task"]["workflow"]["verified"], json!(["brd"]));
                    assert_eq!(workspace::parse_note(&bytes).unwrap().0["version"], 2);
                    let reopened = rt.store.load::<Session>(&s.id).unwrap();
                    let blocked = |session: &Session| {
                        let task = serde_json::to_value(session.task_status(&w).unwrap()).unwrap();
                        assert_eq!(task["state"], "blocked");
                        assert_eq!(task["workflow"]["verified"], json!([]));
                    };
                    let create = rt
                        .store
                        .calls(&s.id)
                        .unwrap()
                        .into_iter()
                        .find(|c| {
                            c.name == "write_draft"
                                && c.result
                                    .as_deref()
                                    .is_some_and(|v| v.contains("applied_preview"))
                        })
                        .unwrap();
                    let mut ambiguous = serde_json::to_value(&reopened).unwrap();
                    ambiguous["tool_executions"]["0"]["duplicate"] = json!(create.call_id);
                    blocked(&serde_json::from_value(ambiguous).unwrap());

                    // Strip confirmation from both copies so equality alone cannot reject it.
                    let raw = create.result.unwrap();
                    let mut result: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(result["sha256"], hash(before.as_ref().unwrap().as_bytes()));
                    // Workflow compares parsed receipts, unlike selection replay.
                    rt.store
                        .finish_call(&s.id, &create.call_id, "completed", &format!(" {raw}"))
                        .unwrap();
                    assert_eq!(
                        serde_json::to_value(reopened.task_status(&w).unwrap()).unwrap()["workflow"]
                            ["verified"],
                        json!(["brd"])
                    );
                    result["applied_preview"]["confirmed_at"] = Value::Null;
                    let mut damaged = reopened.clone();
                    let output = damaged
                        .history
                        .iter_mut()
                        .flat_map(|item| item.as_object_mut().unwrap().values_mut())
                        .find(|v| v.as_str() == Some(raw.as_str()))
                        .unwrap();
                    *output = json!(result.to_string());
                    rt.store
                        .finish_call(&s.id, &create.call_id, "completed", &result.to_string())
                        .unwrap();
                    blocked(&damaged);
                    rt.store
                        .finish_call(&s.id, &create.call_id, "completed", &raw)
                        .unwrap();
                }
                let plan = "09_Operations/PLAN-CLASS-SIGNUP.md";
                let candidate=note(json!({"type":"delivery_plan","id":"PLAN-CLASS-SIGNUP","doc_status":"draft","language":"en","version":1,"title":"Course signup","advisory_only":true,"parents":[target]}),&format!("# Course signup\n\n{fact}")).unwrap();
                let args = json!({"path":plan,"expected_hash":null,"content":candidate,"citations":[pin(src),pin(target),pin(&q)]});
                let mut check = json!({"decision":"supported","checked_sources":[src,target,q,asset,"01_Sources/Evidence/EVD-REG.md","02_Domain/test/CONTEXT.md"],"assessments":assessment_values(&candidate,src,fact),"findings":[],"question":"","body":""});
                if protocol == Protocol::Responses {
                    check["decision_impact"] = Value::Null;
                    for unit in check["assessments"].as_array_mut().unwrap() {
                        unit["applies_decisions"] = Value::Null;
                    }
                }
                queue.lock().unwrap().extend([
                    tool("plan", "write_draft", args),
                    tool("plan-check", "submit_grounding_review", check),
                    reply("Saved.", vec![]),
                ]);
                let result = fixture.chat(resume, true).await;
                assert!(w.path(plan).unwrap().is_file(), "{result}");
                assert_eq!(result["task"]["id"], parent["id"]);
                assert_eq!(
                    result["task"]["artifacts"][1]["sha256"],
                    pin(plan)["sha256"]
                );
                assert_eq!(
                    result["task"]["workflow"]["verified"],
                    json!(["brd", "delivery_plan"])
                );
                if successor {
                    // Same bytes and packet, but no review of the later local execution.
                    let last = rt
                        .store
                        .calls(&s.id)
                        .unwrap()
                        .into_iter()
                        .rfind(|c| {
                            c.name == "write_draft"
                                && serde_json::from_str::<Value>(&c.arguments).unwrap()["path"]
                                    == target
                        })
                        .unwrap();
                    rt.store
                        .begin_call(&s.id, "unreviewed", "write_draft", &last.arguments)
                        .unwrap();
                    rt.store
                        .finish_call(
                            &s.id,
                            "unreviewed",
                            "completed",
                            last.result.as_deref().unwrap(),
                        )
                        .unwrap();
                    let reopened = rt.store.load::<Session>(&s.id).unwrap();
                    let receipts =
                        serde_json::to_value(reopened.clarification_receipts(&w).unwrap()).unwrap();
                    assert_eq!(receipts[0]["adoption"][0]["state"], "pending");
                    assert_eq!(
                        serde_json::to_value(reopened.task_status(&w).unwrap()).unwrap()["state"],
                        "blocked"
                    );
                }
                assert_eq!(w.read(target).unwrap(), bytes);
            }
        }
        server.abort();
    }
}

#[tokio::test]
async fn decision_draft_greenfield_revise() {
    check_greenfield_context(
        "07_Decisions/Intake/Login.md",
        Some("01_Sources/Assets/G3.md"),
        Greenfield::Selected,
    )
    .await;
}

#[tokio::test]
async fn decision_draft_custom_brd_stays_visible_when_missing() {
    check_greenfield_context(
        "07_Decisions/Intake/Login.md",
        Some("01_Sources/Assets/G3.md"),
        Greenfield::CustomPath,
    )
    .await;
}

#[tokio::test]
async fn decision_draft_greenfield_implicit_version() {
    check_greenfield_context(
        "07_Decisions/Intake/Login.md",
        Some("01_Sources/Assets/G3.md"),
        Greenfield::ChatBaseline,
    )
    .await;
}

#[tokio::test]
async fn decision_draft_greenfield_inherited_version() {
    check_greenfield_context(
        "07_Decisions/Intake/Login.md",
        Some("01_Sources/Assets/G3.md"),
        Greenfield::ChatEdit,
    )
    .await;
}

#[tokio::test]
async fn decision_draft_greenfield_edit_before_question() {
    check_greenfield_context(
        "07_Decisions/Intake/Login.md",
        Some("01_Sources/Assets/G3.md"),
        Greenfield::OperatorEdit,
    )
    .await;
}

async fn decision_dependencies(w: &Workspace, args: &mut Value, review: &mut Value) {
    let src = args["citations"][0]["path"].as_str().unwrap();
    let evd = "01_Sources/Evidence/EVD-REG.md";
    if !w.path(evd).unwrap().exists() {
        fixture_evidence(w, src, &w.read(src).unwrap()).await;
    }
    let glossary = "02_Domain/test/CONTEXT.md";
    std::fs::create_dir_all(w.path(glossary).unwrap().parent().unwrap()).unwrap();
    atomic_write(&w.path(glossary).unwrap(),note(json!({"id":"LANG-test","type":"glossary","context":"test","title":"Test glossary","language":"en","version":1,"doc_status":"draft"}),"# Test glossary").unwrap().as_bytes()).unwrap();
    link_decision_dependencies(w, args, review);
}

fn link_decision_dependencies(w: &Workspace, args: &mut Value, review: &mut Value) {
    let evd = "01_Sources/Evidence/EVD-REG.md";
    let glossary = "02_Domain/test/CONTEXT.md";
    let (mut m, body) = workspace::parse_note(args["content"].as_str().unwrap()).unwrap();
    m["contexts"] = json!(["test"]);
    m["evidence"] = json!(["EVD-REG"]);
    args["content"] = json!(note(m, &body).unwrap());
    for path in [evd, glossary] {
        args["citations"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":path,"sha256":hash(w.read(path).unwrap().as_bytes())}));
        review["checked_sources"]
            .as_array_mut()
            .unwrap()
            .push(json!(path));
    }
}

struct DecisionFixture<'a> {
    w: &'a Workspace,
    session: &'a str,
    q: &'a str,
    queue: &'a Queue,
    observed: &'a Requests,
}

impl DecisionFixture<'_> {
    async fn chat(&self, args: &[&str], ok: bool) -> Value {
        let o = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&self.w.root)
            .args(["chat", "--session", self.session, "--json"])
            .args(args)
            .output()
            .await
            .unwrap();
        let lines = String::from_utf8(o.stdout).unwrap();
        assert_eq!(
            o.status.success(),
            ok,
            "{lines} {}",
            String::from_utf8_lossy(&o.stderr)
        );
        serde_json::from_str(lines.lines().last().unwrap()).unwrap()
    }

    // Restore the last session snapshot before a crash. Keep the independently
    // persisted ledger and the actual target on disk at the interruption point.
    async fn restart_discard(
        &self,
        store: &store::Store,
        mut snapshot: Session,
        unknown: bool,
    ) -> Session {
        let requests = self.observed.lock().unwrap().len();
        let call = snapshot.pending[0].clone();
        let count = store.calls(self.session).unwrap().len();
        snapshot.status = Status::Running;
        store.save(self.session, &snapshot).unwrap();
        let stopped = self.chat(&[], false).await;
        assert!(
            stopped.to_string().contains("Discard pending work"),
            "{stopped}"
        );
        {
            let _writer = workspace::WorkspaceLock::acquire(self.w).unwrap();
            let busy = self.chat(&["--discard-pending"], false).await;
            assert!(
                busy.to_string().contains("Close other PM Agent processes"),
                "{busy}"
            );
            assert_eq!(
                store.load::<Session>(self.session).unwrap().status,
                Status::Running
            );
        }
        let discard = self.chat(&["--discard-pending"], !unknown).await;
        if unknown {
            assert_eq!(discard["status"], "needs_reconciliation", "{discard}");
            assert_eq!(discard["task"]["state"], "recoverable");
            let observation = "Checked disk, no new draft.";
            let end = self.chat(&["--reconcile", observation], true).await;
            assert_eq!(end["status"], "cancelled");
            let ledger = store.calls(self.session).unwrap();
            let entry = ledger
                .iter()
                .find(|e| e.call_id == call.local_id())
                .unwrap();
            assert_eq!(entry.status, "reconciled");
            assert!(entry.result.as_ref().unwrap().contains(observation));
        } else {
            assert_eq!(discard["status"], "cancelled");
        }
        let closed: Session = store.load(self.session).unwrap();
        assert!(closed.pending.is_empty() && closed.draft_preview.is_none());
        assert_eq!(closed.history.len(), snapshot.history.len() + 1);
        assert_eq!(store.calls(self.session).unwrap().len(), count);
        assert_eq!(self.observed.lock().unwrap().len(), requests);
        closed
    }

    async fn retry_unchanged(&self, protocol: &Protocol, proposal: &Value, stopped: &Value) {
        // The operator continues in a new CLI process. An unrelated
        // edit cannot settle a decision or change the review packet.
        let unrelated = self.w.path("01_Sources/Assets/unrelated.md").unwrap();
        atomic_write(&unrelated, b"Unrelated work").unwrap();
        atomic_write(
            &self.w.path(".agents/skills/spare/SKILL.md").unwrap(),
            b"---\nname: spare\ndescription: An unrelated method\n---\nSPARE_METHOD",
        )
        .unwrap();
        let count = self.observed.lock().unwrap().len();
        self.queue.lock().unwrap().push_back(fixture_reply(
            protocol,
            "",
            vec![call(0, "repeat", "write_draft", proposal.clone())],
        ));
        let repeated = self.chat(&[], true).await;
        assert_eq!(repeated["task"], stopped["task"]);
        assert_eq!(repeated["turn_result"], "paused");
        assert_eq!(repeated["continuation"], stopped["continuation"]);
        assert_eq!(
            repeated["clarification_receipts"],
            stopped["clarification_receipts"]
        );
        let requests = self.observed.lock().unwrap();
        assert_eq!(requests.len(), count + 1);
        assert!(requests[count]["tools"].to_string().contains("write_draft"));
    }

    async fn prepare_in_separate_chat(&self, protocol: &Protocol, source: &str) {
        let w = self.w;
        let facts = w.read(source).unwrap();
        let glossary = "02_Domain/test/CONTEXT.md";
        let content = note(
            json!({"id":"LANG-test","type":"glossary","context":"test","title":"Test glossary","language":w.language().unwrap(),"doc_status":"draft"}),
            &format!("# Test glossary\n\n{facts}"),
        ).unwrap();
        let pin = json!({"path":source,"sha256":hash(facts.as_bytes())});
        let evidence = json!({"command":"evidence","args":["--id","EVD-REG","--source","SRC-REG","--locator","line 1","--claim",facts]});
        let draft =
            json!({"path":glossary,"expected_hash":null,"content":content,"citations":[pin]});
        let review = json!({"decision":"supported","decision_impact":null,"checked_sources":[source],"assessments":assessment_values(&content,source,&facts),"findings":[],"question":"","body":""});
        let reply = |id, name, args| fixture_reply(protocol, "", vec![call(0, id, name, args)]);
        self.queue.lock().unwrap().extend([
            reply("capture", "pm", evidence),
            reply("terms", "write_draft", draft),
            reply("verify", "submit_grounding_review", review),
            fixture_reply(protocol, "Prepared.", vec![]),
        ]);
        let scope = "$pm-agent-tools $pm-language Use SRC-REG line 1 to capture EVD-REG and draft only 02_Domain/test/CONTEXT.md. Do not change any BRD or Question.";
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(["chat", "--json", scope])
            .output()
            .await
            .unwrap();
        let events = chat_json_output(output, 0, "completed");
        let end = events.last().unwrap();
        {
            let observed = self.observed.lock().unwrap();
            let last = observed.last().unwrap();
            let instructions = last["instructions"]
                .as_str()
                .or_else(|| last["messages"][0]["content"].as_str())
                .unwrap();
            assert!(instructions.contains(&w.read("90_Agent/Playbooks/03-Language.md").unwrap()));
            assert!(!instructions.contains("Operator-selected draft operation"));
        }
        assert_ne!(end["session_id"], self.session);
        assert_eq!(end["task"]["kind"], "chat");
        assert_eq!(end["task"]["objective"], scope);
        assert_eq!(
            end["continuation"]["saved_drafts"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(end["continuation"].get("decision_draft").is_none());
        assert_eq!(
            end["continuation"]["saved_drafts"][0]["path"], glossary,
            "{events:?}"
        );
        let bytes = w.read(glossary).unwrap();
        assert_eq!(workspace::parse_note(&bytes).unwrap().0["version"], 1);
        assert_eq!(
            end["continuation"]["saved_drafts"][0]["sha256"],
            hash(bytes.as_bytes())
        );
        assert!(
            w.read("01_Sources/Evidence/EVD-REG.md")
                .unwrap()
                .contains(&facts)
        );
        assert_eq!(
            workspace::parse_note(&w.read(glossary).unwrap()).unwrap().0["doc_status"],
            "draft"
        );
    }

    fn reject_later_phase(&self, protocol: &Protocol, args: &Value, review: &Value) {
        self.reject_schedule(protocol, args, review, "Phase two is scheduled.");
    }

    async fn interleaved_decision(
        &self,
        protocol: &Protocol,
        proposal: &Value,
        review: &Value,
        stopped: &Value,
    ) {
        let target = proposal["path"].as_str().unwrap();
        let before = self.w.read(target).ok();
        let q = self.w.read(self.q).unwrap();
        let meta = workspace::parse_note(&q).unwrap().0;
        let asset = meta["answer_path"].as_str().unwrap();
        let published = self.w.read(asset).unwrap();
        let count = self.observed.lock().unwrap().len();
        let revision = self.reject_schedule(
            protocol,
            proposal,
            review,
            "Phase two is scheduled for May.",
        );
        self.queue.lock().unwrap().push_back(fixture_reply(
            protocol,
            "",
            vec![call(0, "proposal", "write_draft", proposal.clone())],
        ));
        let repeated = self.chat(&[], true).await;
        assert_eq!(self.observed.lock().unwrap().len(), count + 3);
        assert_eq!(repeated["task"], stopped["task"]);
        assert_eq!(repeated["continuation"], stopped["continuation"]);
        assert_eq!(
            repeated["clarification_receipts"],
            stopped["clarification_receipts"]
        );
        assert_eq!(repeated["turn_result"], "paused");
        assert_eq!(self.w.read(target).ok(), before);
        assert_eq!(self.w.read(self.q).unwrap(), q);
        assert_eq!(self.w.read(asset).unwrap(), published);
        // Compact past both reviews, then retry B and A in separate processes.
        // Neither cache hit spends a correction or creates a preview.
        let store = store::Store::open(&self.w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut saved = store.load::<Session>(self.session).unwrap();
        let boundary = saved.history.len();
        compact_fixture_exchange(
            &mut saved.history,
            protocol,
            "after-reviews",
            Some(json!({"content":"archive ".repeat(95000)})),
        );
        store.save(self.session, &saved).unwrap();
        self.queue.lock().unwrap().push_back(fixture_reply(
            protocol,
            "",
            vec![call(0, "phase", "write_draft", revision)],
        ));
        let blocked = self.chat(&[], true).await;
        assert_eq!(blocked["task"]["readiness"]["state"], "no_progress");
        assert_eq!(blocked["continuation"], stopped["continuation"]);
        assert_eq!(self.observed.lock().unwrap().len(), count + 4);
        let checkpoint = store
            .load::<Session>(self.session)
            .unwrap()
            .context_checkpoint
            .unwrap();
        assert!(
            serde_json::to_value(checkpoint).unwrap()["archived_items"]
                .as_u64()
                .unwrap()
                >= boundary as u64
        );
        self.retry_unchanged(protocol, proposal, stopped).await;
    }

    fn reject_schedule(
        &self,
        protocol: &Protocol,
        args: &Value,
        review: &Value,
        claim: &str,
    ) -> Value {
        let mut proposal = args.clone();
        let (meta, body) = workspace::parse_note(args["content"].as_str().unwrap()).unwrap();
        proposal["content"] = json!(
            note(
                meta,
                &format!("{}\n\n{claim}", body.lines().next().unwrap())
            )
            .unwrap()
        );
        let mut rejected = review.clone();
        rejected["decision"] = json!("revise_draft");
        rejected["assessments"][1] = json!({"unit_id":2,"classification":"needs_clarification","rationale":"No approved schedule.","evidence":[],"applies_decisions":null});
        rejected["findings"] = json!([{"unit_id":2,"reason":"Remove unsupported phase two schedule.","decision_impact":"wording","question":null,"suggestion":null,"deferred_until":null}]);
        if *protocol == Protocol::ChatCompletions {
            rejected["assessments"][1]
                .as_object_mut()
                .unwrap()
                .remove("applies_decisions");
            rejected["findings"][0]
                .as_object_mut()
                .unwrap()
                .retain(|_, v| !v.is_null());
        }
        self.queue.lock().unwrap().extend([
            fixture_reply(
                protocol,
                "",
                vec![call(0, "phase", "write_draft", proposal.clone())],
            ),
            fixture_reply(
                protocol,
                "",
                vec![call(0, "reject", "submit_grounding_review", rejected)],
            ),
        ]);
        proposal
    }

    fn assert_revision(&self, n: usize) {
        let requests = self.observed.lock().unwrap();
        assert_eq!(requests.len(), n + 2);
        assert_eq!(requests[n - 2]["tools"], requests[n]["tools"]);
        assert_eq!(requests[n]["tools"].as_array().unwrap().len(), 6);
        assert_eq!(requests[n - 1]["tools"].as_array().unwrap().len(), 1);
        let wire = requests[n].to_string();
        assert!(
            wire.contains("revision_required")
                && wire.contains("Remove unsupported phase two schedule.")
        );
    }

    async fn confirm_once(
        &self,
        protocol: Protocol,
        mut args: Value,
        mut review: Value,
        state: &str,
    ) {
        let target = args["path"].as_str().unwrap().to_string();
        let path = target.as_str();
        let before = self.w.read(path).ok();
        let action = if before.is_some() { "revise" } else { "create" };
        let q = workspace::parse_note(&self.w.read(self.q).unwrap())
            .unwrap()
            .0;
        let select = ["--decision-draft", action, q["id"].as_str().unwrap(), path];
        if before.is_none() {
            register_fixture_source(self.w, args["citations"][0]["path"].as_str().unwrap());
        }
        let mut incomplete = args.clone();
        let (mut meta, body) = workspace::parse_note(args["content"].as_str().unwrap()).unwrap();
        meta["contexts"] = json!(["missing"]);
        meta["evidence"] = json!([]);
        incomplete["content"] = json!(note(meta, &body).unwrap());
        let store = store::Store::open(&self.w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut saved = store.load::<Session>(self.session).unwrap();
        compact_fixture_exchange(
            &mut saved.history,
            &protocol,
            "old-guidance",
            Some(json!({"content":"old ".repeat(180_000)})),
        );
        store.save(self.session, &saved).unwrap();
        let count = self.observed.lock().unwrap().len();
        for id in ["read", "repeat"] {
            self.queue.lock().unwrap().push_back(fixture_reply(
                &protocol,
                "",
                vec![call(0, id, "read_document", json!({"path":self.q}))],
            ));
        }
        // A first selection can also fail before dispatch. Exercise it
        // before the repeated-read pause using a separate mandatory guide.
        let guide = self.w.path("90_Agent/Language-Policy.md").unwrap();
        let policy = std::fs::read(&guide).unwrap();
        std::fs::remove_file(&guide).unwrap();
        let initial = self.chat(&select, false).await;
        assert_eq!(self.observed.lock().unwrap().len(), count);
        assert_eq!(initial["task"]["kind"], "decision_draft");
        atomic_write(&guide, &policy).unwrap();
        let stalled = self.chat(&[], true).await;
        assert_eq!(initial["task"]["id"], stalled["task"]["id"]);

        assert_eq!(self.observed.lock().unwrap().len(), count + 2);
        assert_eq!(stalled["turn_result"], "paused");
        assert_eq!(stalled["task"]["readiness"]["state"], "no_progress");
        // Each Continue is a new CLI process. A preflight failure must leave
        // the original selection resumable without issuing a provider request.
        let pins = &stalled["continuation"]["decision_draft"]["selection"];
        let method = self.w.path("90_Agent/Playbooks/04-BRD.md").unwrap();
        let contents = std::fs::read(&method).unwrap();
        std::fs::remove_file(&method).unwrap();
        let failed = self.chat(&[], false).await;
        assert_eq!(self.observed.lock().unwrap().len(), count + 2);
        assert_eq!(failed["turn_result"], "error");
        assert_eq!(failed["task"]["state"], "recoverable");
        assert_eq!(failed["task"]["readiness"], stalled["task"]["readiness"]);
        let reopened = store.load::<Session>(self.session).unwrap();
        assert_eq!(
            reopened.task_status(self.w).unwrap().unwrap().id,
            stalled["task"]["id"]
        );
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["task"]["id"], stalled["task"]["id"]);
        assert_eq!(failed["continuation"]["decision_draft"]["selection"], *pins);
        atomic_write(&method, &contents).unwrap();

        let answer = self.w.path(pins["answer_path"].as_str().unwrap()).unwrap();
        let original = std::fs::read(&answer).unwrap();
        let question = self.w.path(self.q).unwrap();
        let question_bytes = std::fs::read(&question).unwrap();
        let mut sensitive = vec![question.clone(), answer.clone()];
        if before.is_some() {
            sensitive.push(self.w.path(path).unwrap());
        }
        for file in sensitive {
            let bytes = std::fs::read(&file).unwrap();
            let mut changed = bytes.clone();
            changed.extend_from_slice(b"\nChanged outside Chat.\n");
            atomic_write(&file, &changed).unwrap();
            let stale = self.chat(&[], false).await;
            assert_eq!(self.observed.lock().unwrap().len(), count + 2);
            assert_eq!(stale["task"]["id"], stalled["task"]["id"]);
            assert_eq!(stale["task"]["readiness"]["state"], "stale");
            assert_eq!(stale["continuation"]["decision_draft"]["selection"], *pins);
            atomic_write(&file, &bytes).unwrap();
        }
        self.queue.lock().unwrap().push_back(fixture_reply(
            &protocol,
            "",
            vec![call(0, "incomplete", "write_draft", incomplete)],
        ));
        let paused = self.chat(&[], true).await;
        {
            let requests = self.observed.lock().unwrap();
            assert_eq!(requests.len(), count + 3);
            assert_eq!(requests[count + 2]["tools"], requests[count]["tools"]);
            assert_eq!(requests[count + 2]["tools"].as_array().unwrap().len(), 6);
        }
        assert_eq!(paused["continuation"]["decision_draft"]["selection"], *pins);
        assert_eq!(self.w.read(path).ok(), before);
        assert_eq!(std::fs::read(&answer).unwrap(), original);
        assert_eq!(std::fs::read(&question).unwrap(), question_bytes);
        assert_eq!(stalled["task"]["id"], paused["task"]["id"]);

        assert!(
            store
                .load::<Session>(self.session)
                .unwrap()
                .context_checkpoint
                .is_some()
        );
        assert_eq!(
            paused["task"]["readiness"]["state"], "needs_preparation",
            "{paused}"
        );
        assert_eq!(paused["task"]["state"], "blocked");
        assert_eq!(
            paused["task"]["readiness"]["gaps"],
            json!(["context missing", "evidence (EVD)"])
        );
        assert_eq!(paused["continuation"]["saved_drafts"], json!([]));
        if before.is_none() {
            // No candidate and no active prerequisites. A text answer cannot
            // complete the task or prove that another record is relevant.
            self.queue
                .lock()
                .unwrap()
                .push_back(fixture_reply(&protocol, "No draft yet.", vec![]));
            let empty = self.chat(&[], true).await;
            assert_eq!(empty["task"]["id"], paused["task"]["id"]);
            assert_eq!(
                empty["task"]["readiness"]["gaps"],
                json!(["no active glossary", "no active EVD"])
            );
            assert_eq!(empty["turn_result"], "paused");
        }
        if before.is_none() {
            self.prepare_in_separate_chat(
                &protocol,
                args["citations"][0]["path"].as_str().unwrap(),
            )
            .await;
            link_decision_dependencies(self.w, &mut args, &mut review);
        } else {
            decision_dependencies(self.w, &mut args, &mut review).await;
        }
        if before.is_none() {
            let unrelated = "04_Requirements/BRD-UNRELATED.md";
            let gap=note(json!({"id":"BRD-UNRELATED","type":"brd","title":"Separate work","language":"en","version":1,"contexts":["absent"],"doc_status":"draft"}),"# Separate work").unwrap();
            atomic_write(&self.w.path(unrelated).unwrap(), gap.as_bytes()).unwrap();
            let mut stale = args.clone();
            stale["citations"][0]["sha256"] = json!("0".repeat(64));
            self.queue.lock().unwrap().push_back(fixture_reply(
                &protocol,
                "",
                vec![call(0, "stale", "write_draft", stale)],
            ));
            let unsupported = self.chat(&[], true).await;
            assert_eq!(
                unsupported["task"]["readiness"]["state"], "unsupported",
                "{unsupported}"
            );
            assert_eq!(unsupported["task"]["id"], paused["task"]["id"]);

            // First propose an extra unsupported reprint rule. The later
            // candidate omits it and goes through a fresh review.
            let mut proposal = args.clone();
            let (meta, _) = workspace::parse_note(args["content"].as_str().unwrap()).unwrap();
            proposal["content"] = json!(
                note(
                    meta,
                    "# Receipt printing\n\nA manager must authorize all reprints."
                )
                .unwrap()
            );
            let mut conflict = review.clone();
            conflict["decision"] = json!("needs_clarification");
            conflict["decision_impact"] = json!("decision");
            conflict["question"] = json!("Who authorizes reprints?");
            conflict["body"] = json!("This changes permission to reprint.");
            conflict["assessments"][1] = json!({"unit_id":2,"classification":"needs_clarification","rationale":"Unspecified permission.","evidence":[],"applies_decisions":null});
            conflict["findings"] = json!([{"unit_id":2,"reason":"No permission rule.","decision_impact":null,"question":null,"suggestion":null,"deferred_until":null}]);
            let count = self.observed.lock().unwrap().len();
            self.queue.lock().unwrap().extend([
                fixture_reply(
                    &protocol,
                    "",
                    vec![call(0, "proposal", "write_draft", proposal.clone())],
                ),
                fixture_reply(
                    &protocol,
                    "",
                    vec![call(0, "review", "submit_grounding_review", conflict)],
                ),
            ]);
            let stopped = self.chat(&[], true).await;
            assert_eq!(
                stopped["task"]["readiness"]["state"], "needs_decision",
                "{stopped}"
            );
            assert_eq!(
                stopped["task"]["readiness"]["question"],
                "Who authorizes reprints?"
            );
            assert_eq!(self.observed.lock().unwrap().len(), count + 2);
            self.retry_unchanged(&protocol, &proposal, &stopped).await;

            // Keep the old pins and change the original on disk. Current
            // evidence checks must run even on a previously reviewed call.
            let src = self
                .w
                .path(proposal["citations"][0]["path"].as_str().unwrap())
                .unwrap();
            let old = std::fs::read(&src).unwrap();
            atomic_write(&src, b"Changed original").unwrap();
            self.queue.lock().unwrap().push_back(fixture_reply(
                &protocol,
                "",
                vec![call(0, "stale-retry", "write_draft", proposal.clone())],
            ));
            let stale = self.chat(&[], true).await;
            assert_eq!(
                stale["task"]["readiness"]["state"], "unsupported",
                "{stale}"
            );
            assert_eq!(self.observed.lock().unwrap().len(), count + 4);
            atomic_write(&src, &old).unwrap();
            self.interleaved_decision(&protocol, &proposal, &review, &stopped)
                .await;
        }
        assert_eq!(self.w.read(path).ok(), before);
        let refusal = match protocol {
            Protocol::ChatCompletions => format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"delta":{"refusal":"Declined."},"finish_reason":"stop"}]})
            ),
            Protocol::Responses => response_items(
                json!([{"type":"message","role":"assistant","content":[{"type":"refusal","refusal":"Declined."}]}]),
            ),
        };
        for (reply, kind) in [
            (fixture_reply(&protocol, "   ", vec![]), "empty"),
            (refusal, "refused"),
            ("data: {}\n\n".to_string(), "error"),
        ] {
            let n = self.observed.lock().unwrap().len();
            self.queue.lock().unwrap().push_back(reply);
            let failed = self.chat(&[], false).await;
            assert_eq!(failed["turn_result"], kind);
            assert_eq!(failed["task"]["id"], paused["task"]["id"]);
            assert_eq!(failed["continuation"]["decision_draft"]["selection"], *pins);
            assert_eq!(self.observed.lock().unwrap().len(), n + 1);
        }
        self.reject_later_phase(&protocol, &args, &review);
        let n = self.observed.lock().unwrap().len() + 2;
        self.queue.lock().unwrap().extend([
            fixture_reply(
                &protocol,
                "",
                vec![call(0, "write", "write_draft", args.clone())],
            ),
            fixture_reply(
                &protocol,
                "",
                vec![call(0, "review", "submit_grounding_review", review)],
            ),
        ]);
        let preview = self.chat(&[], true).await;
        self.assert_revision(n);
        assert_eq!(preview["task"]["id"], paused["task"]["id"]);
        assert_eq!(
            preview["task"]["readiness"]["state"], "draft_dependencies_checked",
            "{preview}"
        );
        assert_eq!(self.w.read(path).ok(), before);
        let pins = &preview["continuation"]["decision_draft"]["selection"];
        assert_eq!(pins, &paused["continuation"]["decision_draft"]["selection"]);
        assert_eq!(pins["expected_hash"], args["expected_hash"]);
        assert_eq!(pins["action"], action);
        {
            let requests = self.observed.lock().unwrap();
            let author = &requests[n];
            let system = if protocol == Protocol::Responses {
                &author["instructions"]
            } else {
                &author["messages"][0]["content"]
            };
            let system = system.as_str().unwrap();
            let selection: Value = serde_json::from_str(
                system
                    .split_once("Selection data: ")
                    .unwrap()
                    .1
                    .lines()
                    .next()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(selection, *pins);
            let section = pins["section"].as_str().unwrap();
            let published = self.w.read(pins["answer_path"].as_str().unwrap()).unwrap();
            let body = published
                .split_once(&format!("<!-- decision:{section} -->\n"))
                .unwrap()
                .1
                .split_once(&format!("\n<!-- end:{section} -->"))
                .unwrap()
                .0;
            assert!(system.contains(&json!(body).to_string()));
            assert!(system.contains("Previous pause"));
            assert!(!system.contains("capacity_observation"));
            assert!(system.contains(&self.w.read("90_Agent/Playbooks/04-BRD.md").unwrap()));
            assert!(!system.contains(&self.w.read("90_Agent/Playbooks/03-Language.md").unwrap()));
            let reviewer = &requests[n + 1];
            let policy = reviewer["instructions"]
                .as_str()
                .or_else(|| reviewer["messages"][0]["content"].as_str())
                .unwrap();
            assert!(!policy.contains("Project Skill catalog"));
            assert_eq!(reviewer["tools"].as_array().unwrap().len(), 1);
            assert!(system.contains("Operator-selected draft operation"));
            assert!(
                system.contains("query_documents_v2")
                    && system.contains("Applicability requires a candidate")
            );
            let mut tools = author["tools"]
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
            tools.sort();
            assert_eq!(
                tools,
                [
                    "list_source_files",
                    "query_context",
                    "query_documents_v2",
                    "read_document",
                    "system_context",
                    "write_draft"
                ]
            );
            if let Some(hash) = args["expected_hash"].as_str() {
                assert!(system.contains(hash));
            }
            assert!(
                requests[n + 1]["tools"]
                    .to_string()
                    .contains("submit_grounding_review")
            );
        }
        let reopened = self.chat(&[], true).await;
        assert_eq!(
            reopened["continuation"]["decision_draft"]["selection"],
            *pins
        );
        let token = preview["pending"]["preview_id"].as_str().unwrap();
        let source = args["citations"][0]["path"].as_str().unwrap();
        let original = self.w.read(source).unwrap();
        atomic_write(&self.w.path(source).unwrap(), b"Changed source").unwrap();
        self.chat(&["--apply-draft", token], false).await;
        assert_eq!(self.w.read(path).ok(), before);
        atomic_write(&self.w.path(source).unwrap(), original.as_bytes()).unwrap();
        let end = self.chat(&["--apply-draft", token], true).await;
        assert_eq!(
            end["continuation"]["decision_draft"]["state"], state,
            "{end}"
        );
        assert_eq!(
            end["continuation"]["saved_drafts"][0]["sha256"],
            hash(self.w.read(path).unwrap().as_bytes())
        );
        assert_eq!(self.observed.lock().unwrap().len(), n + 2);
    }

    async fn attempt(&self, mut args: Value, mut review: Value, applied: bool) {
        decision_dependencies(self.w, &mut args, &mut review).await;
        let w = self.w;
        let target = args["path"].as_str().unwrap();
        let before = w.read(target).ok();
        let question = w.read(self.q).unwrap();
        let meta = workspace::parse_note(&question).unwrap().0;
        let asset = meta["answer_path"].as_str().unwrap();
        let published = w.read(asset).unwrap();
        let action = if before.is_some() { "revise" } else { "create" };
        let select = [
            "--decision-draft",
            action,
            meta["id"].as_str().unwrap(),
            target,
        ];
        let goal = |verb: &str| {
            let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
            cmd.arg("--vault").arg(&w.root).args([
                "goal",
                verb,
                "--session",
                self.session,
                "--json",
            ]);
            cmd
        };
        let set = goal("set")
            .args([
                "--objective",
                "Separate goal",
                "--draft",
                "04_Requirements/BRD-OTHER.md",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            set.status.success(),
            "{}",
            String::from_utf8_lossy(&set.stderr)
        );
        let rejected = self.chat(&select, false).await;
        assert!(rejected.to_string().contains("active Goal"));
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let options = store
            .load::<Session>(self.session)
            .unwrap()
            .draft_options(w)
            .unwrap();
        assert!(options.available.is_empty());
        assert!(
            options
                .blocked
                .iter()
                .any(|reason| reason.contains("active Goal"))
        );
        let retained = goal("status").output().await.unwrap();
        assert_eq!(retained.stdout, set.stdout);
        assert!(goal("clear").output().await.unwrap().status.success());
        self.queue
            .lock()
            .unwrap()
            .push_back(chat("I already saved it.", vec![]));
        let status = self.chat(&select, true).await;
        assert_eq!(status["continuation"]["decision_draft"]["state"], "pending");
        assert_eq!(status["turn_result"], "paused");
        assert_eq!(status["task"]["readiness"]["state"], "no_progress");
        assert_eq!(status["continuation"]["saved_drafts"], json!([]));
        self.queue
            .lock()
            .unwrap()
            .push_back(chat("Summary only.", vec![]));
        let unrelated = self.chat(&["Summarize the inventory only."], true).await;
        assert!(unrelated["continuation"].get("decision_draft").is_none());
        assert_eq!(
            unrelated["task"]["objective"],
            "Summarize the inventory only."
        );
        assert_ne!(status["task"]["id"], unrelated["task"]["id"]);
        assert_eq!(unrelated["task"]["artifacts"], json!([]));
        {
            let req = self.observed.lock().unwrap();
            let last = req.last().unwrap();
            assert!(
                !last["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("Operator-selected draft operation")
            );
            assert!(last["tools"].to_string().contains("resolve_clarification"));
        }
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut prior = store.load::<Session>(self.session).unwrap();
        let options = prior.draft_options(w).unwrap();
        let choices = options
            .available
            .iter()
            .filter(|c| c.target() == target)
            .collect::<Vec<_>>();
        assert_eq!(choices.len(), 1);
        assert_eq!(
            choices[0].command(),
            format!("/decision-draft {action} {} {target}", select[2])
        );
        let mut foreign = prior.clone();
        foreign.id = uuid::Uuid::new_v4().to_string();
        assert!(foreign.draft_options(w).unwrap().available.is_empty());
        compact_fixture_exchange(
            &mut prior.history,
            &Protocol::ChatCompletions,
            "old-material",
            Some(json!({"content":"archive ".repeat(95000)})),
        );
        store.save(self.session, &prior).unwrap();
        let mut wrong = args.clone();
        wrong["path"] = json!("04_Requirements/BRD-WRONG.md");
        self.queue
            .lock()
            .unwrap()
            .push_back(chat("", vec![call(0, "wrong", "write_draft", wrong)]));
        let blocked = self.chat(&select, false).await;
        assert!(
            blocked["diagnostic"]
                .as_str()
                .unwrap()
                .contains("selected draft"),
            "{blocked}"
        );
        assert!(!w.path("04_Requirements/BRD-WRONG.md").unwrap().exists());
        let stopped = self.chat(&[], false).await;
        assert!(stopped.to_string().contains("Discard pending work"));
        if before.is_none() && applied {
            let interrupted = store.load::<Session>(self.session).unwrap();
            let closed = self.restart_discard(&store, interrupted, false).await;
            assert!(
                closed
                    .history
                    .last()
                    .unwrap()
                    .to_string()
                    .contains("discarded_before_dispatch")
            );
        } else {
            self.chat(&["--discard-pending"], true).await;
        }
        if before.is_none() && applied {
            let focused = w.delivery_focused().unwrap();
            let prior = store.load::<Session>(self.session).unwrap();
            let receipts = serde_json::to_value(prior.clarification_receipts(w).unwrap()).unwrap();
            for impact in if focused {
                vec![Some("decision"), Some("incidental_management")]
            } else {
                vec![None]
            } {
                let incidental = impact == Some("incidental_management");
                let (claim, question_text, reason) = if incidental {
                    (
                        "Operations tracks a weekly internal KPI.",
                        "Who tracks the weekly internal KPI?",
                        "Only an incidental administrative detail is missing.",
                    )
                } else {
                    (
                        "All reprints require manager authorization.",
                        "Should reprints require manager authorization?",
                        "This changes who may print a duplicate receipt.",
                    )
                };
                let mut proposal = args.clone();
                let (properties, _) =
                    workspace::parse_note(args["content"].as_str().unwrap()).unwrap();
                proposal["content"] =
                    json!(note(properties, &format!("# Receipt printing\n\n{claim}")).unwrap());
                let mut conflict = review.clone();
                conflict["decision"] = json!("needs_clarification");
                if let Some(value) = impact {
                    conflict["decision_impact"] = json!(value);
                }
                conflict["question"] = json!(question_text);
                conflict["body"] = json!(reason);
                conflict["assessments"][1] = json!({"unit_id":2,"classification":"needs_clarification","rationale":reason,"evidence":[]});
                conflict["findings"] = json!([{"unit_id":2,"reason":reason}]);
                self.queue.lock().unwrap().extend([
                    chat(
                        "",
                        vec![call(0, "proposal", "write_draft", proposal.clone())],
                    ),
                    chat(
                        "",
                        vec![call(
                            0,
                            "review",
                            "submit_grounding_review",
                            conflict.clone(),
                        )],
                    ),
                ]);
                if incidental {
                    self.queue.lock().unwrap().push_back(chat(
                        "",
                        vec![call(0, "duplicate", "write_draft", proposal.clone())],
                    ));
                }
                let stopped = self.chat(&select, true).await;
                let readiness = &stopped["task"]["readiness"];
                if incidental {
                    assert_eq!(readiness["state"], "no_progress", "{stopped}");
                    assert!(readiness.get("question").is_none());
                } else {
                    assert_eq!(readiness["state"], "needs_decision", "{stopped}");
                    assert_eq!(readiness["question"], question_text);
                    assert!(readiness["next"].as_str().unwrap().contains(question_text));
                }
                assert_eq!(stopped["turn_result"], "paused");
                assert_eq!(stopped["continuation"]["saved_drafts"], json!([]));
                let reopened = store.load::<Session>(self.session).unwrap();
                assert_eq!(
                    serde_json::to_value(reopened.task_status(w).unwrap()).unwrap(),
                    stopped["task"]
                );
                assert!(reopened.pending.is_empty() && reopened.draft_preview.is_none());
                assert_eq!(
                    serde_json::to_value(reopened.clarification_receipts(w).unwrap()).unwrap(),
                    receipts
                );
                {
                    let requests = self.observed.lock().unwrap();
                    let properties = &requests[requests.len() - 1 - usize::from(incidental)]["tools"]
                        [0]["function"]["parameters"]["properties"];
                    assert!(properties.get("question").is_some());
                    assert_eq!(properties.get("decision_impact").is_some(), focused);
                }
                self.retry_unchanged(&Protocol::ChatCompletions, &proposal, &stopped)
                    .await;
                if incidental {
                    // The same packet under revised project instructions must
                    // not inherit a denial from the old instruction set.
                    let path = w.path("90_Agent/Playbooks/04-BRD.md").unwrap();
                    let old = std::fs::read_to_string(&path).unwrap();
                    atomic_write(
                        &path,
                        format!("{old}\nReview the requested reporting scope.").as_bytes(),
                    )
                    .unwrap();
                    let count = self.observed.lock().unwrap().len();
                    self.queue.lock().unwrap().extend([
                        chat(
                            "",
                            vec![call(0, "refresh", "write_draft", proposal.clone())],
                        ),
                        chat(
                            "",
                            vec![call(0, "review", "submit_grounding_review", conflict)],
                        ),
                    ]);
                    self.queue
                        .lock()
                        .unwrap()
                        .push_back(chat("Only one preview.", vec![]));
                    let blocked = self.chat(&[], false).await;
                    assert!(blocked.to_string().contains("Selected guidance changed"));
                    assert_eq!(self.observed.lock().unwrap().len(), count);
                    assert_eq!(w.read(target).ok(), before);
                    // Only explicit reselection may adopt the new Playbook.
                    let revised = self.chat(&select, true).await;
                    assert_ne!(revised["task"]["id"], stopped["task"]["id"]);
                    assert_eq!(revised["task"]["readiness"]["state"], "revise_required");
                    assert!(
                        revised["task"]["readiness"]["findings"]
                            .to_string()
                            .contains(reason)
                    );
                    assert_eq!(self.observed.lock().unwrap().len(), count + 3);
                    let source = w
                        .path(args["citations"][0]["path"].as_str().unwrap())
                        .unwrap();
                    let bytes = std::fs::read(&source).unwrap();
                    atomic_write(&source, b"Changed during revision").unwrap();
                    let stale = self.chat(&[], false).await;
                    assert_eq!(stale["task"]["id"], revised["task"]["id"]);
                    assert_eq!(stale["task"]["readiness"]["state"], "stale");
                    assert_eq!(self.observed.lock().unwrap().len(), count + 3);
                    atomic_write(&source, &bytes).unwrap();
                    self.reject_later_phase(&Protocol::ChatCompletions, &args, &review);
                    // A fresh selection has its own three-request correction budget.
                    self.reject_schedule(
                        &Protocol::ChatCompletions,
                        &args,
                        &review,
                        "Phase two is scheduled for April.",
                    );
                    let exhausted = self.chat(&[], true).await;
                    assert_eq!(exhausted["task"]["readiness"]["state"], "no_progress");
                    assert!(
                        exhausted["task"]["readiness"]["next"]
                            .as_str()
                            .unwrap()
                            .contains("limit")
                    );
                    let reopened = self.chat(&[], true).await;
                    assert_eq!(reopened["task"], exhausted["task"]);
                    assert_eq!(self.observed.lock().unwrap().len(), count + 7);
                    atomic_write(&path, old.as_bytes()).unwrap();
                }
                if !incidental {
                    self.interleaved_decision(
                        &Protocol::ChatCompletions,
                        &proposal,
                        &review,
                        &stopped,
                    )
                    .await;
                }
                if !focused {
                    // A newly cited original addresses the precise business
                    // choice. The old selection and candidate prose stay fixed.
                    let policy = "01_Sources/Assets/reprint-policy.md";
                    atomic_write(&w.path(policy).unwrap(), claim.as_bytes()).unwrap();
                    proposal["citations"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"path":policy,"sha256":hash(claim.as_bytes())}));
                    let mut supported = review.clone();
                    supported["checked_sources"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(policy));
                    supported["assessments"] =
                        assessment_values(proposal["content"].as_str().unwrap(), policy, claim);
                    let count = self.observed.lock().unwrap().len();
                    self.queue.lock().unwrap().extend([
                        chat("", vec![call(0, "with-policy", "write_draft", proposal)]),
                        chat(
                            "",
                            vec![call(0, "fresh", "submit_grounding_review", supported)],
                        ),
                    ]);
                    let preview = self.chat(&[], true).await;
                    assert_eq!(preview["task"]["id"], stopped["task"]["id"]);
                    assert_eq!(
                        preview["task"]["state"], "waiting_for_confirmation",
                        "{preview}"
                    );
                    assert_eq!(
                        preview["continuation"]["decision_draft"],
                        stopped["continuation"]["decision_draft"]
                    );
                    assert_eq!(preview["continuation"]["saved_drafts"], json!([]));
                    assert_eq!(self.observed.lock().unwrap().len(), count + 2);
                    assert!(
                        self.observed.lock().unwrap().last().unwrap()["messages"]
                            .to_string()
                            .contains(policy)
                    );
                    self.chat(&["--deny"], true).await;
                }
                assert_eq!(w.read(target).ok(), before);
                assert_eq!(w.read(self.q).unwrap(), question);
                assert_eq!(w.read(asset).unwrap(), published);
            }
        }
        let recovery = before.as_ref().map(|_| "unknown");
        for step in recovery.into_iter().chain(["cancel", "apply"]) {
            #[cfg(unix)]
            let access = if before.is_some() {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                let path = w.path(target).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
                let m = std::fs::metadata(path).unwrap();
                Some((m.mode() & 0o7777, m.uid(), m.gid()))
            } else {
                None
            };
            let mut n = self.observed.lock().unwrap().len();
            if step == "apply" && before.is_some() {
                self.reject_later_phase(&Protocol::ChatCompletions, &args, &review);
                n += 2;
            }
            self.queue.lock().unwrap().extend([
                chat("", vec![call(0, "edit", "write_draft", args.clone())]),
                chat(
                    "",
                    vec![call(0, "check", "submit_grounding_review", review.clone())],
                ),
            ]);
            let preview = self.chat(&select, true).await;
            if step == "apply" && before.is_some() {
                self.assert_revision(n);
            }
            let saved = store.load::<Session>(self.session).unwrap();
            assert!(saved.context_checkpoint.is_some());
            assert_eq!(saved.stage, prior.stage);
            assert_eq!(saved.selected_skills, prior.selected_skills);
            assert!(saved.skill_history.last().unwrap().skills.iter().any(|s| {
                s.name == "pm-brd"
                    && s.files
                        .iter()
                        .any(|f| f.path == "90_Agent/Playbooks/04-BRD.md")
            }));
            let op = &preview["continuation"]["decision_draft"];
            assert_eq!(
                preview["task"]["state"], "waiting_for_confirmation",
                "{preview}"
            );
            assert_eq!(op["state"], "pending");
            let pins = &op["selection"];
            assert_eq!(pins["expected_hash"], args["expected_hash"]);
            assert_eq!(pins["action"], action);
            assert_eq!(pins["answer_sha256"], hash(published.as_bytes()));
            assert_eq!(pins["section"], meta["id"]);
            assert_eq!(pins["question_sha256"], hash(question.as_bytes()));
            let token = preview["pending"]["preview_id"]
                .as_str()
                .unwrap_or_else(|| panic!("{preview}"));
            assert_eq!(w.read(target).ok(), before);
            {
                let req = self.observed.lock().unwrap();
                let system = req[n]["messages"][0]["content"].as_str().unwrap();
                assert!(
                    system.contains("Operator-selected draft operation")
                        && system.contains(&pins["answer_sha256"].to_string())
                );
                assert!(
                    !req[n]["tools"]
                        .to_string()
                        .contains("resolve_clarification")
                );
                assert!(
                    req[n + 1]["tools"]
                        .to_string()
                        .contains("submit_grounding_review")
                );
                assert!(req[n + 1]["messages"].to_string().contains(asset));
                assert!(
                    !req[n + 1]["messages"]
                        .to_string()
                        .contains("Operator-selected draft operation")
                );
            }
            let reopened = self.chat(&[], true).await;
            assert_eq!(reopened["continuation"]["decision_draft"], *op);
            assert_eq!(reopened["task"], preview["task"]);
            let apply = ["--apply-draft", token];
            if step == "unknown" {
                let call = &saved.pending[0];
                store
                    .begin_call(self.session, call.local_id(), &call.name, &call.arguments)
                    .unwrap();
                self.restart_discard(&store, saved, true).await;
                self.chat(&apply, false).await;
                assert_eq!(w.read(target).ok(), before);
                assert_eq!(self.observed.lock().unwrap().len(), n + 2);
                continue;
            }
            if step == "cancel" {
                for file in [self.q, asset, target] {
                    let path = w.path(file).unwrap();
                    let old = w.read(file).ok();
                    atomic_write(&path, b"Concurrent change").unwrap();
                    self.chat(&apply, false).await;
                    assert_eq!(w.read(file).unwrap(), "Concurrent change");
                    if let Some(old) = old {
                        atomic_write(&path, old.as_bytes()).unwrap()
                    } else {
                        std::fs::remove_file(path).unwrap()
                    }
                }
                #[cfg(target_os = "macos")]
                if before.is_some() {
                    // A named ACL appeared after review. Preserve the original file.
                    let file = w.path(target).unwrap();
                    let chmod = |flag: &str| {
                        std::process::Command::new("/bin/chmod")
                            .args([flag, "user:_www allow read"])
                            .arg(&file)
                            .status()
                            .unwrap()
                    };
                    assert!(chmod("+a").success());
                    let rejected = self.chat(&apply, false).await;
                    assert!(rejected.to_string().contains("Extended ACL"), "{rejected}");
                    assert_eq!(w.read(target).ok(), before);
                    assert!(chmod("-a").success());
                    self.chat(&apply, false).await;
                    continue;
                }
                if before.is_none() && applied {
                    let call = &saved.pending[0];
                    store
                        .begin_call(self.session, call.local_id(), &call.name, &call.arguments)
                        .unwrap();
                    self.restart_discard(&store, saved, true).await;
                } else {
                    self.chat(&["--deny"], true).await;
                }
                self.chat(&apply, false).await;
                assert_eq!(w.read(target).ok(), before);
            } else {
                let interrupted = saved;
                let end = self.chat(&apply, true).await;
                #[cfg(unix)]
                if let Some(expected) = access {
                    use std::os::unix::fs::MetadataExt;
                    let m = std::fs::metadata(w.path(target).unwrap()).unwrap();
                    assert_eq!((m.mode() & 0o7777, m.uid(), m.gid()), expected);
                }
                let result = &end["continuation"];
                assert_eq!(
                    result["saved_drafts"][0]["sha256"],
                    hash(w.read(target).unwrap().as_bytes())
                );
                assert_eq!(result["decision_draft"]["selection"], *pins);
                assert_eq!(end["task"]["id"], preview["task"]["id"]);
                assert_eq!(end["task"]["state"] == "done", applied);
                assert_eq!(
                    end["task"]["artifacts"][0]["state"],
                    if applied { "reflected" } else { "saved" }
                );
                assert_eq!(
                    result["decision_draft"]["state"],
                    if applied { "adopted" } else { "pending" },
                    "{end}"
                );
                assert_eq!(w.read(asset).unwrap(), published);
                assert_eq!(w.read(self.q).unwrap(), question);
                assert_eq!(self.observed.lock().unwrap().len(), n + 2);
                let saved = store.load::<Session>(self.session).unwrap();
                assert_eq!(
                    serde_json::to_value(saved.continuation(w).unwrap()).unwrap(),
                    *result
                );
                let options = saved.draft_options(w).unwrap();
                assert_eq!(options.adopted.len(), usize::from(applied));
                assert_eq!(
                    options
                        .available
                        .iter()
                        .filter(|c| c.target() == target)
                        .count(),
                    usize::from(!applied)
                );
                let original = w.read(target).unwrap();
                if before.is_none() && applied {
                    let call = store.calls(self.session).unwrap().pop().unwrap();
                    assert_eq!(call.status, "completed");
                    assert_eq!(call.call_id, interrupted.pending[0].local_id());
                    let closed = self.restart_discard(&store, interrupted, false).await;
                    assert_eq!(
                        closed.history.last().unwrap()["content"],
                        call.result.unwrap()
                    );
                    assert_eq!(w.read(target).unwrap(), original);
                    assert_eq!(
                        serde_json::to_value(closed.task_status(w).unwrap()).unwrap()["state"],
                        "done"
                    );
                    assert_eq!(
                        serde_json::to_value(closed.continuation(w).unwrap()).unwrap()["decision_draft"]
                            ["state"],
                        "adopted"
                    );
                }
                atomic_write(
                    &w.path(target).unwrap(),
                    format!("{original}\nExternal edit.").as_bytes(),
                )
                .unwrap();
                let stale = serde_json::to_value(saved.continuation(w).unwrap()).unwrap();
                assert_eq!(stale["decision_draft"]["state"], "pending");
                let task = serde_json::to_value(saved.task_status(w).unwrap()).unwrap();
                assert_eq!(task["state"], "blocked");
                assert_eq!(task["artifacts"][0]["state"], "stale");
                assert_eq!(stale["saved_drafts"], json!([]));
                assert!(
                    !saved
                        .draft_options(w)
                        .unwrap()
                        .available
                        .iter()
                        .any(|c| c.target() == target)
                );
                atomic_write(&w.path(target).unwrap(), original.as_bytes()).unwrap();
            }
        }
    }
}

#[tokio::test]
async fn workflow_resume_after_brownfield_adoption() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        workflow_replay(protocol, WorkflowCase::Design).await;
    }
}

#[tokio::test]
async fn workflow_resume_requires_linked_confirmation() {
    workflow_replay(Protocol::ChatCompletions, WorkflowCase::Standalone).await;
}

#[tokio::test]
async fn workflow_resume_stops_at_requested_drafts() {
    workflow_replay(Protocol::ChatCompletions, WorkflowCase::Short).await;
}

#[tokio::test]
async fn workflow_resume_after_two_decisions_on_one_brd() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        workflow_replay(protocol, WorkflowCase::Successor).await;
    }
}

#[tokio::test]
async fn workflow_resume_blocks_dropped_decision() {
    workflow_replay(Protocol::ChatCompletions, WorkflowCase::Dropped).await;
}

#[tokio::test]
async fn workflow_resume_after_ordinary_brd_revisions() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        workflow_replay(protocol, WorkflowCase::Ordinary).await;
    }
}

#[tokio::test]
async fn workflow_window_large_read() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        workflow_replay(protocol, WorkflowCase::Large).await;
    }
}

#[tokio::test]
async fn workflow_window_preserves_recent_reads_and_legacy_gaps() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        workflow_replay(protocol, WorkflowCase::Recent).await;
    }
}

#[tokio::test]
async fn workflow_window_docx_adoption_to_prd() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        workflow_replay(protocol, WorkflowCase::Docx).await;
    }
}

#[tokio::test]
async fn workflow_brownfield_asset_typo() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        workflow_replay(protocol, WorkflowCase::Typo).await;
    }
}

#[tokio::test]
async fn workflow_preview_follows_the_parent_across_a_selected_decision() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        workflow_replay(protocol.clone(), WorkflowCase::Preview).await;
        workflow_replay(protocol, WorkflowCase::LatePreview).await;
    }
}

enum WorkflowCase {
    Preview,
    LatePreview,
    Typo,
    Docx,
    Recent,
    Large,
    Ordinary,
    Design,
    Short,
    Standalone,
    Successor,
    Dropped,
}

async fn workflow_replay(protocol: Protocol, case: WorkflowCase) {
    let short = matches!(case, WorkflowCase::Short);
    let preview_parent = matches!(case, WorkflowCase::Preview | WorkflowCase::LatePreview);
    let standalone = matches!(case, WorkflowCase::Standalone);
    let objective = match protocol {
        _ if matches!(case, WorkflowCase::Preview) => {
            "[preview-drafts] $pm-workflow Deliver receipt printing.\nDeliverables: BRD -> PRD -> plan"
        }
        _ if preview_parent => {
            "$pm-workflow Deliver receipt printing.\nDeliverables: BRD -> PRD -> plan"
        }
        _ if short => "$pm-workflow Deliver receipt printing.\nDeliverables: BRD -> PRD",
        Protocol::ChatCompletions => {
            "$pm-workflow Deliver receipt printing.\nBRD -> PRD -> REQ/PBI/TC -> plan"
        }
        Protocol::Responses => {
            "$pm-workflow Deliver receipt printing.\nDeliverables: BRD -> PRD -> REQ/PBI/TC -> plan"
        }
    };

    let reply = |text: &str, calls| fixture_reply(&protocol, text, calls);
    let (_dir, w) = fixture();
    delivery_focus(&w);
    let brd = "04_Requirements/BRD-PRINT.md";
    let draft = |body: &str| {
        note(json!({"id":"BRD-PRINT","type":"brd","language":w.language().unwrap(),"version":1,"doc_status":"draft","title":"Receipt printing"}), &format!("# Receipt printing\n\n{body}")).unwrap()
    };
    let typo = matches!(case, WorkflowCase::Typo);
    let fact = if typo {
        r#"# 櫃台驗收筆記｜2027-01-03

以已成立預約 BK-0138、場地 A、14:00 為例，列印和重印都要能讀到「案件編號：BK-0138」，場地／時段維持原樣。另查一筆資料較舊的已成立預約；若沒有編號，需要先確認櫃台期待，不應自行編造號碼。禮貌性排版調整不在此需求內。
"#
    } else {
        "Print booking receipts."
    };
    let src = format!("01_Sources/Assets/{}.md", hash(fact.as_bytes()));
    let src = src.as_str();
    atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
    let first = json!({"question":"B-Q1: How should legacy receipts print?", "body":format!("Receipt printing per [[{src}]]."),"blocking_scope":"records","decision_impact":"decision","affected_paths":[brd],"draft_context":[brd]});
    let (url, queue, observed, server) = server(vec![reply(
        "",
        vec![call(0, "both", "ask_clarification", first)],
    )])
    .await;
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, protocol.clone()))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let run = |args: Vec<&str>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .arg("chat")
            .args(args);
        async move {
            let o = cmd.output().await.unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8(o.stdout).unwrap()
        }
    };
    {
        let content = draft(fact);
        let args = json!({"path":brd,"expected_hash":null,"content":content,"citations":[{"path":src,"sha256":hash(fact.as_bytes())}]});
        let mut review = json!({"decision":"supported","checked_sources":[src],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
        if protocol == Protocol::Responses {
            review["decision_impact"] = Value::Null;
        }
        {
            let mut replies = queue.lock().unwrap();
            replies.push_front(reply(
                "",
                vec![call(0, "check", "submit_grounding_review", review)],
            ));
            replies.push_front(reply("", vec![call(0, "baseline", "write_draft", args)]));
        }
        run(vec![objective]).await;
        if matches!(case, WorkflowCase::Preview) {
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let token = store
                .load::<Session>(&id)
                .unwrap()
                .draft_preview
                .unwrap()
                .id;
            assert!(!w.path(brd).unwrap().exists());
            run(vec!["--session", &id, "--apply-draft", &token]).await;
        }
        assert_eq!(
            workspace::parse_note(&w.read(brd).unwrap()).unwrap().0["version"],
            1
        );
    }
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let start = store.load::<Session>(&id).unwrap();
    let decided = &start.questions[0].path;
    let decision =
        "Print 未編號 for missing numbers without backfill. Leave numbered receipts unchanged.";
    queue.lock().unwrap().extend([
        reply(
            "",
            vec![call(
                0,
                "resolve",
                "resolve_clarification",
                json!({"path":decided,"disposition":"decision","resolution":decision}),
            )],
        ),
        reply("Recorded.", vec![]),
    ]);
    run(vec!["--session", &id, "--answer", decided, decision]).await;
    let preview = run(vec!["--session", &id, "--finish-grilling"]).await;
    assert!(preview.contains(decision));
    run(vec![
        "--session",
        &id,
        "--finish-grilling",
        preview.split_whitespace().last().unwrap(),
    ])
    .await;
    let asset = workspace::parse_note(&w.read(decided).unwrap()).unwrap().0["answer_path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(w.read(&asset).unwrap().matches("<!-- decision:").count(), 1);
    let pin = |path: &str| json!({"path":path,"sha256":hash(w.read(path).unwrap().as_bytes())});
    let question_id = workspace::parse_note(&w.read(decided).unwrap()).unwrap().0["id"].clone();
    let (mut m, body) = workspace::parse_note(&draft(decision)).unwrap();
    m["version"] = json!(2);
    let candidate = note(m, &body).unwrap();
    let args = json!({"path":brd,"expected_hash":pin(brd)["sha256"],"content":candidate,"citations":[pin(src),pin(decided)]});
    let mut review = json!({"decision":"supported","checked_sources":[src,decided,asset],"assessments":assessment_values(&candidate,src,fact),"findings":[],"question":"","body":""});
    review["assessments"][1]["evidence"] =
        json!([{"path":asset,"line":fixture_line(&w.read(&asset).unwrap(),decision)}]);
    review["assessments"][1]["applies_decisions"] = json!([question_id]);
    if protocol == Protocol::Responses {
        review["decision_impact"] = Value::Null;
        review["assessments"][0]["applies_decisions"] = Value::Null;
    }
    let fixture = DecisionFixture {
        w: &w,
        session: &id,
        q: decided,
        queue: &queue,
        observed: &observed,
    };
    let task = serde_json::to_value(start.task_status(&w).unwrap()).unwrap();
    assert_eq!(task["objective"], objective);
    let mut args = args;
    let docx = if matches!(case, WorkflowCase::Docx) {
        Some(import_docx(&w, "EVD-REG").await)
    } else {
        None
    };
    let add_docx = |proposal: &mut Value, check: &mut Value| {
        if let Some((original, sha, extraction)) = &docx {
            proposal["citations"]
                .as_array_mut()
                .unwrap()
                .extend([json!({"path":original,"sha256":sha}), pin(extraction)]);
            check["checked_sources"]
                .as_array_mut()
                .unwrap()
                .push(json!(extraction));
        }
    };
    decision_dependencies(&w, &mut args, &mut review).await;
    add_docx(&mut args, &mut review);
    let mut compact = store.load::<Session>(&id).unwrap();
    if !matches!(case, WorkflowCase::Recent) {
        compact_fixture_exchange(
            &mut compact.history,
            &protocol,
            "before-revision",
            Some(json!({"content":"archive ".repeat(95000)})),
        );
    }
    store.save(&id, &compact).unwrap();
    // Synthetic persisted intent without a marker in the original objective.
    // A new ordinary CLI prompt would instead start an independent task.
    if matches!(case, WorkflowCase::LatePreview | WorkflowCase::Standalone) {
        let mut state = store.load::<Value>(&id).unwrap();
        state["preview_drafts"] = json!(true);
        store.save(&id, &state).unwrap();
    }
    let revise = [
        "--decision-draft",
        "revise",
        question_id.as_str().unwrap(),
        brd,
    ];
    if typo {
        let bad = src.replace("3ae39f1e1bbbbb5", "3ae39b1e1bbbbb5");
        assert_ne!(bad, src);
        let corrected = args["content"].as_str().unwrap().replace(
            "# Receipt printing",
            &format!("# [Receipt printing](../{src})"),
        );
        assert!(corrected.contains(src));
        args["content"] = json!(corrected);
        let mut broken = args.clone();
        broken["content"] = json!(corrected.replace(src, &bad));
        let mut stale = broken.clone();
        stale["citations"][0]["sha256"] = json!(hash(b"old"));
        let mut ambiguous = broken.clone();
        let (asset, sha, extraction) = import_docx(&w, "EVD-SECOND").await;
        let (mut metadata, body) =
            workspace::parse_note(broken["content"].as_str().unwrap()).unwrap();
        metadata["evidence"] = json!(["EVD-REG", "EVD-SECOND"]);
        ambiguous["content"] = json!(note(metadata, &body).unwrap());
        ambiguous["citations"].as_array_mut().unwrap().extend([
            pin("01_Sources/Evidence/EVD-SECOND.md"),
            json!({"path":asset,"sha256":sha}),
            pin(&extraction),
        ]);
        let before = w.read(brd).unwrap();
        for (label, candidate) in [("stale", stale), ("ambiguous", ambiguous)] {
            queue
                .lock()
                .unwrap()
                .push_back(reply("", vec![call(0, label, "write_draft", candidate)]));
            let stopped = fixture
                .chat(if label == "stale" { &revise } else { &[] }, true)
                .await;
            if label == "stale" {
                let readiness = &stopped["task"]["readiness"];
                assert_eq!(readiness["state"], "unsupported");
                let details = readiness["next"]
                    .as_str()
                    .unwrap()
                    .split_once(". ")
                    .unwrap()
                    .1;
                let feedback: Value = serde_json::from_str(details).unwrap();
                assert_eq!(feedback["stale_citations"], json!([pin(src)]));
                assert_eq!(feedback["missing_citations"], json!([]));
            }
            assert!(!stopped.to_string().contains("Verify source link"));
            assert!(stopped["pending"]["preview_id"].is_null());
            assert_eq!(w.read(brd).unwrap(), before);
        }
        queue
            .lock()
            .unwrap()
            .push_back(reply("", vec![call(0, "broken", "write_draft", broken)]));
        let paused = fixture.chat(&[], true).await;
        assert_eq!(
            paused["task"]["readiness"]["next"],
            format!(
                "Check original evidence and current pins before continuing. Verify source link ../{bad} against the sole pinned original {src} (sha256 {}). Inspect it and resubmit the corrected full draft for review. No link was changed.",
                hash(fact.as_bytes())
            )
        );
        assert_eq!(
            workspace::parse_note(&w.read(brd).unwrap()).unwrap().0["version"],
            1
        );
        assert!(paused["pending"]["preview_id"].is_null());
    }
    if standalone {
        queue.lock().unwrap().extend([
            reply("", vec![call(0, "cancelled", "write_draft", args.clone())]),
            reply(
                "",
                vec![call(
                    0,
                    "first-review",
                    "submit_grounding_review",
                    review.clone(),
                )],
            ),
        ]);
        let preview = fixture.chat(&revise, true).await;
        assert_eq!(preview["task"]["parent_id"], task["id"]);
        fixture.chat(&["--deny"], true).await;
        let blocked = fixture.chat(&[], false).await;
        assert!(blocked.to_string().contains("Workflow paused"));
    } else {
        fixture.reject_schedule(&protocol, &args, &review, "Phase two is scheduled for May.");
    }
    queue.lock().unwrap().extend([
        reply("", vec![call(0, "revision", "write_draft", args)]),
        reply(
            "",
            vec![call(0, "review", "submit_grounding_review", review)],
        ),
    ]);
    let n = observed.lock().unwrap().len() + if standalone { 0 } else { 2 };
    let recent = matches!(case, WorkflowCase::Recent);
    let n = if matches!(case, WorkflowCase::Large | WorkflowCase::Recent) {
        let text = "Exploratory pricing notes.\n".repeat(2500);
        let digest = hash(text.as_bytes());
        let path = format!("01_Sources/Assets/{digest}.md");
        atomic_write(&w.path(&path).unwrap(), text.as_bytes()).unwrap();
        queue.lock().unwrap().push_front(reply(
            "",
            vec![call(
                0,
                "explore",
                "read_document",
                json!({"path":path,"expected_sha256":digest}),
            )],
        ));
        n + 1
    } else {
        n
    };
    let mut selection = revise;
    if standalone {
        selection[1] = "revise-only";
    }
    let preview = fixture
        .chat(if typo { &[] } else { &selection }, true)
        .await;
    if standalone {
        assert!(store.load::<Value>(&id).unwrap()["preview_drafts"].is_null());
        assert!(preview["task"].get("parent_id").is_none());
        let token = preview["pending"]["preview_id"].as_str().unwrap();
        let result = fixture.chat(&["--apply-draft", token], true).await;
        assert_eq!(result["task"]["state"], "done");
        queue.lock().unwrap().push_back(reply("Unrelated.", vec![]));
        let resumed = fixture.chat(&[], true).await;
        assert!(resumed["task"].is_null());
        server.abort();
        return;
    }
    assert!(
        observed.lock().unwrap()[n]
            .to_string()
            .contains("revision_required")
    );
    let preview_id = preview["pending"]["preview_id"].as_str().expect("preview");
    assert_eq!(preview["task"]["parent_id"], task["id"]);
    let instructions = |request: &Value| {
        if protocol == Protocol::Responses {
            request["instructions"].as_str()
        } else {
            request["messages"][0]["content"].as_str()
        }
        .unwrap()
        .to_owned()
    };
    {
        let req = observed.lock().unwrap();
        let author = instructions(&req[n]);
        assert!(!author.contains("Deliver receipt printing"));
        assert!(author.contains("Operator-selected draft operation"));
        assert_eq!(req[n]["tools"].as_array().unwrap().len(), 6);
        assert_eq!(req[n + 1]["tools"].as_array().unwrap().len(), 1);
        assert!(
            req[n + 1]["tools"]
                .to_string()
                .contains("submit_grounding_review")
        );
    }
    let snapshot = store.load::<Session>(&id).unwrap();
    assert_eq!(snapshot.context_checkpoint.is_some(), !recent);
    let held = fixture.chat(&[], true).await;
    assert_eq!(held["task"], preview["task"]);
    assert_eq!(
        workspace::parse_note(&w.read(brd).unwrap()).unwrap().0["version"],
        1
    );
    let end = fixture.chat(&["--apply-draft", preview_id], true).await;
    let bytes = w.read(brd).unwrap();
    assert_eq!(workspace::parse_note(&bytes).unwrap().0["version"], 2);
    assert_eq!(end["continuation"]["decision_draft"]["state"], "adopted");
    assert_eq!(
        end["task"]["artifacts"][0]["sha256"],
        hash(bytes.as_bytes())
    );
    assert_eq!(observed.lock().unwrap().len(), n + 2);
    if protocol == Protocol::Responses {
        let recovered = fixture.restart_discard(&store, snapshot, false).await;
        assert_eq!(
            serde_json::to_value(recovered.task_status(&w).unwrap()).unwrap()["state"],
            "done"
        );
    }
    // Simulate missing or mismatched persisted evidence. The native save
    // remains in the ledger, but cannot release a different selection.
    let adopted = store.load::<Value>(&id).unwrap();
    for field in ["target", "answer_sha256", "section", "draft_reviews"] {
        let mut corrupted = adopted.clone();
        if field == "draft_reviews" {
            corrupted[field] = json!([]);
        } else {
            corrupted["operation"]["selection"][field] = json!("04_Requirements/BRD-OTHER.md");
        }
        store.save(&id, &corrupted).unwrap();
        let blocked = fixture.chat(&[], false).await;
        assert!(blocked.to_string().contains("Workflow paused"), "{blocked}");
    }
    store.save(&id, &adopted).unwrap();
    for file in [brd, asset.as_str(), decided.as_str()] {
        let old = w.read(file).unwrap();
        atomic_write(
            &w.path(file).unwrap(),
            format!("{old}\nChanged.").as_bytes(),
        )
        .unwrap();
        let blocked = fixture.chat(&[], false).await;
        assert!(blocked.to_string().contains("Workflow paused"), "{blocked}");
        atomic_write(&w.path(file).unwrap(), old.as_bytes()).unwrap();
    }
    assert_eq!(observed.lock().unwrap().len(), n + 2);
    queue.lock().unwrap().extend([
        reply(
            "",
            vec![call(
                0,
                "validate",
                "pm",
                json!({"command":"validate","args":[]}),
            )],
        ),
        reply("All finished.", vec![]),
    ]);
    let resumed = fixture.chat(&[], true).await;
    assert_eq!(resumed["task"]["id"], task["id"], "{}", resumed["task"]);
    assert_eq!(resumed["task"]["objective"], objective);
    assert_eq!(resumed["task"]["state"], "active");
    assert_eq!(resumed["task"]["workflow"]["next"], "prd");
    assert_eq!(resumed["task"]["artifacts"][0], end["task"]["artifacts"][0]);
    assert_eq!(
        resumed["task"]["workflow"]["skills"],
        json!(["pm-workflow"])
    );
    assert_eq!(resumed["task"]["workflow"]["verified"], json!(["brd"]));
    assert_eq!(w.read(brd).unwrap(), bytes);
    assert_eq!(
        store
            .calls(&id)
            .unwrap()
            .iter()
            .filter(|c| c.name == "write_draft" && c.status == "completed")
            .count(),
        2
    );
    if typo {
        assert!(bytes.contains(src));
        server.abort();
        return;
    }
    {
        let requests = observed.lock().unwrap();
        let system = instructions(&requests[n + 2]);
        assert!(system.contains("Deliver receipt printing") && system.contains(r#""next":"prd""#));
        assert!(!system.contains("Operator-selected draft operation"));
        assert!(requests[n + 3].to_string().contains("validate"));
        for request in &requests[n + 2..=n + 3] {
            let system = instructions(request);
            assert!(system.contains("Completed draft exchanges"), "{protocol:?}");
            assert!(system.contains(&hash(bytes.as_bytes())));
            assert!(system.contains(&hash(fact.as_bytes())));
            assert!(system.contains("reflected") && system.contains("pm-workflow"));
            let wire = request.to_string();
            assert!(!wire.contains("revision_required"));
            assert!(!wire.contains("Exploratory pricing notes."));
        }
        if matches!(case, WorkflowCase::Large | WorkflowCase::Recent) {
            let rows = |req: &Value| {
                if protocol == Protocol::Responses {
                    req["input"].clone()
                } else {
                    req["messages"].clone()
                }
            };
            let read = rows(&requests[n])
                .as_array()
                .unwrap()
                .iter()
                .find_map(|row| {
                    let result: Value = serde_json::from_str(
                        row["output"].as_str().or_else(|| row["content"].as_str())?,
                    )
                    .ok()?;
                    result["source_ref"].as_str().map(str::to_owned)
                })
                .unwrap();
            assert!(system.contains(&read));
            assert!(
                requests[n]
                    .to_string()
                    .contains("Exploratory pricing notes.")
            );
            let reopened = store.load::<Session>(&id).unwrap();
            assert!(
                serde_json::to_string(&reopened.history)
                    .unwrap()
                    .contains("Exploratory pricing notes.")
            );
        }
    }
    if recent {
        // Removing only the exploratory execution mapping must retain the
        // entire child. Its final save is still verifiable independently.
        let intact = store.load::<Value>(&id).unwrap();
        let mut legacy = intact.clone();
        legacy["tool_executions"]
            .as_object_mut()
            .unwrap()
            .retain(|_, group| group.get("explore").is_none());
        store.save(&id, &legacy).unwrap();
        queue.lock().unwrap().push_back(reply("Checked.", vec![]));
        fixture.chat(&[], true).await;
        let retained = observed.lock().unwrap().last().unwrap().clone();
        assert!(retained.to_string().contains("Exploratory pricing notes."));
        assert!(retained.to_string().contains("revision_required"));
        assert!(!instructions(&retained).contains("Completed draft exchanges"));
        store.save(&id, &intact).unwrap();
        // Reuse the old wire id and read the same bytes. The first live
        // result must be intact, the second may only point to that result.
        let digest = hash("Exploratory pricing notes.\n".repeat(2500).as_bytes());
        let path = format!("01_Sources/Assets/{digest}.md");
        for _ in 0..2 {
            queue.lock().unwrap().push_back(reply(
                "",
                vec![call(
                    0,
                    "explore",
                    "read_document",
                    json!({"path":path,"expected_sha256":digest}),
                )],
            ));
        }
        queue.lock().unwrap().push_back(reply("Checked.", vec![]));
        fixture.chat(&[], true).await;
        let requests = observed.lock().unwrap();
        let req = requests.last().unwrap();
        let rows = if protocol == Protocol::Responses {
            &req["input"]
        } else {
            &req["messages"]
        };
        let mut pending = std::collections::BTreeSet::new();
        let mut results = vec![];
        for row in rows.as_array().unwrap() {
            for call in row["tool_calls"]
                .as_array()
                .into_iter()
                .flatten()
                .chain((row["type"] == "function_call").then_some(row))
            {
                assert!(
                    pending.insert(
                        call["call_id"]
                            .as_str()
                            .or_else(|| call["id"].as_str())
                            .unwrap()
                    )
                );
            }
            if row["role"] == "tool" || row["type"] == "function_call_output" {
                let id = row["tool_call_id"]
                    .as_str()
                    .or_else(|| row["call_id"].as_str())
                    .unwrap();
                assert!(pending.remove(id));
                if id == "explore" {
                    results.push(
                        serde_json::from_str::<Value>(
                            row["output"]
                                .as_str()
                                .or_else(|| row["content"].as_str())
                                .unwrap(),
                        )
                        .unwrap(),
                    );
                }
            }
        }
        assert!(pending.is_empty());
        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0]["content"],
            "Exploratory pricing notes.\n".repeat(2500)
        );
        assert_eq!(
            results[1]["identical_to_read_document_result_in_this_request_counting_from_one"],
            1
        );
        assert!(
            rows.as_array().unwrap().iter().any(|m| m["role"] == "user"
                && m["content"].as_str().is_some_and(|t| t.contains(decision)))
        );
        server.abort();
        return;
    }
    if matches!(case, WorkflowCase::Ordinary) {
        // Every title edit advances one revision, regardless of the wire
        // version. Keep the old repeated, omitted and null proposals.
        for (index, version) in [2, 2, 2, 3, 4, 5].into_iter().enumerate() {
            let keep = version < 5;
            let (mut m, body) =
                workspace::parse_note(&draft(if keep { decision } else { fact })).unwrap();
            m["title"] = json!(format!("Receipt printing edit {index}"));
            match index {
                1 => {
                    m.as_object_mut().unwrap().remove("version");
                }
                2 => m["version"] = Value::Null,
                _ => m["version"] = json!(version),
            }
            let content = note(m, &body).unwrap();
            let mut proposal = json!({"path":brd,"expected_hash":pin(brd)["sha256"],"content":content,"citations":[pin(src),pin(decided)]});
            let mut review = json!({"decision":"supported","checked_sources":[src,decided,asset],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
            if protocol == Protocol::Responses {
                review["decision_impact"] = Value::Null;
                for unit in review["assessments"].as_array_mut().unwrap() {
                    unit["applies_decisions"] = Value::Null;
                }
            }
            if keep {
                review["assessments"][1]["evidence"] =
                    json!([{"path":asset,"line":fixture_line(&w.read(&asset).unwrap(),decision)}]);
                review["assessments"][1]["applies_decisions"] = json!([question_id]);
            }
            link_decision_dependencies(&w, &mut proposal, &mut review);
            queue.lock().unwrap().extend([
                reply("", vec![call(0, "ordinary", "write_draft", proposal)]),
                reply(
                    "",
                    vec![call(0, "review", "submit_grounding_review", review)],
                ),
                reply("Revised.", vec![]),
            ]);
            let predecessor = pin(brd)["sha256"].clone();
            let saved = fixture.chat(&[], keep).await;
            assert_eq!(saved["task"]["id"], task["id"]);
            let current = w.read(brd).unwrap();
            let persisted = workspace::parse_note(&current).unwrap().0;
            assert_eq!(persisted["version"], index + 3);
            assert_eq!(persisted["title"], format!("Receipt printing edit {index}"));
            assert_ne!(pin(brd)["sha256"], predecessor);
            assert_eq!(
                saved["clarification_receipts"][0]["adoption"][0]["state"],
                if keep { "reflected" } else { "pending" }
            );
            assert_eq!(
                saved["task"]["state"],
                if keep { "active" } else { "blocked" },
                "{}",
                saved["task"]
            );
            let count = observed.lock().unwrap().len();
            queue.lock().unwrap().push_back(reply("Next.", vec![]));
            let continued = fixture.chat(&[], keep).await;
            assert_eq!(observed.lock().unwrap().len(), count + usize::from(keep));
            if keep {
                assert_eq!(continued["task"]["id"], task["id"]);
                assert_eq!(continued["task"]["workflow"]["next"], "prd");
                assert_eq!(
                    continued["task"]["artifacts"][0]["sha256"],
                    hash(current.as_bytes())
                );
                assert_eq!(continued["task"]["artifacts"][0]["state"], "reflected");
                let request = observed.lock().unwrap().last().unwrap().clone();
                assert!(!request.to_string().contains("revision_required"));
                assert!(!request.to_string().contains("Receipt printing edit"));
                assert!(instructions(&request).contains(&hash(current.as_bytes())));
                let calls = store.calls(&id).unwrap();
                let writes: Vec<_> = calls
                    .iter()
                    .filter(|c| c.name == "write_draft" && c.status == "completed")
                    .collect();
                assert_eq!(writes.len(), index + 3);
                let latest = writes.last().unwrap();
                assert_eq!(
                    latest.call_id,
                    continued["task"]["artifacts"][0]["execution_id"]
                );
                assert_eq!(
                    serde_json::from_str::<Value>(&latest.arguments).unwrap()["expected_hash"],
                    predecessor
                );
                if version == 4 {
                    let reopened = store.load::<Session>(&id).unwrap();
                    let state = |session: &Session| {
                        serde_json::to_value(session.task_status(&w).unwrap()).unwrap()["state"]
                            .clone()
                    };
                    for (path, replacement) in [
                        (brd, bytes.clone()),
                        (brd, format!("{current}\nManual edit.")),
                        (
                            decided.as_str(),
                            format!("{}\nChanged.", w.read(decided).unwrap()),
                        ),
                        (src, format!("{fact}\nChanged.")),
                    ] {
                        let original = w.read(path).unwrap();
                        atomic_write(&w.path(path).unwrap(), replacement.as_bytes()).unwrap();
                        assert_eq!(state(&reopened), "blocked");
                        atomic_write(&w.path(path).unwrap(), original.as_bytes()).unwrap();
                    }
                    let intermediate = writes[writes.len() - 2];
                    let mut missing = reopened.clone();
                    missing
                        .draft_reviews
                        .retain(|r| r.execution_id.as_ref() != Some(&intermediate.call_id));
                    assert_eq!(state(&missing), "blocked");
                    let db =
                        rusqlite::Connection::open(w.path(".pm-agent/runtime.sqlite3").unwrap())
                            .unwrap();
                    db.execute(
                        "UPDATE ledger SET session='foreign' WHERE call_id=?1",
                        [&intermediate.call_id],
                    )
                    .unwrap();
                    assert_eq!(state(&reopened), "blocked");
                    db.execute(
                        "UPDATE ledger SET session=?1 WHERE call_id=?2",
                        [&id, &intermediate.call_id],
                    )
                    .unwrap();
                    let mut wrong: Value = serde_json::from_str(&latest.arguments).unwrap();
                    wrong["expected_hash"] = json!(hash(bytes.as_bytes()));
                    db.execute(
                        "UPDATE ledger SET arguments=?1 WHERE call_id=?2",
                        [&wrong.to_string(), &latest.call_id],
                    )
                    .unwrap();
                    assert_eq!(state(&reopened), "blocked");
                    db.execute(
                        "UPDATE ledger SET arguments=?1 WHERE call_id=?2",
                        [&latest.arguments, &latest.call_id],
                    )
                    .unwrap();
                    // Equivalent version proposals are no-ops on disk. They
                    // still cannot replace the recorded execution arguments.
                    let mut proposal: Value = serde_json::from_str(&latest.arguments).unwrap();
                    let (mut meta, body) =
                        workspace::parse_note(proposal["content"].as_str().unwrap()).unwrap();
                    for invalid in [json!(2), Value::Null] {
                        meta["version"] = invalid;
                        let content = note(meta.clone(), &body).unwrap();
                        if !meta["version"].is_null() {
                            let unchanged = w
                                .save_draft(
                                    brd,
                                    &content,
                                    Some(&hash(current.as_bytes())),
                                    proposal["citations"].as_array().unwrap(),
                                )
                                .unwrap();
                            assert_eq!(unchanged, hash(current.as_bytes()));
                            assert_eq!(w.read(brd).unwrap(), current);
                        }
                        proposal["content"] = json!(content);
                        db.execute(
                            "UPDATE ledger SET arguments=?1 WHERE call_id=?2",
                            [&proposal.to_string(), &latest.call_id],
                        )
                        .unwrap();
                        assert_eq!(state(&reopened), "blocked");
                    }
                    db.execute(
                        "UPDATE ledger SET arguments=?1 WHERE call_id=?2",
                        [&latest.arguments, &latest.call_id],
                    )
                    .unwrap();
                    assert_eq!(state(&reopened), "active");
                }
            }
        }
        server.abort();
        return;
    }
    if matches!(case, WorkflowCase::Successor | WorkflowCase::Dropped) {
        let ask = json!({"question":"B-Q2: What should a reprint show?", "body":format!("Reprints per [[{src}]]."),"blocking_scope":"records","decision_impact":"decision","affected_paths":[brd],"draft_context":[brd]});
        queue.lock().unwrap().push_back(reply(
            "",
            vec![call(0, "ask-two", "ask_clarification", ask)],
        ));
        fixture.chat(&[], true).await;
        let session = store.load::<Session>(&id).unwrap();
        let q2 = &session.questions[1].path;
        let second = "Reprints show the original receipt date.";
        queue.lock().unwrap().extend([
            reply(
                "",
                vec![call(
                    0,
                    "resolve-two",
                    "resolve_clarification",
                    json!({"path":q2,"disposition":"decision","resolution":second}),
                )],
            ),
            reply("Recorded.", vec![]),
        ]);
        run(vec!["--session", &id, "--answer", q2, second]).await;
        let preview = run(vec!["--session", &id, "--finish-grilling"]).await;
        run(vec![
            "--session",
            &id,
            "--finish-grilling",
            preview.split_whitespace().last().unwrap(),
        ])
        .await;
        let meta = workspace::parse_note(&w.read(q2).unwrap()).unwrap().0;
        let asset2 = meta["answer_path"].as_str().unwrap();
        let (mut m, _) = workspace::parse_note(&draft(fact)).unwrap();
        m["version"] = json!(3);
        let keep = matches!(case, WorkflowCase::Successor);
        let mut body = format!("# Receipt printing\n\n{second}");
        if keep {
            body.push_str(&format!("\n\n{decision}"));
        }
        let content = note(m, &body).unwrap();
        let mut proposal = json!({"path":brd,"expected_hash":pin(brd)["sha256"],"content":content,"citations":[pin(src),pin(decided),pin(q2)]});
        let mut review = json!({"decision":"supported","checked_sources":[src,decided,asset,q2,asset2],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
        review["assessments"][1]["evidence"] =
            json!([{"path":asset2,"line":fixture_line(&w.read(asset2).unwrap(),second)}]);
        review["assessments"][1]["applies_decisions"] = json!([meta["id"]]);
        if keep {
            review["assessments"][2]["evidence"] =
                json!([{"path":asset,"line":fixture_line(&w.read(&asset).unwrap(),decision)}]);
            review["assessments"][2]["applies_decisions"] = json!([question_id]);
        }
        if protocol == Protocol::Responses {
            review["decision_impact"] = Value::Null;
            review["assessments"][0]["applies_decisions"] = Value::Null;
        }
        link_decision_dependencies(&w, &mut proposal, &mut review);
        queue.lock().unwrap().extend([
            reply("", vec![call(0, "revision-three", "write_draft", proposal)]),
            reply(
                "",
                vec![call(0, "third-review", "submit_grounding_review", review)],
            ),
        ]);
        let preview = fixture
            .chat(
                &[
                    "--decision-draft",
                    "revise",
                    meta["id"].as_str().unwrap(),
                    brd,
                ],
                true,
            )
            .await;
        assert_eq!(preview["task"]["parent_id"], task["id"]);
        let end = fixture
            .chat(
                &[
                    "--apply-draft",
                    preview["pending"]["preview_id"].as_str().unwrap(),
                ],
                true,
            )
            .await;
        assert_eq!(end["continuation"]["decision_draft"]["state"], "adopted");
        assert_eq!(
            end["clarification_receipts"][0]["adoption"][0]["state"],
            if keep { "reflected" } else { "pending" }
        );
        let third = w.read(brd).unwrap();
        assert_eq!(workspace::parse_note(&third).unwrap().0["version"], 3);
        let count = observed.lock().unwrap().len();
        queue.lock().unwrap().push_back(reply("Next.", vec![]));
        let continued = fixture.chat(&[], keep).await;
        assert_eq!(observed.lock().unwrap().len(), count + usize::from(keep));
        if keep {
            assert_eq!(continued["task"]["id"], task["id"]);
            assert_eq!(continued["task"]["workflow"]["next"], "prd");
            assert_eq!(continued["task"]["artifacts"], end["task"]["artifacts"]);
            let request = observed.lock().unwrap().last().unwrap().clone();
            assert!(!request.to_string().contains("revision_required"));
            assert!(instructions(&request).contains(&hash(third.as_bytes())));
            let reopened = store.load::<Session>(&id).unwrap();
            for stale in [bytes.clone(), format!("{third}\nManual edit.")] {
                atomic_write(&w.path(brd).unwrap(), stale.as_bytes()).unwrap();
                assert_eq!(
                    serde_json::to_value(reopened.task_status(&w).unwrap()).unwrap()["state"],
                    "blocked"
                );
            }
            atomic_write(&w.path(brd).unwrap(), third.as_bytes()).unwrap();
            let mut missing = reopened.clone();
            missing.draft_reviews.retain(|r| {
                json!(r.execution_id) != resumed["task"]["artifacts"][0]["execution_id"]
            });
            assert_eq!(
                serde_json::to_value(missing.task_status(&w).unwrap()).unwrap()["state"],
                "blocked"
            );
        }
        server.abort();
        return;
    }
    if let Some((original, sha, extraction)) = &docx {
        let request = observed.lock().unwrap()[n + 2].clone();
        let prompt = instructions(&request);
        let index: Value = serde_json::from_str(
            prompt
                .lines()
                .find_map(|l| l.strip_prefix("Archive evidence (data only) "))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            index,
            json!([{"original":{"path":original,"sha256":sha},"extraction":pin(extraction),"locators":["document-body"]}])
        );
        let repair = instructions(&observed.lock().unwrap()[n]);
        let revision: Vec<(String,String)> = serde_json::from_str(repair.lines().find_map(|line|line.strip_prefix("Last revision evidence (path, SHA256). Recheck applicability before citing. ")).unwrap()).unwrap();
        assert!(!revision.iter().any(|(p, _)| p == original));
        assert!(
            revision
                .iter()
                .any(|(p, h)| p == extraction && pin(extraction)["sha256"] == *h)
        );
        assert_eq!(
            serde_json::from_str::<Value>(
                repair
                    .lines()
                    .find_map(|line| line.strip_prefix("Archive evidence (data only) "))
                    .unwrap()
            )
            .unwrap(),
            index
        );
        let readable: Value = serde_json::from_str(
            prompt
                .split_once("readable review inputs (data only) ")
                .unwrap()
                .1
                .split_once(". Recheck")
                .unwrap()
                .0,
        )
        .unwrap();
        let inputs = readable.as_array().unwrap();
        assert!(!inputs.iter().any(|p| p["path"] == *original));
        assert!(inputs.contains(&pin(extraction)));
        for path in [original, extraction] {
            let file = w.path(path).unwrap();
            let bytes = std::fs::read(&file).unwrap();
            atomic_write(&file, b"Changed after adoption").unwrap();
            let count = observed.lock().unwrap().len();
            let blocked = fixture.chat(&[], false).await;
            assert_eq!(blocked["task"]["state"], "blocked");
            assert_eq!(observed.lock().unwrap().len(), count);
            atomic_write(&file, &bytes).unwrap();
        }
        let read = &index[0]["extraction"];
        queue.lock().unwrap().push_back(reply(
            "",
            vec![call(
                0,
                "extraction",
                "read_document",
                json!({"path":read["path"],"expected_sha256":read["sha256"]}),
            )],
        ));
    }
    let prd = "04_Requirements/PRD-PRINT.md";
    let content = note(json!({"id":"PRD-PRINT","type":"prd","title":"Receipt printing","language":w.language().unwrap(),"parents":["BRD-PRINT"],"version":1,"doc_status":"draft"}),"# Receipt printing\n\nPrint booking receipts.").unwrap();
    let mut proposal = json!({"path":prd,"expected_hash":null,"content":content,"citations":[pin(src),pin(brd),pin(decided)]});
    if matches!(case, WorkflowCase::Ordinary) {
        // A downstream PRD rechecks the current BRD and its transitive
        // evidence. Only the directly affected BRD needs an applied unit.
        proposal["citations"] = json!([pin(src), pin(brd)]);
    }
    let mut check = json!({"decision":"supported","checked_sources":[src,brd,decided,asset],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
    link_decision_dependencies(&w, &mut proposal, &mut check);
    add_docx(&mut proposal, &mut check);
    if protocol == Protocol::Responses {
        check["decision_impact"] = Value::Null;
        for unit in check["assessments"].as_array_mut().unwrap() {
            unit["applies_decisions"] = Value::Null;
        }
    }
    if preview_parent {
        let mut previous = preview_id.to_owned();
        for (kind, target) in [("prd", prd), ("plan", "09_Operations/PLAN-PRINT.md")] {
            let mut args = proposal.clone();
            if kind == "plan" {
                args["path"] = json!(target);
                args["content"] = json!(
                    content
                        .replace("PRD-PRINT", "PLAN-PRINT")
                        .replace("\"prd\"", "\"plan\"")
                );
            }
            let count = observed.lock().unwrap().len();
            queue.lock().unwrap().extend([
                reply("", vec![call(0, kind, "write_draft", args)]),
                reply(
                    "",
                    vec![call(0, "check", "submit_grounding_review", check.clone())],
                ),
                reply("Saved.", vec![]),
            ]);
            let paused = fixture.chat(&[], true).await;
            assert_eq!(paused["task"]["id"], task["id"]);
            assert!(!w.path(target).unwrap().exists());
            let token = paused["pending"]["preview_id"].as_str().unwrap();
            assert_ne!(token, previous);
            fixture.chat(&["--apply-draft", &previous], false).await;
            assert!(!w.path(target).unwrap().exists());
            assert_eq!(observed.lock().unwrap().len(), count + 2);
            let candidate = store
                .load::<Session>(&id)
                .unwrap()
                .draft_reviews
                .last()
                .unwrap()
                .packet
                .candidate
                .clone();
            let saved = fixture.chat(&["--apply-draft", token], true).await;
            assert_eq!(saved["task"]["id"], task["id"]);
            assert_eq!(w.read(target).unwrap(), candidate);
            assert_eq!(
                saved["task"]["artifacts"]
                    .as_array()
                    .unwrap()
                    .last()
                    .unwrap()["sha256"],
                pin(target)["sha256"]
            );
            previous = token.to_owned();
        }
        server.abort();
        return;
    }
    queue.lock().unwrap().extend([
        reply("", vec![call(0, "prd", "write_draft", proposal)]),
        reply(
            "",
            vec![call(0, "check-prd", "submit_grounding_review", check)],
        ),
        reply("PRD drafted.", vec![]),
    ]);
    let proposed = fixture.chat(&[], true).await;
    assert_eq!(proposed["task"]["id"], task["id"]);
    assert!(proposed["pending"]["preview_id"].is_null());
    assert_eq!(
        workspace::parse_note(&w.read(prd).unwrap()).unwrap().0["version"],
        1
    );
    let saved = proposed;
    if short {
        assert_eq!(saved["task"]["state"], "done", "{}", saved["task"]);
        assert!(saved["task"]["workflow"]["next"].is_null());
    } else {
        assert_eq!(saved["task"]["state"], "active");
        assert_eq!(
            saved["task"]["workflow"]["next"], "requirement",
            "{}",
            saved["task"]
        );
    }
    assert_eq!(saved["task"]["artifacts"][1]["sha256"], pin(prd)["sha256"]);
    assert_eq!(w.read(brd).unwrap(), bytes);
    if let Some((_, _, extraction)) = &docx {
        assert_eq!(saved["task"]["workflow"]["verified"], json!(["brd", "prd"]));
        let requests = observed.lock().unwrap();
        let request = &requests[n + 5];
        let rows = if protocol == Protocol::Responses {
            &request["input"]
        } else {
            &request["messages"]
        };
        let result = rows.as_array().unwrap().last().unwrap();
        assert!(result["call_id"] == "extraction" || result["tool_call_id"] == "extraction");
        let data: Value = serde_json::from_str(
            result["output"]
                .as_str()
                .or_else(|| result["content"].as_str())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(data["content"], w.read(extraction).unwrap());
        assert_eq!(data["sha256"], pin(extraction)["sha256"]);
        assert!(
            data["content"]
                .as_str()
                .unwrap()
                .contains("Keep the booking number.")
        );
        server.abort();
        return;
    }
    if !short {
        let req = "04_Requirements/REQ-PRINT.md";
        let ask = json!({"question":"Where can QA obtain an old booking?", "body":"A sample is needed for execution.","blocking_scope":"records","decision_impact":"decision","affected_paths":[req]});
        queue.lock().unwrap().push_back(reply(
            "",
            vec![call(0, "ask-sample", "ask_clarification", ask)],
        ));
        fixture.chat(&[], true).await;
        let session = store.load::<Session>(&id).unwrap();
        let q = &session.questions[1].path;
        let original = w.read(q).unwrap();
        let cmd = [
            "questions",
            "execution-scope",
            q,
            "--target",
            req,
            "--evidence",
            src,
        ];
        let bin = env!("CARGO_BIN_EXE_pm-agent");
        let preview = tokio::process::Command::new(bin)
            .arg("--vault")
            .arg(&w.root)
            .args(cmd)
            .output()
            .await
            .unwrap();
        assert!(
            preview.status.success(),
            "{}",
            String::from_utf8_lossy(&preview.stderr)
        );
        let preview: Value = serde_json::from_slice(&preview.stdout).unwrap();
        let confirmed = std::process::Command::new("python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/reviews/execution_scope_pty.py"
            ))
            .arg(bin)
            .arg("--vault")
            .arg(&w.root)
            .args(cmd)
            .args(["--expect", preview["review_sha256"].as_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            confirmed.status.success(),
            "{}",
            String::from_utf8_lossy(&confirmed.stderr)
        );
        let content=note(json!({"id":"REQ-PRINT","type":"requirement","requirement_kind":"FR","title":"Receipt printing","language":w.language().unwrap(),"parents":["PRD-PRINT"],"version":1,"doc_status":"draft"}),"# Receipt printing\n\nPrint booking receipts.").unwrap();
        let mut proposal = json!({"path":req,"expected_hash":null,"content":content,"citations":[pin(src),pin(prd),pin(brd),pin(decided)]});
        let mut check = json!({"decision":"supported","checked_sources":[src,prd,brd,decided,asset],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
        link_decision_dependencies(&w, &mut proposal, &mut check);
        if protocol == Protocol::Responses {
            check["decision_impact"] = Value::Null;
            for unit in check["assessments"].as_array_mut().unwrap() {
                unit["applies_decisions"] = Value::Null;
            }
        }
        queue.lock().unwrap().extend([
            reply("", vec![call(0, "design", "write_draft", proposal)]),
            reply(
                "",
                vec![call(0, "design-review", "submit_grounding_review", check)],
            ),
            reply("Designed only.", vec![]),
        ]);
        let saved = fixture.chat(&["--independent"], true).await;
        assert!(w.path(req).unwrap().exists(), "{saved}");
        assert_eq!(w.read(q).unwrap(), original);
        assert_eq!(
            saved["task"]["workflow"]["next"], "pbi",
            "{}",
            saved["task"]
        );
        assert_eq!(
            saved["task"]["workflow"]["verified"],
            json!(["brd", "prd", "requirement"])
        );
        assert_eq!(saved["task"]["state"], "waiting_for_answer");
        assert!(
            !pm_agent::clarification::blockers(&w, req, None, &[])
                .unwrap()
                .is_empty()
        );
        let reopened = store.load::<Session>(&id).unwrap();
        atomic_write(
            &w.path(q).unwrap(),
            format!("{original}\nChanged scope.").as_bytes(),
        )
        .unwrap();
        let stale = serde_json::to_value(reopened.task_status(&w).unwrap()).unwrap();
        assert_eq!(stale["workflow"]["next"], "requirement");
        atomic_write(&w.path(q).unwrap(), original.as_bytes()).unwrap();
        atomic_write(&w.path(src).unwrap(), b"Replaced original.").unwrap();
        let stale = serde_json::to_value(reopened.task_status(&w).unwrap()).unwrap();
        assert!(
            !stale["workflow"]["verified"]
                .as_array()
                .unwrap()
                .contains(&json!("requirement"))
        );
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
    }
    // After handoff the archived selection must still match the current
    // execution. An external edit also revokes a completed short checklist.
    atomic_write(
        &w.path(brd).unwrap(),
        format!("{bytes}\nExternal change.").as_bytes(),
    )
    .unwrap();
    let stale = store.load::<Session>(&id).unwrap().task_status(&w).unwrap();
    let stale = serde_json::to_value(stale).unwrap();
    assert_eq!(stale["state"], "blocked");
    assert_eq!(stale["artifacts"][1]["sha256"], pin(prd)["sha256"]);
    assert!(
        !stale["workflow"]["verified"]
            .as_array()
            .unwrap()
            .contains(&json!("prd"))
    );
    atomic_write(&w.path(brd).unwrap(), bytes.as_bytes()).unwrap();
    queue.lock().unwrap().push_back(reply("New work.", vec![]));
    let other = fixture
        .chat(&["Summarize an unrelated inventory."], true)
        .await;
    assert_ne!(other["task"]["id"], task["id"]);
    assert!(other["task"].get("workflow").is_none());
    assert_eq!(other["task"]["artifacts"], json!([]));
    let new_task = instructions(observed.lock().unwrap().last().unwrap());
    assert!(!new_task.contains("Completed draft exchanges"));
    assert!(!new_task.contains("Deliver receipt printing"));
    server.abort();
}

#[tokio::test]
async fn decision_draft_full_mode_preserves_material_question() {
    brownfield_in_mode(Protocol::ChatCompletions, Some(true), false).await;
}

async fn check_brownfield(protocol: Protocol, selected_review: Option<bool>) {
    brownfield_in_mode(protocol, selected_review, true).await;
}

async fn brownfield_in_mode(protocol: Protocol, selected_review: Option<bool>, focused: bool) {
    let selected = selected_review.is_some();
    let reply = |text: &str, calls| fixture_reply(&protocol, text, calls);
    let (_dir, w) = fixture();
    if focused {
        delivery_focus(&w);
    }
    assert_eq!(w.delivery_focused().unwrap(), focused);
    let brd = "04_Requirements/BRD-PRINT.md";
    let draft = |body: &str| {
        note(json!({"id":"BRD-PRINT","type":"brd","language":w.language().unwrap(),"version":1,"doc_status":"draft","title":"Receipt printing"}), &format!("# Receipt printing\n\n{body}")).unwrap()
    };
    let original = draft("Legacy receipt policy undecided.");
    if !selected {
        atomic_write(&w.path(brd).unwrap(), original.as_bytes()).unwrap();
    }
    let ask = |title: &str, path: &str| json!({"question":title,"body":"Affects receipt delivery.","blocking_scope":"records","decision_impact":"decision","affected_paths":[path]});
    let mut first = ask("B-Q1: How should legacy receipts print?", brd);
    first["related"] = json!([
        ask("Which QA environment?", "09_Operations/PLAN-QA.md"),
        ask("Which release window?", "09_Operations/PLAN-RELEASE.md")
    ]);
    let (url, queue, observed, server) = server(vec![reply(
        "",
        vec![call(0, "both", "ask_clarification", first)],
    )])
    .await;
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, protocol.clone()))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let run = |args: Vec<&str>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .arg("chat")
            .args(args);
        async move {
            let o = cmd.output().await.unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8(o.stdout).unwrap()
        }
    };
    run(vec!["Review receipt printing."]).await;
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let start = store.load::<Session>(&id).unwrap();
    {
        let requests = observed.lock().unwrap();
        let ask = requests[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.get("function").unwrap_or(t))
            .find(|t| t["name"] == "ask_clarification")
            .unwrap();
        let fields = &ask["parameters"]["properties"];
        for props in [fields, &fields["related"]["items"]["properties"]] {
            let rule = props["affected_paths"]["description"].as_str().unwrap();
            assert!(
                rule.contains("existing or planned records")
                    && rule.contains("PRD-, REQ-, PBI-, TC- or PLAN-")
            );
        }
    }
    let decided = &start.questions[0].path;
    let held = &start.questions[1].path;
    let before = w.read(held).unwrap();
    let release = &start.questions[2].path;
    let release_before = w.read(release).unwrap();

    let decision =
        "Print 未編號 for missing numbers without backfill. Leave numbered receipts unchanged.";
    for (q, answer, category, summary) in [
        (decided, decision, "decision", decision),
        (held, "QA pending", "deferred", "Pending"),
        (release, "Release pending", "deferred", "Pending"),
    ] {
        queue.lock().unwrap().extend([
            reply(
                "",
                vec![call(
                    0,
                    category,
                    "resolve_clarification",
                    json!({"path":q,"disposition":category,"resolution":summary}),
                )],
            ),
            reply("Recorded.", vec![]),
        ]);
        run(vec!["--session", &id, "--answer", q, answer]).await;
    }
    let preview = run(vec!["--session", &id, "--finish-grilling"]).await;
    assert!(
        preview.contains(decision) && preview.contains("Deferred"),
        "{preview}"
    );
    run(vec![
        "--session",
        &id,
        "--finish-grilling",
        preview.split_whitespace().last().unwrap(),
    ])
    .await;
    let asset = workspace::parse_note(&w.read(decided).unwrap()).unwrap().0["answer_path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(w.read(&asset).unwrap().matches("<!-- decision:").count(), 1);
    assert_eq!(w.read(held).unwrap(), before);

    let observe = || async {
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(["eval", "observe", "--case", "brownfield", "--fixed"])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["semantic_review"], "not_run");
        report["questions"].clone()
    };
    let initial = observe().await;
    assert_eq!(initial[0]["state"], "published", "{initial}");
    assert_eq!(initial[0]["adoption"][0]["path"], brd);
    assert_eq!(initial[0]["adoption"][0]["state"], "pending");
    if !selected {
        assert_eq!(w.read(brd).unwrap(), original);
    }
    assert_eq!(initial[0]["adoption"][0]["cited"], false);
    let src = "01_Sources/Assets/receipt-brief.md";
    let fact = "Print booking receipts.";
    atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
    let pin = |path: &str| json!({"path":path,"sha256":hash(w.read(path).unwrap().as_bytes())});
    let question_id = workspace::parse_note(&w.read(decided).unwrap()).unwrap().0["id"].clone();
    // A grounded quotation without a whole-decision judgment also stays pending.
    for (quotes, applied) in [(false, false), (true, false), (true, true)] {
        if selected && (!quotes || Some(applied) != selected_review) {
            continue;
        }
        let body = if applied {
            decision
        } else if quotes {
            "For missing numbers print 未編號."
        } else {
            "Print booking receipts.\n\nPolicy for old receipts remains undecided."
        };
        let candidate = draft(body);
        let args = json!({"path":brd,"expected_hash":if selected {Value::Null}else{pin(brd)["sha256"].clone()},"content":candidate,"citations":[pin(src),pin(decided)]});
        let mut review = json!({"decision":"supported","checked_sources":[src,decided,asset],"assessments":assessment_values(&candidate,src,fact),"findings":[],"question":"","body":""});
        if quotes {
            review["assessments"][1]["evidence"] =
                json!([{"path":asset,"line":fixture_line(&w.read(&asset).unwrap(),decision)}]);
            if applied {
                review["assessments"][1]["applies_decisions"] = json!([question_id]);
            }
        } else {
            review["assessments"][2] = json!({"unit_id":3,"classification":"unknown","rationale":"Legacy policy is still open in this draft.","evidence":[]});
        }
        if protocol == Protocol::Responses {
            review["decision_impact"] = Value::Null;
            for assessment in review["assessments"].as_array_mut().unwrap() {
                assessment
                    .as_object_mut()
                    .unwrap()
                    .entry("applies_decisions")
                    .or_insert(Value::Null);
            }
        }
        if selected {
            let fixture = DecisionFixture {
                w: &w,
                session: &id,
                q: decided,
                queue: &queue,
                observed: &observed,
            };
            if protocol == Protocol::Responses {
                fixture
                    .confirm_once(protocol, args, review, "adopted")
                    .await;
            } else {
                fixture.attempt(args, review, applied).await;
            }
            server.abort();
            return;
        }
        queue.lock().unwrap().extend([
            reply("", vec![call(0, "edit", "write_draft", args)]),
            reply(
                "",
                vec![call(0, "check", "submit_grounding_review", review)],
            ),
            reply("Draft saved.", vec![]),
        ]);
        let output = run(vec!["--session", &id, "--independent", "--json"]).await;
        let last: Value = serde_json::from_str(output.lines().last().unwrap()).unwrap();
        let rows = observe().await;
        eprintln!("B-Q1 {}", last["clarification_receipts"][0]["adoption"][0]);
        let row = &rows[0]["adoption"][0];
        assert_eq!(last["clarification_receipts"][0]["adoption"][0], *row);
        assert_eq!(row["sha256"], pin(brd)["sha256"]);
        assert_eq!(row["cited"], true);
        assert_eq!(row["state"], if applied { "reflected" } else { "pending" });
        assert_eq!(row["review"].is_object(), applied);
        if applied {
            assert_eq!(row["review"]["kind"], "automated_model_review");
            assert_eq!(row["review"]["unit_id"], 2);
        }
        assert_eq!(rows[1]["state"], "held");
        assert_eq!(rows[2]["state"], "held");
        assert_eq!(w.read(release).unwrap(), release_before);
        assert_eq!(w.read(held).unwrap(), before);
        assert!(w.read(brd).unwrap().contains(body));
    }
    if protocol == Protocol::Responses {
        let requests = observed.lock().unwrap();
        let tool = &requests
            .iter()
            .rev()
            .find(|r| r["tools"][0]["name"] == "submit_grounding_review")
            .unwrap()["tools"][0];
        assert_eq!(tool["strict"], true);
        check_strict_schema(&tool["parameters"]);
        let ids = &tool["parameters"]["properties"]["assessments"]["items"]["properties"]["applies_decisions"]
            ["anyOf"][0]["items"]["enum"];
        assert_eq!(ids, &json!([question_id]));
        let session = store.load::<Session>(&id).unwrap();
        let observation = session.draft_reviews.last().unwrap();
        assert_eq!(
            observation.packet.fingerprint().unwrap(),
            observation.packet_sha256
        );
        assert!(
            observation.response.as_ref().unwrap()["calls"][0]["arguments"]
                .as_str()
                .unwrap()
                .contains("\"applies_decisions\":null")
        );
    }
    let saved = w.read(brd).unwrap();
    assert_eq!(
        workspace::parse_note(&saved).unwrap().0["doc_status"],
        "draft"
    );
    atomic_write(
        &w.path(brd).unwrap(),
        format!("{saved}\nChanged.").as_bytes(),
    )
    .unwrap();
    assert_eq!(observe().await[0]["adoption"][0]["state"], "pending");
    atomic_write(&w.path(brd).unwrap(), saved.as_bytes()).unwrap();
    atomic_write(&w.path(src).unwrap(), b"Changed source.").unwrap();
    let stale = observe().await;
    assert_eq!(stale[0]["state"], "published");
    assert_eq!(stale[0]["adoption"][0]["state"], "pending");
    atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
    atomic_write(&w.path(&asset).unwrap(), b"Changed decision.").unwrap();
    assert_eq!(observe().await[0]["state"], "stale_or_changed");
    server.abort();
}

fn evidence_result(s: &Session, id: &str) -> Value {
    let item = s
        .history
        .iter()
        .find(|item| {
            item["tool_call_id"] == id
                || (item["type"] == "function_call_output" && item["call_id"] == id)
        })
        .unwrap();
    serde_json::from_str::<Value>(
        item["output"]
            .as_str()
            .or_else(|| item["content"].as_str())
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn first_evidence_citations_support_a_draft_before_a_local_decision() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        delivery_focus(&w);
        let src = "01_Sources/Assets/signup.md";
        let fact = "Residents can register for classes.";
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        register_fixture_source(&w, src);
        let evd = "01_Sources/Evidence/EVD-ENTRY.md";
        let target = "04_Requirements/BRD-ENTRY.md";
        let tool = |id, name, args| fixture_reply(&protocol, "", vec![call(0, id, name, args)]);
        let read = |id, path| tool(id, "read_document", json!({"path":path}));
        let (url,queue,wire,server)=server(vec![
            read("source",src),
            tool("claim","pm",json!({"command":"evidence","args":["--id","EVD-ENTRY","--source","SRC-REG","--locator","line 1","--claim",fact]})),
            read("verify",evd),
            fixture_reply(&protocol,"Evidence inspected.",vec![])
        ]).await;
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&config(url, protocol.clone()))
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let out = json_chat(&w)
            .arg("Plan signup.\nDeliverables: BRD -> PLAN")
            .output()
            .await
            .unwrap();
        let first = chat_json_output(out, 0, "completed");
        let sid = first.last().unwrap()["session_id"].as_str().unwrap();
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let load = || store.load::<Session>(sid).unwrap();
        let result = |id: &str| evidence_result(&load(), id);
        let hints = result("claim")["draft_evidence"].clone();
        assert_eq!(hints["id"], "EVD-ENTRY");
        assert_eq!(hints, result("verify")["draft_evidence"]);
        let pins = hints["citations"].clone();
        assert_eq!(
            pins,
            json!([{"path":evd,"sha256":hash(w.read(evd).unwrap().as_bytes())},{"path":src,"sha256":hash(fact.as_bytes())}])
        );
        assert!(
            wire.lock().unwrap()[2]
                .to_string()
                .contains("draft_evidence")
        );
        let content=note(json!({"id":"BRD-ENTRY","type":"brd","language":"en","title":"Registration","doc_status":"draft","evidence":["EVD-ENTRY"]}),&format!("# Registration\n\n{fact}\nWaitlist order is undecided.")).unwrap();
        let mut review = json!({"decision":"supported","checked_sources":[evd,src],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
        review["assessments"][2] = json!({"unit_id":3,"classification":"unknown","rationale":"Independent open decision.","evidence":[]});
        if protocol == Protocol::Responses {
            review["decision_impact"] = Value::Null;
        }
        queue.lock().unwrap().extend([
            tool("draft","write_draft",json!({"path":target,"expected_hash":null,"content":content,"citations":pins})),
            tool("review","submit_grounding_review",review),
            tool("order","ask_clarification",json!({"question":"What ordering should the waitlist use?","body":"Ordering affects the next phase.","decision_impact":"decision","blocking_scope":"records","affected_paths":["09_Operations/PLAN-ENTRY.md"]}))
        ]);
        let out = json_chat(&w)
            .args(["--session", sid])
            .output()
            .await
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        let s = load();
        assert_eq!(s.status, Status::WaitingClarification);
        assert_eq!(s.questions.len(), 1);
        assert_eq!(s.draft_reviews.len(), 1);
        assert!(w.read(target).unwrap().contains("undecided"));
        let calls = store.calls(sid).unwrap();
        assert_eq!(calls.iter().filter(|c| c.name == "write_draft").count(), 1);
        assert_eq!(calls.last().unwrap().name, "ask_clarification");
        let requests = wire.lock().unwrap();
        assert!(
            requests[0]
                .to_string()
                .contains("separate write_draft turn")
        );
        assert!(requests[5].to_string().contains("independent scope"));
        server.abort();
    }
}

#[tokio::test]
async fn draft_evidence_omits_unread_stale_and_ambiguous_inputs() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let src = "01_Sources/Assets/brief.md";
        let fact = "Show the existing code.";
        atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
        let evd = fixture_evidence(&w, src, fact).await;
        let claim = w.read(evd).unwrap();
        let read = |id, path| {
            fixture_reply(
                &protocol,
                "",
                vec![call(0, id, "read_document", json!({"path":path}))],
            )
        };
        let (url, queue, _, server) = server(vec![]).await;
        let cfg = config(url, protocol.clone());
        let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "workflow").unwrap();
        for case in ["unread", "invalid-metadata", "stale", "duplicate"] {
            match case {
                "invalid-metadata" => {
                    let (mut metadata, body) = workspace::parse_note(&claim).unwrap();
                    metadata["locator"] = Value::Null;
                    atomic_write(
                        &w.path(evd).unwrap(),
                        note(metadata, &body).unwrap().as_bytes(),
                    )
                    .unwrap();
                }
                "stale" => {
                    atomic_write(&w.path(evd).unwrap(), claim.as_bytes()).unwrap();
                    atomic_write(&w.path(src).unwrap(), b"Changed").unwrap();
                }
                "duplicate" => {
                    atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
                    atomic_write(
                        &w.path("01_Sources/Evidence/Other.md").unwrap(),
                        claim.as_bytes(),
                    )
                    .unwrap();
                }
                _ => (),
            }
            if case != "unread" {
                queue.lock().unwrap().push_back(read("original", src));
            }
            queue.lock().unwrap().extend([
                read(case, evd),
                fixture_reply(&protocol, "Inspected.", vec![]),
            ]);
            rt.input(&mut s, "Inspect evidence.").unwrap();
            rt.run(&mut s, None, &events().0, &CancellationToken::new())
                .await
                .unwrap();
            let result = s
                .history
                .iter()
                .find(|item| {
                    item["tool_call_id"] == case
                        || (item["type"] == "function_call_output" && item["call_id"] == case)
                })
                .unwrap();
            assert!(result.to_string().contains("EVD-REG"));
            assert!(!result.to_string().contains("draft_evidence"));
        }
        server.abort();
    }
}

#[tokio::test]
async fn evd_preflight_ordinary_brd() {
    check_evd_preflight(false).await;
}

#[tokio::test]
async fn evd_preflight_provisional_brd() {
    check_evd_preflight(true).await;
}

async fn check_evd_preflight(provisional: bool) {
    let (_dir, w) = fixture();
    let path = "04_Requirements/BRD-CLASS.md";
    let src = "01_Sources/Assets/grounding.txt";
    let facts = "Record the enrollment number.";
    let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
    atomic_write(&w.path(src).unwrap(), facts.as_bytes()).unwrap();
    let source=note(json!({"type":"source","id":"SRC-CLASS","title":"Class","asset":src,"sha256":pin(src)["sha256"]}),"# Class").unwrap();
    atomic_write(
        &w.path("01_Sources/Notes/SRC-CLASS.md").unwrap(),
        source.as_bytes(),
    )
    .unwrap();
    let mut evidence = vec![];
    for n in 1..=5 {
        let id = format!("EVD-CLASS-{n:03}");
        let args = [
            "--id",
            &id,
            "--source",
            "SRC-CLASS",
            "--locator",
            "line 1",
            "--claim",
            facts,
        ]
        .map(String::from);
        let result = tools::run_pm(&w, "evidence", &args).await.unwrap();
        assert_eq!(result["successful"], true, "{result}");
        evidence.push(pin(&format!("01_Sources/Evidence/{id}.md")));
    }
    let renamed = "01_Sources/Evidence/Enrollment note.md";
    std::fs::rename(
        w.path(evidence[4]["path"].as_str().unwrap()).unwrap(),
        w.path(renamed).unwrap(),
    )
    .unwrap();
    evidence[4] = pin(renamed);
    let with_pins = |id: &str, refs: Value, citations: Value| {
        let content=note(json!({"id":"BRD-CLASS","type":"brd","title":"Class","doc_status":"draft","language":w.language().unwrap(),"evidence":refs}),&format!("# Class\n\n{facts}")).unwrap();

        call(
            0,
            id,
            "write_draft",
            json!({"path":path,"content":content,"expected_hash":null,"citations":citations}),
        )
    };
    let draft = |id: &str, refs: Value, pins: &[Value]| {
        let mut citations = vec![pin(src)];
        citations.extend_from_slice(pins);
        with_pins(id, refs, Value::Array(citations))
    };
    let refs = json!([
        "[[EVD-CLASS-001]]",
        "EVD-CLASS-002",
        "01_Sources/Evidence/EVD-CLASS-003.md",
        "[[EVD-CLASS-004|four]]"
    ]);
    let (url, queue, requests, server) = server(vec![]).await;
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let cli = |args: Vec<&str>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .arg("chat")
            .args(args);
        async move {
            let o = cmd.output().await.unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
    };
    if provisional {
        queue.lock().unwrap().extend([
            chat("", vec![draft("initial", json!([]), &[])]),
            rejected_review(2),
        ]);
        cli(vec!["Review the BRD."]).await;
    }
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let resume = |id| {
        vec![
            "--session",
            id,
            if provisional {
                "--independent"
            } else {
                "Continue the BRD."
            },
        ]
    };
    let mut stale = evidence[..4].to_vec();
    stale[0]["sha256"] = json!("0".repeat(64));
    let outside = "01_Sources/Assets/EVD-OUTSIDE.md";
    atomic_write(
        &w.path(outside).unwrap(),
        w.read(evidence[4]["path"].as_str().unwrap())
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    // The short name is ambiguous, but the explicit path still identifies the claim.
    atomic_write(
        &w.path("01_Sources/Notes/Enrollment note.md").unwrap(),
        note(
            json!({"type":"reference","title":"Unrelated"}),
            "# Unrelated",
        )
        .unwrap()
        .as_bytes(),
    )
    .unwrap();
    let hidden = "01_Sources/Assets/.private.txt";
    atomic_write(&w.path(hidden).unwrap(), b"Hidden fixture").unwrap();
    let hidden_source=note(json!({"type":"source","id":"SRC-HIDDEN","title":"Private","asset":hidden,"sha256":pin(hidden)["sha256"]}),"# Private").unwrap();
    atomic_write(
        &w.path("01_Sources/Notes/SRC-HIDDEN.md").unwrap(),
        hidden_source.as_bytes(),
    )
    .unwrap();
    let mut bad_pins = vec![pin(src)];
    for (id, source, digest) in [
        ("EVD-HIDDEN", "SRC-HIDDEN", pin(hidden)["sha256"].clone()),
        ("EVD-OLD", "SRC-CLASS", json!("a".repeat(64))),
    ] {
        let claim=note(json!({"type":"evidence","id":id,"title":"Claim","source_id":source,"source_sha256":digest}),"# Claim").unwrap();
        let file = format!("01_Sources/Evidence/{id}.md");
        atomic_write(&w.path(&file).unwrap(), claim.as_bytes()).unwrap();
        bad_pins.push(pin(&file));
    }
    let mut stale_asset = evidence[..4].to_vec();
    stale_asset.push(json!({"path":src,"sha256":"0".repeat(64)}));
    let count = requests.lock().unwrap().len();
    queue.lock().unwrap().extend([
        chat("", vec![draft("missing", refs.clone(), &[])]),
        chat("", vec![draft("partial", refs.clone(), &evidence[..2])]),
        chat("", vec![draft("mixed", refs.clone(), &stale[..2])]),
        chat(
            "",
            vec![draft(
                "invalid",
                json!([
                    outside,
                    "SRC-CLASS",
                    path,
                    "EVD-CLASS-001",
                    "[[EVD-CLASS-001]]",
                    "Enrollment note",
                    42
                ]),
                &[],
            )],
        ),
        chat("", vec![draft("stale", refs.clone(), &stale)]),
        chat(
            "",
            vec![with_pins("no-original", refs.clone(), json!(evidence[..4]))],
        ),
        chat(
            "",
            vec![with_pins(
                "stale-original",
                refs.clone(),
                json!(stale_asset),
            )],
        ),
        chat(
            "",
            vec![with_pins("both", refs.clone(), json!(evidence[..1]))],
        ),
        chat(
            "",
            vec![draft(
                "renamed",
                json!(["EVD-CLASS-005"]),
                &[evidence[4].clone()],
            )],
        ),
        chat(
            "",
            vec![with_pins(
                "unverified",
                json!(["EVD-HIDDEN", "EVD-OLD", "[[EVD-OLD]]"]),
                json!(bad_pins[..2]),
            )],
        ),
        chat("Review the source pins.", vec![]),
    ]);
    if provisional {
        let id = store.sessions().unwrap()[0].0.clone();
        cli(vec!["--session", &id, "--independent"]).await;
    } else {
        cli(vec!["Draft the BRD."]).await;
    }
    let id = store.sessions().unwrap()[0].0.clone();
    let load = || store.load::<Session>(&id).unwrap();
    let before = load();
    assert_eq!(before.draft_reviews.len(), usize::from(provisional));
    assert_eq!(requests.lock().unwrap().len(), count + 11);
    assert!(!w.path(path).unwrap().exists() && before.draft_preview.is_none());
    let feedback = |key: &str| {
        let item = before
            .history
            .iter()
            .find(|m| m["role"] == "tool" && m["tool_call_id"] == key)
            .unwrap();
        serde_json::from_str::<Value>(item["content"].as_str().unwrap()).unwrap()
    };
    assert_eq!(
        feedback("missing")["missing_citations"],
        json!(evidence[..4])
    );
    assert_eq!(
        feedback("partial")["missing_citations"],
        json!(evidence[2..4])
    );
    assert_eq!(
        feedback("mixed")["missing_citations"],
        json!(evidence[2..4])
    );
    assert_eq!(feedback("mixed")["stale_citations"], json!(evidence[..1]));
    let invalid = feedback("invalid");
    assert_eq!(invalid["missing_citations"], json!(evidence[..1]));
    assert_eq!(invalid["invalid_evidence_indices"], json!([0, 1, 2, 5, 6]));
    assert!(
        !invalid
            .to_string()
            .contains(evidence[4]["sha256"].as_str().unwrap())
    );
    assert!(feedback("stale").get("missing_citations").is_none());
    let mismatch = |path: &str| {
        format!(
            "Source hash mismatch: {path}. Reread this source and review the draft against its current bytes."
        )
    };
    assert_eq!(
        feedback("stale")["error"],
        mismatch(evidence[0]["path"].as_str().unwrap())
    );
    assert_eq!(
        feedback("no-original")["missing_citations"],
        json!([pin(src)])
    );
    assert_eq!(feedback("stale-original")["error"], mismatch(src));
    assert_eq!(
        feedback("both")["missing_citations"],
        json!([evidence[1], evidence[2], evidence[3], pin(src)])
    );
    assert_eq!(feedback("renamed")["invalid_evidence_indices"], json!([0]));
    assert_eq!(
        feedback("renamed")["canonical_evidence_paths"],
        json!([{"index":0,"path":renamed}])
    );
    let unverified = feedback("unverified");
    assert_eq!(unverified["unverified_original_indices"], json!([0, 1]));
    assert_eq!(unverified["missing_citations"], json!([bad_pins[2]]));
    assert!(!unverified.to_string().contains(hidden));
    assert!(
        !unverified
            .to_string()
            .contains(pin(hidden)["sha256"].as_str().unwrap())
    );
    let pins = feedback("missing")["missing_citations"]
        .as_array()
        .unwrap()
        .clone();
    let mut checked = vec![json!(src)];
    checked.extend(pins.iter().map(|p| p["path"].clone()));
    let fixed = draft("fixed", refs, &pins);
    let args: Value =
        serde_json::from_str(fixed["function"]["arguments"].as_str().unwrap()).unwrap();
    let review = json!({"decision":"supported","checked_sources":checked,"assessments":assessment_values(args["content"].as_str().unwrap(),src,facts),"findings":[],"question":"","body":""});
    queue.lock().unwrap().extend([
        chat("", vec![fixed]),
        chat(
            "",
            vec![call(0, "review", "submit_grounding_review", review)],
        ),
        chat("Corrected.", vec![]),
    ]);
    cli(resume(&id)).await;
    let after = load();
    assert_eq!(after.draft_reviews.len(), before.draft_reviews.len() + 1);
    assert_eq!(after.draft_reviews.last().unwrap().packet.sources.len(), 5);
    assert_eq!(
        w.read(path).unwrap(),
        after.draft_reviews.last().unwrap().packet.candidate
    );
    assert_eq!(after.questions.len(), usize::from(provisional));
    server.abort();
}

// Allowlist the Responses Structured Outputs subset used by the reviewer.
// The canonical validator still enforces uniqueItems and string lengths.
fn check_strict_schema(node: &Value) {
    for key in node.as_object().unwrap().keys() {
        assert!(
            matches!(
                key.as_str(),
                "type"
                    | "properties"
                    | "required"
                    | "additionalProperties"
                    | "items"
                    | "minItems"
                    | "maxItems"
                    | "minimum"
                    | "maximum"
                    | "description"
                    | "enum"
                    | "anyOf"
            ),
            "{key}"
        );
    }
    if let Some(properties) = node["properties"].as_object() {
        assert_eq!(node["additionalProperties"], false);
        assert_eq!(
            node["required"],
            json!(properties.keys().collect::<Vec<_>>())
        );
        for child in properties.values() {
            check_strict_schema(child);
        }
    }
    if let Some(items) = node.get("items") {
        check_strict_schema(items);
    }
    if let Some(options) = node["anyOf"].as_array() {
        for child in options {
            check_strict_schema(child);
        }
    }
}

fn fixture_reply(protocol: &Protocol, text: &str, calls: Vec<Value>) -> String {
    if *protocol == Protocol::ChatCompletions {
        return chat(text, calls);
    }
    if calls.is_empty() {
        return response_items(json!([response_message(text)]));
    }
    response_items(Value::Array(calls.into_iter().map(|c|json!({"type":"function_call","call_id":c["id"],"name":c["function"]["name"],"arguments":c["function"]["arguments"]})).collect()))
}

#[tokio::test]
async fn strict_responses_clarification_and_provisional_revision() {
    for defect in [
        "none",
        "absent",
        "required_null",
        "unknown",
        "undeclared",
        "sources",
        "units",
        "empty",
    ] {
        let (_dir, w) = fixture();
        let mut args = grounding_args(&w, "Timeout is ten seconds.");
        args["path"] = json!("04_Requirements/BRD-GROUND.md");
        args["content"]=json!(note(json!({"type":"brd","id":"BRD-GROUND","title":"Timing","doc_status":"draft","language":w.language().unwrap()}),"# Timing\n\nTimeout is ten seconds.").unwrap());
        let mut review = json!({
            "decision":"needs_clarification","checked_sources":[1],
            "assessments":[{"unit_id":1,"classification":"structural","rationale":"Heading.","evidence":[]},{"unit_id":2,"classification":"needs_clarification","rationale":"Unknown.","evidence":[]}],
            "findings":[{"unit_id":2,"reason":"No timeout specified.","decision_impact":null,"question":null,"suggestion":null,"deferred_until":null}],
            "question":"Which timeout should be used?", "body":"The source does not specify the required timeout."
        });
        match defect {
            "absent" => {
                review["findings"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("suggestion");
            }
            "required_null" => review["question"] = Value::Null,
            "unknown" => review["findings"][0]["extra"] = Value::Null,
            "undeclared" => review["assessments"][0]["applies_decisions"] = Value::Null,
            "sources" => review["checked_sources"] = json!([1, 1]),
            "units" => review["assessments"][0]["unit_id"] = json!(2),
            "empty" => review["findings"][0]["reason"] = json!(""),
            _ => {}
        }
        let turn = |id: &str, name: &str, value: Value| {
            fixture_reply(&Protocol::Responses, "", vec![call(0, id, name, value)])
        };
        let (url, queue, requests, server) = server(vec![
            turn("first", "write_draft", args.clone()),
            turn("review", "submit_grounding_review", review.clone()),
        ])
        .await;
        let cfg = config(url, Protocol::Responses);
        let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "brd").unwrap();
        rt.input(&mut s, "Write the BRD.").unwrap();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(requests.lock().unwrap().len(), 2, "{defect}");
        let saved: Session = rt.store.load(&s.id).unwrap();
        assert_eq!(
            saved.draft_reviews[0].response.as_ref().unwrap()["calls"][0]["arguments"],
            review.to_string()
        );
        if defect == "none" {
            assert_eq!(s.status, Status::WaitingClarification, "{:?}", s.error);
            assert_eq!(s.questions.len(), 1);
            let question = &s.questions[0].path.clone();
            let before = w.read(question).unwrap();
            rt.continue_independent(&mut s).unwrap();
            queue.lock().unwrap().extend([
                turn("next", "write_draft", args.clone()),
                turn("again", "submit_grounding_review", review),
                response_items(json!([response_message("Pending.")])),
            ]);
            rt.run(&mut s, None, &events().0, &CancellationToken::new())
                .await
                .unwrap();
            assert_eq!(s.draft_reviews.len(), 2, "{:?}", s.error);
            assert_eq!(s.draft_reviews[1].state, "completed");
            assert!(s.history.iter().any(|m| m["type"] == "function_call_output"
                && m["output"].as_str().unwrap().contains("revision_required")));
            assert_eq!(s.questions.len(), 1);
            assert_eq!(w.read(question).unwrap(), before);
        } else {
            assert_eq!(s.status, Status::Failed, "{defect}");
            assert!(s.questions.is_empty() && saved.draft_reviews[0].review.is_none());
        }
        assert!(
            s.draft_preview.is_none() && !w.path(args["path"].as_str().unwrap()).unwrap().exists()
        );
        server.abort();
    }
}

#[tokio::test]
async fn strict_responses_schema_rejection_stops_without_fallback() {
    let (_dir, w) = fixture();
    let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let author = fixture_reply(
        &Protocol::Responses,
        "",
        vec![call(0, "draft", "write_draft", args.clone())],
    );
    let requests = Arc::new(Mutex::new(vec![]));
    let capture = requests.clone();
    let app = Router::new().route(
        "/v1/responses",
        post(move |Json(request): Json<Value>| {
            let mut seen = capture.lock().unwrap();
            seen.push(request);
            let first = seen.len() == 1;
            let author = author.clone();
            async move {
                if first {
                    ([("content-type", "text/event-stream")], author).into_response()
                } else {
                    (StatusCode::BAD_REQUEST, "sensitive-schema-body").into_response()
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = config(
        format!("http://{}/v1", listener.local_addr().unwrap()),
        Protocol::Responses,
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Write a draft.").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Failed);
    let message = s.error.unwrap();
    assert!(
        message.contains("400") && message.contains("strict_grounding_review = false"),
        "{message}"
    );
    assert!(!message.contains("sensitive-schema-body"));
    assert_eq!(requests.lock().unwrap().len(), 2);
    assert!(!w.path(args["path"].as_str().unwrap()).unwrap().exists());
    server.abort();
}

#[tokio::test]
async fn evd_preflight_checks_only_registered_originals_and_verified_transitive_pins() {
    let (_dir, w) = fixture();
    let _repo = capture_handler_evidence(&w).await;
    let claim = "01_Sources/Evidence/EVD-TEST.md";
    let (m, _) = workspace::parse_note(&w.read(claim).unwrap()).unwrap();
    let code = format!(
        "03_Systems/Snapshots/{}/files/src/handler.rs",
        m["snapshot_id"].as_str().unwrap()
    );
    let pin = |path: &str| json!({"path":path,"sha256":hash(w.read(path).unwrap().as_bytes())});
    let facts = "The handler returns true.";
    let input = "01_Sources/Assets/interview.txt";
    atomic_write(&w.path(input).unwrap(), facts.as_bytes()).unwrap();
    let imported = pm_agent::sources::ingest(&w, input).unwrap();
    let (source, _) =
        workspace::parse_note(imported["report"]["content"].as_str().unwrap()).unwrap();
    let asset = source["asset"].as_str().unwrap();
    // Older claims can name the registered source by ID alone.
    let legacy = "01_Sources/Evidence/EVD-LEGACY.md";
    atomic_write(&w.path(legacy).unwrap(),note(json!({"type":"evidence","id":"EVD-LEGACY","title":"Legacy","source_id":source["id"],"source_sha256":source["sha256"],"locator":"L1","assertion_type":"reported_need"}),facts).unwrap().as_bytes()).unwrap();
    let upstream = "03_Systems/Analysis/SYS-HANDLER.md";
    let upstream_text=note(json!({"id":"SYS-HANDLER","type":"system_analysis","title":"Handler","sources":[{"resource":claim,"sha256":pin(claim)["sha256"]},{"resource":code,"sha256":pin(&code)["sha256"]},{"resource":asset,"sha256":pin(asset)["sha256"]}]}),facts).unwrap();
    atomic_write(&w.path(upstream).unwrap(), upstream_text.as_bytes()).unwrap();
    let path = "04_Requirements/BRD-HANDLER.md";
    let content=note(json!({"id":"BRD-HANDLER","type":"brd","title":"Handler","doc_status":"draft","language":w.language().unwrap(),"evidence":["EVD-TEST","EVD-LEGACY"]}),&format!("# Handler\n\n{facts}")).unwrap();
    let draft = |id: &str, citations: Value| {
        chat(
            "",
            vec![call(
                0,
                id,
                "write_draft",
                json!({"path":path,"content":content,"expected_hash":null,"citations":citations}),
            )],
        )
    };
    let review = json!({"decision":"supported","checked_sources":[claim,legacy,upstream,asset,code],"assessments":assessment_values(&content,asset,facts),"findings":[],"question":"","body":""});
    let (url, _, requests, server) = server(vec![
        draft("indirect-claim", json!([pin(legacy), pin(upstream)])),
        draft("missing", json!([pin(claim), pin(legacy)])),
        draft("linked", json!([pin(claim), pin(legacy), pin(upstream)])),
        chat(
            "",
            vec![call(0, "review", "submit_grounding_review", review)],
        ),
        chat("Saved.", vec![]),
    ])
    .await;
    let cfg = config(url, Protocol::ChatCompletions);
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "brd").unwrap();
    rt.input(&mut s, "Write the BRD.").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(s.status, Status::Completed, "{:?}", s.error);
    assert_eq!(s.draft_reviews.len(), 1);
    assert_eq!(s.draft_reviews[0].call_id, "linked");
    assert_eq!(s.draft_reviews[0].packet.candidate, w.read(path).unwrap());
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    let feedback = |i: usize| {
        serde_json::from_str::<Value>(
            requests[i]["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(
        feedback(2)["missing_citations"],
        json!([pin(asset), pin(&code)])
    );
    assert_eq!(feedback(1)["missing_citations"], json!([pin(claim)]));
    server.abort();
}

// Exercise native Chat, including what the isolated reviewer can actually see.
async fn check_origin_write(
    w: &Workspace,
    evd: &str,
    pins: Vec<Value>,
    readable: &[&str],
    accept: bool,
    repair: bool,
) {
    let path = "04_Requirements/BRD-ORIGIN.md";
    let claim = format!("01_Sources/Evidence/{evd}.md");
    let content=note(json!({"type":"brd","id":"BRD-ORIGIN","title":"Origin","language":w.language().unwrap(),"doc_status":"draft","evidence":[evd]}),"# Origin\n\nKeep the booking number.").unwrap();
    let mut citations =
        vec![json!({"path":claim,"sha256":hash(w.read(&claim).unwrap().as_bytes())})];
    citations.extend(pins);
    let (url, queue, requests, server) = server(vec![]).await;
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let run = |args: Vec<&str>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .arg("chat")
            .args(args);
        async move { cmd.output().await.unwrap() }
    };
    let write = |id: &str, pins: &[Value]| {
        chat(
            "",
            vec![call(
                0,
                id,
                "write_draft",
                json!({"path":path,"content":content,"expected_hash":null,"citations":pins}),
            )],
        )
    };
    let mut session = None;
    if repair {
        let original = citations.remove(1);
        queue.lock().unwrap().extend([
            write("incomplete", &citations),
            chat("Check missing pins.", vec![]),
        ]);
        assert!(run(vec!["Prepare BRD."]).await.status.success());
        assert!(!w.path(path).unwrap().exists());
        let feedback: Value = {
            let mut req = requests.lock().unwrap();
            assert_eq!(req.len(), 2);
            let feedback = serde_json::from_str(
                req[1]["messages"].as_array().unwrap().last().unwrap()["content"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            req.clear();
            feedback
        };
        assert_eq!(feedback["missing_citations"], json!([original]));
        assert!(
            feedback["error"]
                .as_str()
                .unwrap()
                .contains("cite the verified binary pin directly")
        );
        assert_eq!(feedback["archive_evidence"][0]["extraction"], citations[1]);
        assert_eq!(feedback["archive_evidence"][0]["locator"], "document-body");
        citations.push(feedback["missing_citations"][0].clone());
        if !accept {
            atomic_write(
                &w.path(original["path"].as_str().unwrap()).unwrap(),
                b"changed after hint",
            )
            .unwrap();
        }
        session = Some(
            store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap())
                .unwrap()
                .sessions()
                .unwrap()[0]
                .0
                .clone(),
        );
    }
    let mut script = vec![write("write", &citations)];
    let mut expected = vec![claim.as_str()];
    expected.extend_from_slice(readable);
    if accept {
        let review = json!({"decision":"supported","checked_sources":expected,"assessments":assessment_values(&content,readable[0],&w.read(readable[0]).unwrap()),"findings":[],"question":"","body":""});
        script.push(chat(
            "",
            vec![call(0, "review", "submit_grounding_review", review)],
        ));
    }
    script.push(chat("Done.", vec![]));
    queue.lock().unwrap().extend(script);
    let result = match session.as_deref() {
        Some(id) => run(vec!["--session", id, "Continue."]).await,
        None => run(vec!["Prepare BRD."]).await,
    };
    let req = requests.lock().unwrap();
    assert_eq!(
        req.len(),
        if accept { 3 } else { 2 },
        "{:?}",
        req[1]["messages"].as_array().and_then(|m| m.last())
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(w.path(path).unwrap().exists(), accept);
    if accept {
        assert_eq!(
            req[1]["tools"][0]["function"]["name"],
            "submit_grounding_review"
        );
        let packet: Value =
            serde_json::from_str(req[1]["messages"][1]["content"].as_str().unwrap()).unwrap();
        let sources = packet["sources"].as_array().unwrap();
        assert_eq!(sources.len(), expected.len());
        for path in expected {
            assert!(
                sources.iter().any(|s| s["path"] == path
                    && s["numbered_lines"]
                        .as_str()
                        .unwrap()
                        .contains("Keep the booking number.")
                    && s["sha256"] == hash(w.read(path).unwrap().as_bytes())),
                "{path}"
            );
        }
        let (meta, _) = workspace::parse_note(&w.read(path).unwrap()).unwrap();
        for pin in citations {
            assert!(
                meta["sources"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["resource"] == pin["path"] && p["sha256"] == pin["sha256"])
            );
        }
    } else {
        assert_ne!(
            req[1]["tools"][0]["function"]["name"],
            "submit_grounding_review"
        );
        let feedback: Value = serde_json::from_str(
            req[1]["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert!(feedback["error"].is_string(), "{feedback}");
    }
    server.abort();
}

async fn import_docx(w: &Workspace, evd: &str) -> (String, String, String) {
    use std::io::Write;
    let input = "01_Sources/Assets/input.docx";
    let mut zip = zip::ZipWriter::new(std::fs::File::create(w.path(input).unwrap()).unwrap());
    zip.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(b"<root><t>Keep the booking number.</t></root>")
        .unwrap();
    zip.finish().unwrap();
    let raw = std::fs::read(w.path(input).unwrap()).unwrap();
    let sha = hash(&raw);
    let id = format!("SRC-{}", &sha[..16]);
    let asset = format!("01_Sources/Assets/{sha}.docx");
    let extraction = format!("01_Sources/Extracted/{id}.md");
    let ingest = tools::run_pm(w, "ingest", &[input.into()]).await.unwrap();
    assert_eq!(ingest["successful"], true, "{ingest}");
    let args = [
        "--id",
        evd,
        "--source",
        &id,
        "--claim",
        "Keep the booking number.",
        "--locator",
        "document-body",
    ]
    .map(String::from);
    let created = tools::run_pm(w, "evidence", &args).await.unwrap();
    assert_eq!(created["successful"], true, "{created}");
    (asset, sha, extraction)
}

#[tokio::test]
async fn evd_docx_feedback_requires_explicit_pins_and_rechecks_extraction_at_apply() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let (asset, sha, text) = import_docx(&w, "EVD-DOC").await;
        let claim = "01_Sources/Evidence/EVD-DOC.md";
        let target = "04_Requirements/PRD-DOC.md";
        let pin = |path: &str| json!({"path":path,"sha256":hash(w.read(path).unwrap().as_bytes())});
        let original = json!({"path":asset,"sha256":sha});
        let draft = |evidence: Value| {
            note(
            json!({"id":"PRD-DOC","type":"prd","title":"Booking","language":w.language().unwrap(),"doc_status":"draft","evidence":evidence}),
            "# Booking\n\nKeep the booking number."
        ).unwrap()
        };
        let tool = |id, name, args| fixture_reply(&protocol, "", vec![call(0, id, name, args)]);
        let read = |id, path: &str| tool(id, "read_document", json!({"path":path}));
        let write = |id, content: &str, citations| {
            tool(
                id,
                "write_draft",
                json!({"path":target,"expected_hash":null,"content":content,"citations":citations}),
            )
        };
        let content = draft(json!(["EVD-DOC"]));
        let review = json!({"decision":"supported","checked_sources":[claim,text],"assessments":assessment_values(&content,&text,&w.read(&text).unwrap()),"findings":[],"question":"","body":""});
        let (url, _, requests, server) = server(vec![
            read("text", &text),
            read("claim", claim),
            write(
                "missing",
                &draft(json!(["bad-link", "EVD-DOC", claim])),
                json!([pin(&text)]),
            ),
            write(
                "proposal",
                &content,
                json!([pin(claim), original, pin(&text)]),
            ),
            tool("review", "submit_grounding_review", review),
            fixture_reply(&protocol, "Done.", vec![]),
        ])
        .await;
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&config(url, protocol.clone()))
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let proposed = json_chat(&w)
            .args(["--preview-drafts", "--stage", "prd", "Propose a PRD draft."])
            .output()
            .await
            .unwrap();
        assert!(proposed.status.success(), "{proposed:?}");
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let (id, _) = store.sessions().unwrap().pop().unwrap();
        let before: Session = store.load(&id).unwrap();
        assert!(evidence_result(&before, "text")["source_ref"].is_string());
        assert!(
            evidence_result(&before, "claim")
                .get("draft_evidence")
                .is_none()
        );
        let feedback = evidence_result(&before, "missing");
        assert_eq!(feedback["invalid_evidence_indices"], json!([0]));
        assert_eq!(feedback["missing_citations"], json!([pin(claim), original]));
        assert_eq!(
            feedback["archive_evidence"],
            json!([{"index":1,"original":original,"extraction":pin(&text),"locator":"document-body"}])
        );
        assert_eq!(before.draft_reviews.len(), 1);
        assert_eq!(before.draft_reviews[0].call_id, "proposal");
        let preview = before.draft_preview.unwrap();
        assert_eq!(requests.lock().unwrap().len(), 5);
        assert!(!w.path(target).unwrap().exists());
        atomic_write(&w.path(&text).unwrap(), b"Changed after review").unwrap();
        let applied = json_chat(&w)
            .args(["--session", &id, "--apply-draft", &preview.id])
            .output()
            .await
            .unwrap();
        let after: Session = store.load(&id).unwrap();
        assert_eq!(after.status, Status::Failed, "{applied:?}");
        assert!(after.error.unwrap().contains("Draft preview is stale"));
        assert_eq!(after.draft_reviews.len(), 1);
        assert_eq!(requests.lock().unwrap().len(), 5);
        assert!(!w.path(target).unwrap().exists());
        server.abort();
    }
}

#[tokio::test]
async fn evd_preflight_docx_review_checks_archive_and_extracted_text() {
    for case in [
        "valid",
        "changed",
        "missing",
        "stale",
        "omit",
        "repair",
        "changed-after-hint",
    ] {
        let (_dir, w) = fixture();
        let (asset, sha, extraction) = import_docx(&w, "EVD-DOC").await;
        let id = format!("SRC-{}", &sha[..16]);
        let mut text = w.read(&extraction).unwrap();
        match case {
            "changed" => {
                text.push_str("Invented");
                atomic_write(&w.path(&extraction).unwrap(), text.as_bytes()).unwrap();
            }
            "missing" => std::fs::remove_file(w.path(&extraction).unwrap()).unwrap(),
            "stale" => atomic_write(&w.path(&asset).unwrap(), b"changed").unwrap(),
            _ => {}
        }
        let mut pins = vec![json!({"path":asset,"sha256":sha})];
        if case != "omit" {
            pins.push(json!({"path":extraction,"sha256":hash(text.as_bytes())}));
        }
        check_origin_write(
            &w,
            "EVD-DOC",
            pins,
            &[&extraction],
            matches!(case, "valid" | "repair"),
            matches!(case, "repair" | "changed-after-hint"),
        )
        .await;
        let src = w.read(&format!("01_Sources/Notes/{id}.md")).unwrap();
        assert_eq!(
            workspace::parse_note(&src).unwrap().0["extraction_status"],
            "visual_review_required"
        );
    }
}

#[tokio::test]
async fn evd_preflight_research_rechecks_secondary_but_not_unrelated_capture() {
    check_wiki_capture(false).await;
}

#[tokio::test]
async fn research_preview_rechecks_secondary_but_not_unrelated_capture() {
    check_wiki_capture(true).await;
}

async fn check_wiki_capture(preview: bool) {
    use pm_agent::{records::Records, research, sources};
    for changed in ["secondary", "other"] {
        let (_dir, w) = fixture();
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join("wiki")).unwrap();
        for name in ["primary", "secondary", "other"] {
            std::fs::write(
                repo.path().join(format!("wiki/{name}.md")),
                "Keep the booking number.",
            )
            .unwrap();
        }
        sources::add_repo(
            &w,
            "BOOKING",
            repo.path().to_str().unwrap(),
            "wiki",
            &["wiki".into()],
        )
        .unwrap();
        let sync = || async {
            let result = tools::run_pm(&w, "sync", &["--repo".into(), "BOOKING".into()])
                .await
                .unwrap();
            assert_eq!(result["successful"], true, "{result}");
            Records::load(&w)
                .unwrap()
                .by_id("REPO-BOOKING")
                .unwrap()
                .metadata["latest_snapshot"]
                .clone()
        };
        let snap = sync().await;
        let plan:research::Plan=serde_json::from_value(json!({"id":"EVD-WIKI","query":"booking","objective":"Check wiki","gap":"Booking number","steps":["Inspect both"],"repo_id":"BOOKING","snapshot_id":snap,"files":["wiki/primary.md","wiki/secondary.md"]})).unwrap();
        let packet = research::packet(&w, &plan).unwrap();
        let citations: Vec<_> = plan
            .files
            .iter()
            .map(|file| json!({"file":file,"start":1,"end":1,"quote":"Keep the booking number."}))
            .collect();
        let finding=serde_json::from_value(json!({"packet_sha256":packet["packet_sha256"],"document_language":packet["document_language"],"conclusion":"Keep the booking number.","citations":citations,"limitations":"Static."})).unwrap();
        research::record(&w, &plan, &finding).unwrap();
        let resync = async {
            std::fs::write(repo.path().join(format!("wiki/{changed}.md")), "Changed.").unwrap();
            assert_ne!(sync().await, snap);
        };
        let paths: Vec<_> = packet["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].as_str().unwrap())
            .collect();
        if preview {
            check_research_preview(&w, &paths, resync, changed == "other").await;
        } else {
            resync.await;
            check_origin_write(&w, "EVD-WIKI", vec![], &paths, changed == "other", false).await;
        }
    }
}

async fn check_research_preview(
    w: &Workspace,
    paths: &[&str],
    resync: impl Future<Output = ()>,
    valid: bool,
) {
    let claim = "01_Sources/Evidence/EVD-WIKI.md";
    let path = "04_Requirements/PRD-WIKI.md";
    let content = note(
        json!({
            "id":"PRD-WIKI", "type":"prd", "title":"Booking", "doc_status":"draft",
            "language":w.language().unwrap(), "evidence":["EVD-WIKI"]
        }),
        "# Booking\n\nKeep the booking number.",
    )
    .unwrap();
    let args = json!({
        "path":path, "content":content, "expected_hash":null,
        "citations":[{"path":claim,"sha256":hash(w.read(claim).unwrap().as_bytes())}]
    });
    let review = json!({
        "decision":"supported", "checked_sources":[claim,paths[0],paths[1]],
        "assessments":assessment_values(&content,paths[0],&w.read(paths[0]).unwrap()),
        "findings":[], "question":"", "body":""
    });
    let (url, _, requests, server) = server(vec![
        chat("", vec![call(0, "proposal", "write_draft", args)]),
        chat(
            "",
            vec![call(0, "review", "submit_grounding_review", review)],
        ),
        chat("Confirmed draft saved.", vec![]),
    ])
    .await;
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let proposed = json_chat(w)
        .args(["--preview-drafts", "--stage", "prd", "Propose a PRD draft."])
        .output()
        .await
        .unwrap();
    assert!(proposed.status.success(), "{proposed:?}");
    let store =
        pm_agent::store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let (id, _) = store.sessions().unwrap().pop().unwrap();
    let before: Session = store.load(&id).unwrap();
    let preview = before.draft_preview.unwrap();
    assert_eq!(requests.lock().unwrap().len(), 2);
    assert!(!w.path(path).unwrap().exists());
    resync.await;
    let applied = json_chat(w)
        .args(["--session", &id, "--apply-draft", &preview.id])
        .output()
        .await
        .unwrap();
    let after: Session = store.load(&id).unwrap();
    assert_eq!(after.draft_reviews.len(), 1);
    assert_eq!(
        after.draft_reviews[0].packet_sha256,
        before.draft_reviews[0].packet_sha256
    );
    if valid {
        assert!(applied.status.success(), "{applied:?}");
        assert_eq!(after.status, Status::Completed);
        assert_eq!(
            w.read(path).unwrap(),
            before.draft_reviews[0].packet.candidate
        );
        assert_eq!(requests.lock().unwrap().len(), 3);
    } else {
        assert_eq!(after.status, Status::Failed);
        assert!(after.error.unwrap().contains("Draft preview is stale"));
        assert!(!w.path(path).unwrap().exists());
        assert_eq!(requests.lock().unwrap().len(), 2);
    }
    assert_eq!(
        requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request["tools"][0]["function"]["name"] == "submit_grounding_review")
            .count(),
        1
    );
    server.abort();
}

#[tokio::test]
async fn evd_preflight_inbox_markdown_checks_only_cited_extraction() {
    for case in ["original", "both", "altered"] {
        let (_dir, w) = fixture();
        delivery_focus(&w);
        let raw = b"# Interview\n\nKeep the booking number.\n";
        atomic_write(&w.path("01_Sources/Inbox/interview.md").unwrap(), raw).unwrap();
        let imported = tools::run_pm(&w, "intake", &[]).await.unwrap();
        assert_eq!(imported["successful"], true, "{imported}");
        let sha = hash(raw);
        let id = format!("SRC-{}", &sha[..16]);
        let asset = format!("01_Sources/Assets/{sha}.md");
        let extraction = format!("01_Sources/Extracted/{id}.md");
        let args = [
            "--id",
            "EVD-TEXT",
            "--source",
            &id,
            "--claim",
            "Keep the booking number.",
            "--locator",
            "text",
        ]
        .map(String::from);
        let result = tools::run_pm(&w, "evidence", &args).await.unwrap();
        assert_eq!(result["successful"], true, "{result}");
        let mut pins = vec![json!({"path":asset,"sha256":sha})];
        let mut readable = vec![asset.as_str()];
        if case != "original" {
            if case == "altered" {
                atomic_write(&w.path(&extraction).unwrap(), b"Changed.").unwrap();
            }
            pins.push(
                json!({"path":extraction,"sha256":hash(w.read(&extraction).unwrap().as_bytes())}),
            );
            readable.push(&extraction);
        }
        check_origin_write(&w, "EVD-TEXT", pins, &readable, case != "altered", false).await;
    }
}

#[tokio::test]
async fn requirement_evidence_precedes_review_and_dependent_writes() {
    let (_dir, w) = fixture();
    let src = "01_Sources/Assets/registration.txt";
    let facts = "Record the enrollment number.";
    let prd = "04_Requirements/PRD-REG.md";
    let req = "04_Requirements/Items/REQ-REG.md";
    let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
    atomic_write(&w.path(src).unwrap(), facts.as_bytes()).unwrap();
    let document = |mut meta: Value| {
        meta["title"] = json!("Registration");
        meta["language"] = json!(w.language().unwrap());
        meta["version"] = json!(1);
        meta["doc_status"] = json!("draft");
        note(meta, &format!("# Registration\n\n{facts}")).unwrap()
    };
    atomic_write(
        &w.path(prd).unwrap(),
        document(json!({"id":"PRD-REG","type":"prd"})).as_bytes(),
    )
    .unwrap();
    let mut meta =
        json!({"id":"REQ-REG","type":"requirement","requirement_kind":"FR","parents":["PRD-REG"]});
    let write = |id: &str, path: &str, content: String, citations: Value| {
        chat(
            "",
            vec![call(
                0,
                id,
                "write_draft",
                json!({"path":path,"content":content,"expected_hash":null,"citations":citations}),
            )],
        )
    };
    let pins = json!([pin(src), pin(prd)]);
    let omitted = write("omitted", req, document(meta.clone()), pins.clone());
    meta["evidence"] = json!([]);
    let (url, queue, requests, task) = server(vec![
        omitted,
        write("empty", req, document(meta.clone()), pins),
        chat("Repair evidence.", vec![]),
    ])
    .await;
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let run = || async {
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .args(["chat", "Draft registration."])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run().await;
    assert!(!w.path(req).unwrap().exists());
    for index in [1, 2] {
        let feedback = requests.lock().unwrap()[index]["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(feedback["role"], "tool");
        let message = feedback["content"].as_str().unwrap();
        for hint in [
            "EVIDENCE_REQUIRED",
            "evidence",
            "EVD",
            "citations",
            "original",
        ] {
            assert!(message.contains(hint), "{message}");
        }
    }
    let pbi = "05_Backlog/PBI-REG.md";
    let tc = "08_Verification/Cases/TC-REG.md";
    let children = [
        (
            pbi,
            document(
                json!({"type":"pbi","id":"PBI-REG","parents":["PRD-REG"],"work_type":"feature","delivery_status":"proposed","satisfies":["[[REQ-REG]]"]}),
            ),
        ),
        (
            tc,
            document(
                json!({"type":"testcase","id":"TC-REG","workflow_status":"draft","requirements":[req]}),
            ),
        ),
    ];
    // A requirement saved by an earlier version still needs repair.
    atomic_write(&w.path(req).unwrap(), document(meta.clone()).as_bytes()).unwrap();
    let old = pin(req);
    let start = requests.lock().unwrap().len();
    for (path, content) in &children {
        queue.lock().unwrap().push_back(write(
            "blocked",
            path,
            content.clone(),
            json!([pin(src), pin(prd), old]),
        ));
    }
    queue
        .lock()
        .unwrap()
        .push_back(chat("Repair the upstream requirement.", vec![]));
    run().await;
    for (index, (path, _)) in children.iter().enumerate() {
        assert!(!w.path(path).unwrap().exists());
        let request = &requests.lock().unwrap()[start + index + 1];
        let message = request["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap();
        assert!(
            message.contains("EVIDENCE_REQUIRED") && message.contains(req),
            "{message}"
        );
    }
    let unrelated = "04_Requirements/Items/REQ-OTHER.md";
    atomic_write(
        &w.path(unrelated).unwrap(),
        document(json!({"id":"REQ-OTHER","type":"requirement"})).as_bytes(),
    )
    .unwrap();
    let evd = fixture_evidence(&w, src, facts).await;
    meta["evidence"] = json!(["EVD-REG"]);
    let fixed = document(meta);
    let review = |content: &str, paths: Value| {
        chat(
            "",
            vec![call(
                0,
                "review",
                "submit_grounding_review",
                json!({"decision":"supported","checked_sources":paths,"assessments":assessment_values(content,src,facts),"findings":[],"question":"","body":""}),
            )],
        )
    };
    queue.lock().unwrap().extend([
        chat("",vec![call(0,"correct","write_draft",json!({"path":req,"expected_hash":old["sha256"],"content":fixed,"citations":[pin(prd),pin(evd),pin(src)]}))]),
        review(&fixed,json!([prd,evd,src])),
        chat("Repaired.",vec![]),
    ]);
    run().await;
    let current = pin(req);
    assert_ne!(old, current);
    // Fresh byte pins alone cannot legitimize an EVD whose original changed.
    let saved = w.read(req).unwrap();
    atomic_write(&w.path(req).unwrap(), fixed.as_bytes()).unwrap();
    atomic_write(&w.path(src).unwrap(), b"Changed enrollment policy.").unwrap();
    queue.lock().unwrap().extend([
        write(
            "unverified",
            tc,
            children[1].1.clone(),
            json!([pin(req), pin(evd), pin(src), pin(prd)]),
        ),
        chat("Recheck the original.", vec![]),
    ]);
    run().await;
    assert!(!w.path(tc).unwrap().exists());
    let rejected = requests.lock().unwrap().last().unwrap().clone();
    assert!(
        rejected["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("Recheck the original sources")
    );
    atomic_write(&w.path(src).unwrap(), facts.as_bytes()).unwrap();
    atomic_write(&w.path(req).unwrap(), saved.as_bytes()).unwrap();
    for (path, content) in &children {
        queue.lock().unwrap().extend([
            write("child", path, content.clone(), json!([current])),
            review(content, json!([req, prd, evd, src])),
            chat("Saved.", vec![]),
        ]);
        run().await;
        assert!(
            w.read(path)
                .unwrap()
                .contains(current["sha256"].as_str().unwrap())
        );
    }
    let changed = format!("{}\nAlso record the date.\n", w.read(req).unwrap());
    atomic_write(&w.path(req).unwrap(), changed.as_bytes()).unwrap();
    let next = "08_Verification/Cases/TC-NEXT.md";
    queue.lock().unwrap().extend([
        write(
            "stale",
            next,
            children[1].1.replace("TC-REG", "TC-NEXT"),
            json!([current]),
        ),
        chat("Reread the requirement.", vec![]),
    ]);
    run().await;
    assert!(!w.path(next).unwrap().exists());
    let last = requests.lock().unwrap().last().unwrap().clone();
    let error = last["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(
        error.contains("Source hash mismatch") && error.contains(req),
        "{error}"
    );
    for (path, _) in &children {
        assert!(
            w.read(path)
                .unwrap()
                .contains(current["sha256"].as_str().unwrap())
        );
    }
    assert!(queue.lock().unwrap().is_empty());
    task.abort();
}

fn register_fixture_source(w: &Workspace, src: &str) {
    let source=note(json!({"type":"source","id":"SRC-REG","title":"Brief","asset":src,"sha256":hash(w.read(src).unwrap().as_bytes())}),"# Brief").unwrap();
    atomic_write(
        &w.path("01_Sources/Notes/SRC-REG.md").unwrap(),
        source.as_bytes(),
    )
    .unwrap();
}

async fn fixture_evidence(w: &Workspace, src: &str, facts: &str) -> &'static str {
    register_fixture_source(w, src);
    let args = [
        "--id",
        "EVD-REG",
        "--source",
        "SRC-REG",
        "--locator",
        "line 1",
        "--claim",
        facts,
    ]
    .map(String::from);
    let result = tools::run_pm(w, "evidence", &args).await.unwrap();
    assert_eq!(result["successful"], true, "{result}");
    "01_Sources/Evidence/EVD-REG.md"
}

#[tokio::test]
async fn greenfield_draft_context_survives_reviewed_revisions() {
    check_greenfield_context(
        "07_Decisions/Intake/Login.md",
        Some("01_Sources/Assets/G3.md"),
        Greenfield::Independent,
    )
    .await;
}

#[tokio::test]
async fn greenfield_open_question_alone_cannot_support_adoption() {
    check_greenfield_context(
        "07_Decisions/Intake/Login.md",
        None,
        Greenfield::Independent,
    )
    .await;
}

#[tokio::test]
async fn greenfield_question_in_requirements_cannot_support_adoption() {
    check_greenfield_context(
        "04_Requirements/Intake/Login.md",
        None,
        Greenfield::Independent,
    )
    .await;
}

#[tokio::test]
async fn greenfield_managed_source_supports_adoption_alongside_question() {
    check_greenfield_context(
        "04_Requirements/Intake/Login.md",
        Some("04_Requirements/Intake/Policy.md"),
        Greenfield::Independent,
    )
    .await;
}

#[tokio::test]
async fn greenfield_manual_recovery_after_two_empty_turns_saves_both_targets() {
    check_greenfield_context(
        "07_Decisions/Intake/Login.md",
        Some("01_Sources/Assets/G3.md"),
        Greenfield::ResponsesRecovery,
    )
    .await;
    check_greenfield_context(
        "07_Decisions/Intake/Login.md",
        Some("01_Sources/Assets/G3.md"),
        Greenfield::Recover,
    )
    .await;
}

enum Greenfield {
    ResponsesRecovery,
    Recover,
    Independent,
    Selected,
    CustomPath,
    ChatBaseline,
    ChatEdit,
    OperatorEdit,
}

async fn check_greenfield_context(open: &str, published_source: Option<&str>, mode: Greenfield) {
    let responses = matches!(mode, Greenfield::ResponsesRecovery);
    let recover = responses || matches!(mode, Greenfield::Recover);
    let selected = !recover && !matches!(mode, Greenfield::Independent);
    let chat_baseline = matches!(
        mode,
        Greenfield::ChatBaseline | Greenfield::ChatEdit | Greenfield::OperatorEdit
    );
    // Fixed judgments based on participant/greenfield G2 and G3 at 5bad6f8.
    let protocol = if responses {
        Protocol::Responses
    } else {
        Protocol::ChatCompletions
    };
    let reply = |text: &str, calls| fixture_reply(&protocol, text, calls);
    let (_dir, w) = fixture();
    delivery_focus(&w);
    let brd = if matches!(mode, Greenfield::CustomPath) {
        "04_Requirements/Course signup.md"
    } else {
        "04_Requirements/BRD-CLASS-SIGNUP.md"
    };
    let plan = "09_Operations/PLAN-CLASS-SIGNUP.md";
    let other = "04_Requirements/BRD-OTHER.md";
    let independent = published_source.is_some();
    let src = published_source.unwrap_or("01_Sources/Assets/G3.md");
    let fact = "The initial waitlist estimate of 8–14 developer days assumes manual backfill.";
    let save =
        |path: &str, text: &str| atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap();
    if src.starts_with("04_Requirements/") {
        std::fs::create_dir_all(w.path(src).unwrap().parent().unwrap()).unwrap();
        let source=note(json!({"type":"reference","id":"REF-G3","title":"Planning assumptions","language":"en"}),&format!("# Planning assumptions\n\n{fact}\n\nThe intake form displays the literal text `type: question`.")).unwrap();
        save(src, &source);
    } else {
        save(src, fact);
    }
    let draft = |path: &str, version: i32, body: &str| {
        let mut meta = json!({"language":w.language().unwrap(),"version":version,"doc_status":"draft","title":"Course signup","id":"BRD-CLASS-SIGNUP","type":"brd"});
        if path == other {
            meta["id"] = json!("BRD-OTHER");
        }
        if path == plan {
            meta["id"] = json!("PLAN-CLASS-SIGNUP");
            meta["type"] = json!("delivery_plan");
            meta["advisory_only"] = json!(true);
        }
        note(meta, &format!("# Course signup\n\n{body}")).unwrap()
    };
    let pin = |path: &str| json!({"path":path,"sha256":hash(w.read(path).unwrap().as_bytes())});
    for path in [brd, plan, other] {
        if path != brd || !chat_baseline {
            save(path, &draft(path, 1, "Waitlist policy pending."));
        }
    }
    std::fs::create_dir_all(w.path(open).unwrap().parent().unwrap()).unwrap();
    save(open,&note(json!({"type":"question","id":"QUESTION-AUTH","title":"Authentication","language":"en","workflow_status":"open","clarification_schema":"clarification-v1","blocking_scope":"records","affected_paths":["04_Requirements/PRD-LOGIN.md"],"affected_ids":[]}),"# Authentication\n\nWhich login?").unwrap());
    let mut context = format!("Login remains pending in [[{open}]].");
    if independent {
        context.push_str(&format!(" See [[{src}]] for the estimate assumption."));
    }
    let mut first = json!({"question":"How should we backfill the waitlist?","body":context,"decision_impact":"decision","blocking_scope":"records","affected_paths":[brd,plan],"draft_context":[brd,plan],
        "related":[{"question":"How should real signup authenticate?","body":"Login is unresolved.","decision_impact":"decision","blocking_scope":"records","affected_paths":["04_Requirements/PRD-LOGIN.md"]},
        {"question":"Should the initial scope change?","body":"The baseline is [[04_Requirements/BRD-CLASS-SIGNUP.md]].","decision_impact":"decision","blocking_scope":"records","affected_paths":[brd]},
        {"question":"Is the advisory plan approved?","body":"See [[09_Operations/PLAN-CLASS-SIGNUP.md]] for the exact proposal.","decision_impact":"decision","blocking_scope":"records","affected_paths":[plan],"draft_context":[plan]}]});
    if selected {
        // A second published Question in the same asset anchors the same v1.
        first["related"][1]["body"] = json!(format!("See [[{src}]] for the estimate assumption."));
        first["related"][1]["draft_context"] = json!([brd]);
    }
    let (url, queue, _observed, server) = server(vec![reply(
        "",
        vec![call(0, "both", "ask_clarification", first)],
    )])
    .await;
    let cfg = w.path(".pm-agent/config.toml").unwrap();
    atomic_write(
        &cfg,
        toml::to_string(&config(url, protocol.clone()))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let run = |args: Vec<&str>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"));
        cmd.arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .arg("chat")
            .args(args);
        async move {
            let o = cmd.output().await.unwrap();
            assert!(
                o.status.success(),
                "{} {}",
                String::from_utf8_lossy(&o.stderr),
                String::from_utf8_lossy(&o.stdout)
            );
            String::from_utf8(o.stdout).unwrap()
        }
    };
    if chat_baseline {
        let ordinary = |path: &str, title: &str| {
            let (mut metadata, body) = workspace::parse_note(&draft(path, 1, fact)).unwrap();
            metadata.as_object_mut().unwrap().remove("version");
            metadata["title"] = json!(title);
            let content = note(metadata, &body).unwrap();
            let expected = w.read(path).ok().map(|bytes| hash(bytes.as_bytes()));
            let args = json!({"path":path,"expected_hash":expected,"content":content,"citations":[pin(src)]});
            let mut replies = queue.lock().unwrap();
            replies.push_front(supported_review(src, &content, fact));
            replies.push_front(reply("", vec![call(0, "ordinary", "write_draft", args)]));
        };
        if matches!(mode, Greenfield::ChatEdit | Greenfield::OperatorEdit) {
            queue.lock().unwrap().push_front(reply("Saved.", vec![]));
            ordinary(brd, "Initial signup");
            run(vec!["Draft course signup."]).await;
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let before = pin(brd);
            if matches!(mode, Greenfield::OperatorEdit) {
                let edited = w
                    .read(brd)
                    .unwrap()
                    .replace("Initial signup", "Operator title");
                save(brd, &edited);
                run(vec!["--session", &id, "Review course signup."]).await;
            } else {
                // Same wire ID on another BRD, then an edit without an explicit
                // version. Only the original path advances.
                ordinary(brd, "Course signup");
                ordinary(other, "Other signup");
                run(vec![
                    "--session",
                    &id,
                    "Update both drafts and review course signup.",
                ])
                .await;
            }
            assert_ne!(pin(brd), before);
        } else {
            ordinary(brd, "Course signup");
            run(vec!["Draft and review course signup."]).await;
        }
    } else {
        run(vec!["Review course signup."]).await;
    }
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let start = store.load::<Session>(&id).unwrap();
    let prior = [pin(brd), pin(plan)];
    if chat_baseline {
        let persisted = workspace::parse_note(&w.read(brd).unwrap()).unwrap().0;
        assert_eq!(
            persisted["version"],
            if matches!(mode, Greenfield::ChatEdit) {
                2
            } else {
                1
            }
        );
        assert_eq!(persisted["sources"][0]["sha256"], pin(src)["sha256"]);
    }
    let decided = &start.questions[0].path;
    let held = &start.questions[1].path;
    let before = w.read(held).unwrap();

    let decision = "Use manual backfill for the initial waitlist.";
    for (q, category, summary) in [
        (decided, "decision", decision),
        if recover {
            (
                held,
                "decision",
                "Use synthetic pilot data only. Login remains undecided.",
            )
        } else {
            (held, "deferred", "Login pending")
        },
        (
            &start.questions[2].path,
            "decision",
            "Retain the original scope.",
        ),
        (
            &start.questions[3].path,
            "decision",
            "The plan remains advisory.",
        ),
    ] {
        queue.lock().unwrap().extend([
            reply(
                "",
                vec![call(
                    0,
                    category,
                    "resolve_clarification",
                    json!({"path":q,"disposition":category,"resolution":summary}),
                )],
            ),
            reply("Recorded.", vec![]),
        ]);
        run(vec!["--session", &id, "--answer", q, summary]).await;
    }
    let preview = run(vec!["--session", &id, "--finish-grilling"]).await;
    assert!(preview.contains("Draft context"), "{preview}");
    for pin in &prior {
        assert!(preview.contains(pin["sha256"].as_str().unwrap()));
    }
    let token = preview.split_whitespace().last().unwrap();
    let old = w.read(plan).unwrap();
    let conflict = if chat_baseline { brd } else { plan };
    let pinned = w.read(conflict).unwrap();
    save(conflict, &draft(conflict, 2, "Unconfirmed edit."));
    let expired = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(&w.root)
        .arg("--config")
        .arg(&cfg)
        .args(["chat", "--session", &id, "--finish-grilling", token])
        .output()
        .await
        .unwrap();
    assert!(!expired.status.success());
    assert!(String::from_utf8_lossy(&expired.stderr).contains("Draft context changed"));
    assert!(workspace::parse_note(&w.read(decided).unwrap()).unwrap().0["answer_path"].is_null());
    save(conflict, &pinned);
    run(vec!["--session", &id, "--finish-grilling", token]).await;
    run(vec!["--session", &id, "--finish-grilling", token]).await;
    let question = w.read(decided).unwrap();
    let meta = workspace::parse_note(&question).unwrap().0;
    let asset = meta["answer_path"].as_str().unwrap();
    let published = w.read(asset).unwrap();
    let observe = || async {
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(["eval", "observe", "--case", "greenfield", "--fixed"])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["semantic_review"], "not_run");
        report["questions"].clone()
    };

    let initial = observe().await;
    for row in initial[0]["adoption"].as_array().unwrap() {
        assert_eq!(row["state"], "pending");
    }
    assert_eq!(initial[2]["state"], "published");
    assert_eq!(initial[3]["state"], "published");
    let fixture = DecisionFixture {
        w: &w,
        session: &id,
        q: decided,
        queue: &queue,
        observed: &_observed,
    };
    let mut recovered_task = Value::Null;
    if recover {
        let calls = store.calls(&id).unwrap().len();
        for streak in 1..=2 {
            queue.lock().unwrap().push_back(reply("", vec![]));
            let count = _observed.lock().unwrap().len();
            let empty = fixture.chat(&[], false).await;
            assert_eq!(empty["terminal"]["empty_streak"], streak, "{empty}");
            assert_eq!(empty["continuation"]["outcome"], "no_output");
            assert_eq!(
                empty["terminal"]["protocol"],
                if responses {
                    "responses"
                } else {
                    "chat_completions"
                }
            );
            assert_eq!(_observed.lock().unwrap().len(), count + 1);
            assert_eq!(store.calls(&id).unwrap().len(), calls);
            assert_eq!(prior, [pin(brd), pin(plan)]);
            if streak == 1 {
                recovered_task = empty["task"]["id"].clone();
                assert!(recovered_task.is_string());
            } else {
                assert_eq!(recovered_task, empty["task"]["id"]);
                assert!(
                    empty["diagnostic"]
                        .as_str()
                        .unwrap()
                        .contains("Repeated empty")
                );
            }
        }
    }
    let select = [
        "--decision-draft",
        "revise",
        meta["id"].as_str().unwrap(),
        brd,
    ];
    if selected {
        let sibling = workspace::parse_note(&w.read(&start.questions[2].path).unwrap())
            .unwrap()
            .0;
        assert_eq!(sibling["answer_path"], asset);
        if chat_baseline {
            // Older snapshots remain readable, but a missing history offset
            // cannot turn the most recent staging result into write scope.
            let count = _observed.lock().unwrap().len();
            let saved = store.load::<Session>(&id).unwrap();
            let mut legacy = serde_json::to_value(&saved).unwrap();
            assert!(legacy["phase"].get("prior_publications").is_none());
            legacy["phase"]
                .as_object_mut()
                .unwrap()
                .remove("published_at");
            store.save(&id, &legacy).unwrap();
            let reopened: Session = store.load(&id).unwrap();
            assert_eq!(
                serde_json::to_value(reopened.clarification_receipts(&w).unwrap()).unwrap(),
                serde_json::to_value(saved.clarification_receipts(&w).unwrap()).unwrap()
            );
            let options = reopened.draft_options(&w).unwrap();
            assert!(options.available.is_empty());
            assert!(
                options
                    .blocked
                    .iter()
                    .any(|reason| reason.contains("publication boundary"))
            );
            let rejected = fixture.chat(&select, false).await;
            assert!(
                rejected.to_string().contains("publication boundary"),
                "{rejected}"
            );
            store.save(&id, &saved).unwrap();
            assert_eq!(_observed.lock().unwrap().len(), count);
        }
        let current = store.load::<Session>(&id).unwrap();
        let options = current.draft_options(&w).unwrap();
        assert!(options.blocked.is_empty(), "{:?}", options.blocked);
        assert_eq!(options.available.len(), 4);
        for path in [brd, plan] {
            let targets = options
                .available
                .iter()
                .filter(|c| c.action() == "revise" && c.target() == path)
                .collect::<Vec<_>>();
            assert_eq!(targets.len(), 2);
            assert_ne!(targets[0].title, targets[1].title);
        }
        let receipts = current.clarification_receipts(&w).unwrap();
        assert!(receipts[0].has_pending_draft());
        assert!(receipts[3].has_pending_draft());
        assert_eq!(
            serde_json::to_value(&receipts[3]).unwrap()["adoption"][0]["path"],
            plan
        );
        if matches!(mode, Greenfield::CustomPath) {
            std::fs::remove_file(w.path(brd).unwrap()).unwrap();
            let options = current.draft_options(&w).unwrap();
            assert_eq!(options.available.len(), 2);
            assert!(options.available.iter().all(|c| c.target() == plan));
            assert_eq!(options.blocked.len(), 2);
            assert!(
                options
                    .blocked
                    .iter()
                    .all(|reason| reason.contains(brd)
                        && reason.contains("Published draft is missing")),
                "{:?}",
                options.blocked
            );
            server.abort();
            return;
        }
        let original = w.read(brd).unwrap();
        save(brd, &draft(brd, 2, fact));
        assert!(
            current
                .draft_options(&w)
                .unwrap()
                .available
                .iter()
                .all(|c| c.target() == plan)
        );
        fixture.chat(&select, false).await;
        save(brd, &original);
        let mut prior = original.clone();
        for version in [2, 3] {
            let candidate = draft(brd, version, fact).replace(
                "title: \"Course signup\"",
                &format!("title: \"Course signup {version}\""),
            );
            let args = json!({"path":brd,"expected_hash":pin(brd)["sha256"],"content":candidate,"citations":[pin(src),pin(open),pin(decided)]});
            let review = json!({"decision":"supported","checked_sources":[src,open,decided,asset],"assessments":assessment_values(&candidate,src,&w.read(src).unwrap()),"findings":[],"question":"","body":""});
            fixture
                .confirm_once(protocol.clone(), args, review, "pending")
                .await;
            let current = w.read(brd).unwrap();
            assert_eq!(
                workspace::parse_note(&current).unwrap().0["version"],
                version + i32::from(matches!(mode, Greenfield::ChatEdit))
            );
            if chat_baseline {
                // Corrupt post-publication evidence must still block the next revision.
                let count = _observed.lock().unwrap().len();
                let successor = store
                    .calls(&id)
                    .unwrap()
                    .into_iter()
                    .rfind(|c| c.name == "write_draft")
                    .unwrap();
                let output = successor.result.unwrap();
                let mut receipt: Value = serde_json::from_str(&output).unwrap();
                assert_eq!(receipt["sha256"], pin(brd)["sha256"]);
                assert_eq!(receipt["applied_preview"]["path"], brd);
                store
                    .finish_call(&id, &successor.call_id, "completed", &format!(" {output}"))
                    .unwrap();
                let rejected = fixture.chat(&select, false).await;
                assert!(
                    rejected
                        .to_string()
                        .contains("Missing or inconsistent draft save history"),
                    "{rejected}"
                );
                receipt["sha256"] = pin(plan)["sha256"].clone();
                store
                    .finish_call(&id, &successor.call_id, "completed", &receipt.to_string())
                    .unwrap();
                let rejected = fixture.chat(&select, false).await;
                assert!(
                    rejected
                        .to_string()
                        .contains("inconsistent draft save history"),
                    "{rejected}"
                );
                store
                    .finish_call(&id, &successor.call_id, "completed", &output)
                    .unwrap();
                let saved = store.load::<Session>(&id).unwrap();
                let mut damaged = saved.clone();
                let review = damaged
                    .draft_reviews
                    .iter_mut()
                    .rfind(|r| r.packet.path == brd)
                    .unwrap();
                review.packet.candidate.push_str("tampered");
                store.save(&id, &damaged).unwrap();
                let rejected = fixture.chat(&select, false).await;
                assert!(
                    rejected
                        .to_string()
                        .contains("Missing verified draft review"),
                    "{rejected}"
                );
                store.save(&id, &saved).unwrap();
                assert_eq!(_observed.lock().unwrap().len(), count);
                let mut shifted = serde_json::to_value(&saved).unwrap();
                shifted["phase"]["published_at"] = json!(saved.history.len());
                store.save(&id, &shifted).unwrap();
                save(brd, &original);
                let rejected = fixture.chat(&select, false).await;
                assert!(
                    rejected
                        .to_string()
                        .contains("Publication boundary conflicts"),
                    "{rejected}"
                );
                store.save(&id, &saved).unwrap();
                fixture.chat(&select, false).await;
                save(brd, &current);
                assert_eq!(_observed.lock().unwrap().len(), count);
                let mut ambiguous = serde_json::to_value(&saved).unwrap();
                ambiguous["tool_executions"]["0"]["duplicate"] = json!(successor.call_id);
                store.save(&id, &ambiguous).unwrap();
                assert!(
                    fixture
                        .chat(&select, false)
                        .await
                        .to_string()
                        .contains("Ambiguous tool execution")
                );
                store.save(&id, &saved).unwrap();
                store
                    .begin_call(&id, "unfinished", "write_draft", &successor.arguments)
                    .unwrap();
                assert!(
                    fixture
                        .chat(&select, false)
                        .await
                        .to_string()
                        .contains("Unresolved draft write in the tool ledger")
                );
                assert_eq!(w.read(brd).unwrap(), current);
                assert_eq!(version, 2);
                assert_eq!(w.read(decided).unwrap(), question);
                assert_eq!(w.read(asset).unwrap(), published);
                server.abort();
                return;
            }
            let count = _observed.lock().unwrap().len();
            let other_question = [
                "--decision-draft",
                "revise",
                sibling["id"].as_str().unwrap(),
                brd,
            ];
            let rejected = fixture.chat(&other_question, false).await;
            assert!(
                rejected.to_string().contains("selected save")
                    || rejected.to_string().contains("different decision"),
                "{rejected}"
            );
            if version == 3 {
                // The last save still matches, but the review for the earlier
                // link is missing. A receipt for v3 alone cannot bridge v1.
                let saved = store.load::<Session>(&id).unwrap();
                let mut incomplete = saved.clone();
                incomplete
                    .draft_reviews
                    .retain(|r| r.candidate_sha256 != hash(prior.as_bytes()));
                assert!(incomplete.draft_reviews.len() < saved.draft_reviews.len());
                store.save(&id, &incomplete).unwrap();
                fixture.chat(&select, false).await;
                store.save(&id, &saved).unwrap();
                // Losing the latest receipt must not make a restored v2 (or
                // even the original v1) look like the tip on a fresh process.
                let db = rusqlite::Connection::open(w.path(".pm-agent/runtime.sqlite3").unwrap())
                    .unwrap();
                let rows: Vec<i64> = db
                    .prepare(
                        "SELECT id FROM ledger WHERE session=?1 AND name='write_draft' ORDER BY id",
                    )
                    .unwrap()
                    .query_map([&id], |r| r.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                assert_eq!(rows.len(), 2);
                let latest = rows[1];
                db.execute("UPDATE ledger SET session='foreign' WHERE id=?1", [latest])
                    .unwrap();
                save(brd, &prior);
                fixture.chat(&select, false).await;
                save(brd, &original);
                fixture.chat(&select, false).await;
                db.execute(
                    "UPDATE ledger SET session=?1 WHERE id=?2",
                    rusqlite::params![id, latest],
                )
                .unwrap();
                save(brd, &current);
                db.execute("UPDATE ledger SET id=-id WHERE id=?1", [latest])
                    .unwrap();
                fixture.chat(&select, false).await;
                db.execute("UPDATE ledger SET id=-id WHERE id=?1", [-latest])
                    .unwrap();
                let mut missing = saved.clone();
                missing.history.pop();
                store.save(&id, &missing).unwrap();
                fixture.chat(&select, false).await;
                store.save(&id, &saved).unwrap();
                let mut copied = saved.clone();
                copied.id = uuid::Uuid::new_v4().to_string();
                store.save(&copied.id, &copied).unwrap();
                let foreign = DecisionFixture {
                    session: &copied.id,
                    ..fixture
                };
                foreign.chat(&select, false).await;
            }
            save(brd, &original);
            let rollback = fixture.chat(&select, false).await;
            assert!(
                rollback.to_string().contains("latest selected save"),
                "{rollback}"
            );
            assert_eq!(w.read(brd).unwrap(), original);
            save(brd, &format!("{current}\nManual edit."));
            fixture.chat(&select, false).await;
            if version == 3 {
                save(brd, &prior);
                fixture.chat(&select, false).await;
            }
            assert_eq!(_observed.lock().unwrap().len(), count);
            save(brd, &current);
            prior = current;
            assert_eq!(w.read(decided).unwrap(), question);
            assert_eq!(w.read(asset).unwrap(), published);
        }
    }
    for (path, body, applied, original) in [
        (other, decision, true, true),
        (brd, fact, false, true),
        (brd, decision, true, false),
        (brd, decision, true, true),
        (plan, decision, true, true),
    ] {
        if recover && (path == other || !applied || !original) {
            continue;
        }
        if selected && (path != brd || !applied || !original) {
            continue;
        }
        let candidate = draft(path, if selected { 4 } else { 2 }, body);
        let citations = if original {
            vec![pin(src), pin(open), pin(decided)]
        } else {
            vec![pin(open), pin(decided)]
        };
        let args = json!({"path":path,"expected_hash":pin(path)["sha256"],"content":candidate,"citations":citations});
        let mut review = json!({"decision":"supported","checked_sources":[src,open,decided,asset],"assessments":assessment_values(&candidate,src,&w.read(src).unwrap()),"findings":[],"question":"","body":""});
        if !original {
            review["checked_sources"] = json!([open, decided, asset]);
        }
        if applied {
            review["assessments"][1]["evidence"] =
                json!([{"path":asset,"line":fixture_line(&published,decision)}]);
            review["assessments"][1]["applies_decisions"] = json!([meta["id"]]);
        }
        if responses {
            review["decision_impact"] = Value::Null;
            review["assessments"][0]["applies_decisions"] = Value::Null;
        }
        if selected {
            fixture.attempt(args, review, applied).await;
            assert_eq!(w.read(decided).unwrap(), question);
            assert_eq!(w.read(asset).unwrap(), published);
            assert_eq!(w.read(plan).unwrap(), old);
            server.abort();
            return;
        }
        queue.lock().unwrap().extend([
            reply("", vec![call(0, "edit", "write_draft", args)]),
            reply(
                "",
                vec![call(0, "check", "submit_grounding_review", review)],
            ),
            reply("Saved.", vec![]),
        ]);
        let out = run(if recover {
            vec!["--session", &id, "--json"]
        } else {
            vec!["--session", &id, "--independent", "--json"]
        })
        .await;
        let rows = observe().await;
        assert_eq!(rows[0]["state"], "published", "{out}");
        let targets = &rows[0]["adoption"];
        let last: Value = serde_json::from_str(out.lines().last().unwrap()).unwrap();
        assert_eq!(last["clarification_receipts"][0]["adoption"], *targets);
        if recover {
            assert_eq!(last["task"]["id"], recovered_task);
            assert_eq!(last["terminal"]["empty_streak"], 0);
        }
        let saves = &last["continuation"]["saved_drafts"];
        assert_eq!(saves.as_array().unwrap().len(), 1, "{out}");
        if path == brd && !applied && independent {
            // A real save from ordinary independent work is not a selected successor.
            let n = _observed.lock().unwrap().len();
            fixture.chat(&select, false).await;
            assert_eq!(_observed.lock().unwrap().len(), n);
        }
        assert_eq!(saves[0]["path"], path);
        assert_eq!(saves[0]["sha256"], pin(path)["sha256"]);
        assert_ne!(last["continuation"]["outcome"], "waiting_for_user");
        if path == plan {
            assert_eq!(saves[0]["kind"], "delivery_plan");
        }
        assert_eq!(targets.as_array().unwrap().len(), 2);
        assert!(w.read(path).unwrap().contains(body));
        if path == other {
            assert_eq!(*targets, initial[0]["adoption"]);
            continue;
        }
        let index = usize::from(path == plan);
        assert_eq!(
            targets[index]["state"],
            if applied && original && independent {
                "reflected"
            } else {
                "pending"
            },
            "{out}"
        );
        assert_eq!(targets[index]["cited"], true);
        assert_eq!(rows[2]["state"], "stale_or_changed");
        if index == 0 {
            assert_eq!(rows[3]["adoption"][0]["state"], "pending");
        } else {
            assert_eq!(rows[3]["state"], "stale_or_changed");
        }
        assert_eq!(targets[index]["sha256"], pin(path)["sha256"]);
        if applied && original && independent {
            assert_eq!(targets[0]["state"], "reflected");
        }
        if index == 0 {
            assert_eq!(targets[1]["state"], "pending");
        }
        if !recover {
            assert_eq!(rows[1]["state"], "held");
        }
        if !recover {
            assert_eq!(w.read(held).unwrap(), before);
        }
        assert_eq!(w.read(decided).unwrap(), question);
        assert_eq!(w.read(asset).unwrap(), published);
    }
    if !independent || recover {
        server.abort();
        return;
    }
    let plan_before = w.read(plan).unwrap();
    let calls_before = store.calls(&id).unwrap().len();
    queue
        .lock()
        .unwrap()
        .push_back(reply("I updated the delivery plan.", vec![]));
    let out = run(vec!["--session", &id, "--independent", "--json"]).await;
    let last: Value = serde_json::from_str(out.lines().last().unwrap()).unwrap();
    assert_eq!(last["continuation"]["saved_drafts"], json!([]));
    assert_eq!(
        last["clarification_receipts"][0]["adoption"][1]["state"],
        "reflected"
    );
    assert_eq!(w.read(plan).unwrap(), plan_before);
    assert_eq!(store.calls(&id).unwrap().len(), calls_before);
    let saved = w.read(brd).unwrap();
    save(brd, &draft(brd, 3, "Automatically fill every vacancy."));
    let reopened = observe().await;
    assert_eq!(reopened[0]["adoption"][0]["state"], "pending");
    assert_eq!(reopened[0]["adoption"][1]["state"], "reflected");
    save(brd, &saved);
    save(
        asset,
        &published.replace(decision, "Use automatic backfill."),
    );
    assert_eq!(observe().await[0]["state"], "stale_or_changed");
    save(asset, &published);
    save(
        decided,
        &question.replace("How should we backfill", "Who will backfill"),
    );
    assert_eq!(observe().await[0]["state"], "stale_or_changed");
    save(decided, &question);
    save(
        src,
        &w.read(src).unwrap().replace(fact, "Changed estimate."),
    );
    assert_eq!(observe().await[0]["state"], "stale_or_changed");
    server.abort();
}

#[test]
fn greenfield_fixed_artifacts_survive_ambiguous_session_history() {
    let (_dir, w) = fixture();
    let db = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let cfg = config("http://127.0.0.1:1".into(), Protocol::ChatCompletions);
    for (path, id, kind) in [
        ("04_Requirements/BRD-CLASS.md", "BRD-CLASS", "brd"),
        ("09_Operations/PLAN-CLASS.md", "PLAN-CLASS", "delivery_plan"),
    ] {
        let doc=note(json!({"id":id,"type":kind,"version":1,"doc_status":"draft","title":"Course signup","language":"en"}),"# Course signup\n\nWaitlist under discussion.").unwrap();
        atomic_write(&w.path(path).unwrap(), doc.as_bytes()).unwrap();
    }
    let run = |case: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .args(["eval", "observe", "--case", case, "--fixed"])
            .output()
            .unwrap()
    };
    let observe = || {
        let out = run("greenfield");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let empty = observe();
    assert!(empty["questions"].is_null());
    for kind in ["brd", "delivery_plan"] {
        assert!(
            empty["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"] == kind && row["outcome"] == "pass")
        );
    }
    for count in 1..=2 {
        let session = Session::new(&cfg, "workflow").unwrap();
        db.save(&session.id, &session).unwrap();
        let report = observe();
        assert_eq!(report["checks"], empty["checks"]);
        assert_eq!(report["artifacts"], empty["artifacts"]);
        assert!(report["session"].is_null());
        assert_eq!(
            report["questions"],
            if count == 1 { json!([]) } else { Value::Null }
        );
    }
    let strict = run("brownfield");
    assert!(!strict.status.success());
    assert!(String::from_utf8_lossy(&strict.stderr).contains("single-session"));
}

#[tokio::test]
async fn chat_continuation_distinguishes_a_reply_from_a_saved_plan() {
    let (_dir, w) = fixture();
    let (url, _, _, task) = server(vec![
        chat("Hello!", vec![]),
        chat("I updated the delivery plan.", vec![]),
    ])
    .await;
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let first = chat_json_output(
        json_chat(&w).arg("Hi").output().await.unwrap(),
        0,
        "completed",
    );
    let end = first.last().unwrap();
    assert_eq!(
        end["continuation"],
        json!({"outcome":"reply","saved_drafts":[]})
    );
    let second = chat_json_output(
        json_chat(&w)
            .args([
                "--session",
                end["session_id"].as_str().unwrap(),
                "Update 09_Operations/PLAN-TEST.md",
            ])
            .output()
            .await
            .unwrap(),
        0,
        "completed",
    );
    assert_eq!(second.last().unwrap()["continuation"], end["continuation"]);
    let next = &second.last().unwrap()["task"];
    assert_ne!(end["task"]["id"], next["id"]);
    assert_eq!(next["objective"], "Update 09_Operations/PLAN-TEST.md");
    assert_eq!(next["state"], "active");
    assert_eq!(next["artifacts"], json!([]));
    assert!(!w.path("09_Operations/PLAN-TEST.md").unwrap().exists());
    task.abort();
}

#[tokio::test]
async fn legacy_preview_apply_reports_only_the_confirmed_execution() {
    let (_dir, w) = fixture();
    let claim = "Integer durations from 1 through 7 are valid.";
    let args = grounding_args(&w, claim);
    let target = args["path"].as_str().unwrap();
    let source = args["citations"][0]["path"].as_str().unwrap();
    let facts = w.read(source).unwrap();
    let old_path = "04_Requirements/EARLIER.md";
    let old = note(json!({"type":"Reference","id":"EARLIER","title":"Earlier","language":"en","doc_status":"draft"}), &format!("# Earlier\n\n{claim}")).unwrap();
    let prior =
        json!({"path":old_path,"content":old,"expected_hash":null,"citations":args["citations"]});
    let (url, _, requests, task) = server(vec![
        chat("", vec![call(0, "edit", "write_draft", prior)]),
        supported_review(source, &old, &facts),
        chat("Earlier reference saved.", vec![]),
        chat("", vec![call(0, "edit", "write_draft", args.clone())]),
        supported_review(source, args["content"].as_str().unwrap(), &facts),
        chat("Applied.", vec![]),
        chat("Recovered.", vec![]),
        chat("Nothing more.", vec![]),
    ])
    .await;
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&config(url, Protocol::ChatCompletions))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let first = chat_json_output(
        json_chat(&w)
            .arg("Record the reference.")
            .output()
            .await
            .unwrap(),
        0,
        "completed",
    );
    let end = first.last().unwrap();
    assert_eq!(end["continuation"]["saved_drafts"][0]["path"], old_path);
    assert_eq!(end["task"]["artifacts"][0]["path"], old_path);
    assert_eq!(end["task"]["artifacts"][0]["state"], "saved");
    assert_ne!(end["task"]["state"], "done");
    let id = end["session_id"].as_str().unwrap();
    let resume = || {
        let mut cmd = json_chat(&w);
        cmd.args(["--session", id]);
        cmd
    };
    let preview = chat_json_output(
        resume()
            .args(["--preview-drafts", "Draft the PRD."])
            .output()
            .await
            .unwrap(),
        0,
        "waiting_draft_review",
    );
    let token = preview.last().unwrap()["pending"]["preview_id"]
        .as_str()
        .unwrap();
    let exec = &preview.iter().find(|e| e["call_id"] == "edit").unwrap()["execution_id"];
    assert!(exec.is_string());
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let mut legacy: Value = store.load(id).unwrap();
    legacy.as_object_mut().unwrap().remove("operation");
    legacy.as_object_mut().unwrap().remove("chat_objective");
    store.save(id, &legacy).unwrap();
    let inspected = chat_json_output(resume().output().await.unwrap(), 0, "waiting_draft_review");
    assert!(inspected.last().unwrap().get("continuation").is_none());
    assert!(inspected.last().unwrap().get("task").is_none());
    let apply = || {
        let mut cmd = resume();
        cmd.args(["--apply-draft", token]);
        cmd
    };
    let applied = chat_json_output(apply().output().await.unwrap(), 0, "completed");
    let bytes = w.read(target).unwrap();
    assert_eq!(
        applied.last().unwrap()["continuation"]["saved_drafts"],
        json!([{"path":target,"kind":"prd","execution_id":exec,"sha256":hash(bytes.as_bytes())}])
    );
    assert!(!apply().output().await.unwrap().status.success());
    // Model an interruption after the receipt committed but before the legacy
    // session removed the pending call. Recovery consumes the existing receipt.
    legacy["status"] = json!("running");
    store.save(id, &legacy).unwrap();
    let recovered = chat_json_output(resume().output().await.unwrap(), 0, "completed");
    assert_eq!(
        recovered.last().unwrap()["continuation"],
        applied.last().unwrap()["continuation"]
    );
    let next = chat_json_output(resume().output().await.unwrap(), 0, "completed");
    assert_eq!(
        next.last().unwrap()["continuation"]["saved_drafts"],
        json!([])
    );
    assert_eq!(
        store
            .calls(id)
            .unwrap()
            .iter()
            .filter(|c| c.name == "write_draft")
            .count(),
        2
    );
    assert_eq!(w.read(target).unwrap(), bytes);
    assert_eq!(requests.lock().unwrap().len(), 8);
    task.abort();
}

#[tokio::test]
async fn chat_objective_must_reach_the_provider_after_answer_and_reopen() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        // Calibrate with an actual post-answer request, including the fixture
        // governance and clarification receipts. The limit is strictly below 180000.
        let measured = answer_with_objective(&protocol, 16_000, true, false).await;
        let boundary = 16_000 + (180_000 - measured);
        assert_eq!(
            answer_with_objective(&protocol, boundary - 1, true, false).await,
            179_999
        );
        answer_with_objective(&protocol, boundary, true, true).await;
        answer_with_objective(&protocol, 190_000, true, true).await;
        answer_with_objective(&protocol, 190_000, false, false).await;
    }
}

async fn answer_with_objective(
    protocol: &Protocol,
    bytes: usize,
    compact_on_answer: bool,
    blocked: bool,
) -> usize {
    let (_dir, w) = fixture();
    let ask = fixture_reply(
        protocol,
        "",
        vec![call(
            0,
            "owner",
            "ask_clarification",
            json!({"question":"Who owns review?","body":"A named reviewer is required."}),
        )],
    );
    let reply = context_reply(protocol);
    let (url, _, requests, server) = server(vec![ask, reply.clone(), reply]).await;
    let mut cfg = config(url, protocol.clone());
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&cfg).unwrap().as_bytes(),
    )
    .unwrap();
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut session = Session::new(&cfg, "workflow").unwrap();
    const CONDITION: &str = "Preserve delivery condition ALPHA-371.";
    let half = bytes / 2;
    let objective = format!(
        "{}{CONDITION}{}",
        "a".repeat(half),
        "b".repeat(bytes - half - CONDITION.len())
    );
    // Exercise compaction on either side of the original input.
    let pressure = |s: &mut Session| {
        compact_fixture_exchange(
            &mut s.history,
            protocol,
            "large",
            Some(json!({"content":"x".repeat(710_000)})),
        )
    };
    if !compact_on_answer {
        pressure(&mut session);
    }
    rt.input_with_skills(&mut session, &objective, &[], &["pm-review".into()])
        .unwrap();
    let resume = || {
        let mut cmd = json_chat(&w);
        cmd.args(["--session", &session.id]);
        cmd
    };
    let first = chat_json_output(resume().output().await.unwrap(), 0, "waiting_clarification");
    let paused = first.last().unwrap();
    let path = paused["pending"]["questions"][0].as_str().unwrap();
    let mut saved: Session = rt.store.load(&session.id).unwrap();
    if compact_on_answer {
        pressure(&mut saved);
        rt.store.save(&session.id, &saved).unwrap();
    } else {
        assert!(first.iter().any(|e| e["type"] == "context.compacted"));
        // Changing the model on the same endpoint uses portable replay.
        cfg.providers.get_mut("fixture").unwrap().model = "fixture-second".into();
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&cfg).unwrap().as_bytes(),
        )
        .unwrap();
    }
    let output = resume()
        .args(["--answer", path, "Operations owns the review."])
        .output()
        .await
        .unwrap();
    let second = if blocked {
        chat_json_output(output, 2, "failed")
    } else {
        chat_json_output(output, 0, "waiting_clarification")
    };
    assert_eq!(
        second.iter().any(|e| e["type"] == "context.compacted"),
        compact_on_answer
    );
    let end = second.last().unwrap();
    assert_eq!(end["task"]["id"], paused["task"]["id"]);
    assert!(end["task"]["objective"] == objective);
    if blocked {
        assert!(
            end["diagnostic"]
                .as_str()
                .unwrap()
                .contains("full task objective")
        );
        let reopened = chat_json_output(resume().output().await.unwrap(), 2, "failed");
        assert!(reopened.last().unwrap()["task"]["objective"] == objective);
        let stored: Session = rt.store.load(&session.id).unwrap();
        assert_eq!(stored.request_ledger.unwrap().requests.len(), 1);
    }
    let outbound = requests.lock().unwrap();
    assert_eq!(outbound.len(), if blocked { 1 } else { 2 });
    let mut last_size = 0;
    for request in outbound.iter() {
        let (system, messages) = match protocol {
            Protocol::ChatCompletions => (&request["messages"][0]["content"], &request["messages"]),
            Protocol::Responses => (&request["instructions"], &request["input"]),
        };
        assert!(
            system
                .as_str()
                .unwrap()
                .contains(&w.read("90_Agent/Playbooks/08-Review.md").unwrap())
        );
        last_size = system.as_str().unwrap().len();
        if !system.as_str().unwrap().contains(&objective) {
            let ordinal: usize = system
                .as_str()
                .unwrap()
                .split_once("The complete objective is in user message ")
                .unwrap()
                .1
                .split_whitespace()
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let actual = messages
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["role"] == "user")
                .nth(ordinal - 1)
                .unwrap();
            assert_eq!(actual["content"], objective);
        }
    }
    if !compact_on_answer {
        assert_eq!(outbound[1]["model"], "fixture-second");
    }
    server.abort();
    last_size
}

#[tokio::test]
async fn task_skills_follow_explicit_scope_across_cli_reopen() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        atomic_write(
            &w.path(".agents/skills/scope/SKILL.md").unwrap(),
            b"---\nname: scope\ndescription: Check scope\npm_agent:\n  requires: [pm-brd]\n  references: [shared.md]\n---\nSCOPE_METHOD",
        ).unwrap();
        atomic_write(
            &w.path(".agents/skills/scope/shared.md").unwrap(),
            b"SHARED_SCOPE_REFERENCE",
        )
        .unwrap();
        let native = w.path(".agents/skills/pm-brd/SKILL.md").unwrap();
        let brd_skill = std::fs::read_to_string(&native).unwrap();
        let extended = brd_skill.replacen(
            "---\n",
            "---\npm_agent:\n  references: [../scope/shared.md]\n",
            1,
        );
        atomic_write(&native, extended.as_bytes()).unwrap();
        let (url, _, requests, server) = server(
            (0..3)
                .map(|_| fixture_reply(&protocol, "Checked", vec![]))
                .collect(),
        )
        .await;
        let cfg = config(url, protocol.clone());
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&cfg).unwrap().as_bytes(),
        )
        .unwrap();
        let first = chat_json_output(
            json_chat(&w)
                .args(["--skill", "scope", "Check business scope"])
                .output()
                .await
                .unwrap(),
            0,
            "completed",
        )
        .pop()
        .unwrap();
        let id = first["session_id"].as_str().unwrap();
        for (args, same) in [
            (vec!["--session", id], true),
            (vec!["--session", id, "$pm-language Define a term"], false),
        ] {
            let result = chat_json_output(
                json_chat(&w).args(args).output().await.unwrap(),
                0,
                "completed",
            )
            .pop()
            .unwrap();
            assert_eq!(first["task"]["id"] == result["task"]["id"], same);
        }
        let brd = w.read("90_Agent/Playbooks/04-BRD.md").unwrap();
        std::fs::remove_file(w.path("90_Agent/Playbooks/04-BRD.md").unwrap()).unwrap();
        let invalid = json_chat(&w)
            .args(["--session", id, "$scope Use scope"])
            .output()
            .await
            .unwrap();
        assert!(!invalid.status.success());
        assert!(String::from_utf8_lossy(&invalid.stdout).contains("04-BRD.md"));
        atomic_write(
            &w.path("90_Agent/Playbooks/04-BRD.md").unwrap(),
            brd.as_bytes(),
        )
        .unwrap();
        let observed = requests.lock().unwrap();
        assert_eq!(observed.len(), 3);
        for (i, r) in observed.iter().enumerate() {
            let prompt = r["instructions"]
                .as_str()
                .or_else(|| r["messages"][0]["content"].as_str())
                .unwrap();
            eprintln!("{protocol:?} {i} instruction bytes {}", prompt.len());
            assert!(prompt.contains("Check scope"));
            assert_eq!(prompt.contains("SCOPE_METHOD"), i < 2);
            assert_eq!(
                prompt.matches("SHARED_SCOPE_REFERENCE").count(),
                usize::from(i < 2)
            );
            if i == 1 {
                let first = &observed[0];
                assert_eq!(
                    prompt,
                    first["instructions"]
                        .as_str()
                        .or_else(|| first["messages"][0]["content"].as_str())
                        .unwrap()
                );
            }
            for (path, active) in [
                ("90_Agent/Playbooks/04-BRD.md", i < 2),
                ("90_Agent/Playbooks/03-Language.md", i == 2),
                (".agents/skills/pm-workflow/SKILL.md", false),
                ("AGENTS.md", true),
            ] {
                assert_eq!(
                    prompt.matches(&w.read(path).unwrap()).count(),
                    usize::from(active),
                    "{path}"
                );
            }
            assert_eq!(r["tools"], observed[0]["tools"]);
            let names = r["tools"]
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
            assert_eq!(
                names,
                [
                    "query_context",
                    "system_context",
                    "delegate_research",
                    "list_consolidation_candidates",
                    "query_documents_v2",
                    "list_documents",
                    "search_documents",
                    "list_source_files",
                    "read_document",
                    "write_draft",
                    "ask_clarification",
                    "pm",
                    "resolve_clarification"
                ]
            );
        }
        server.abort();
    }
}

#[tokio::test]
async fn explicit_cli_skills_accumulate_on_continue_and_answer() {
    async fn submit(w: &Workspace, args: &[&str], status: &str) -> Value {
        let out = json_chat(w).args(args).output().await.unwrap();
        chat_json_output(out, 0, status).pop().unwrap()
    }
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let ask = call(
            0,
            "owner",
            "ask_clarification",
            json!({"question":"Who owns review?","body":"A named reviewer is required."}),
        );
        let (url, _, requests, server) = server(vec![
            fixture_reply(&protocol, "Ready.", vec![]),
            fixture_reply(&protocol, "", vec![ask]),
            fixture_reply(&protocol, "Recorded.", vec![]),
        ])
        .await;
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&config(url, protocol)).unwrap().as_bytes(),
        )
        .unwrap();
        let first = submit(&w, &["--skill", "pm-review", "Review scope."], "completed").await;
        let id = first["session_id"].as_str().unwrap();
        let waiting = "waiting_clarification";
        let pause = submit(&w, &["--session", id, "--skill", "pm-brd"], waiting).await;
        let question = pause["pending"]["questions"][0].as_str().unwrap();
        let answer = [
            "--session",
            id,
            "--skill",
            "pm-language",
            "--answer",
            question,
            "Operations owns review.",
        ];
        let end = submit(&w, &answer, waiting).await;
        assert_eq!(first["task"]["id"], pause["task"]["id"]);
        assert_eq!(first["task"]["id"], end["task"]["id"]);
        let saved: Session = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap())
            .unwrap()
            .load(id)
            .unwrap();
        assert_eq!(
            saved.selected_skills,
            ["pm-review", "pm-brd", "pm-language"]
        );
        let observed = requests.lock().unwrap();
        assert_eq!(observed.len(), 3);
        for (i, request) in observed.iter().enumerate() {
            let prompt = request["instructions"]
                .as_str()
                .or_else(|| request["messages"][0]["content"].as_str())
                .unwrap();
            for (j, method) in ["08-Review", "04-BRD", "03-Language"].iter().enumerate() {
                let path = format!("90_Agent/Playbooks/{method}.md");
                assert_eq!(prompt.contains(&w.read(&path).unwrap()), j <= i);
                assert_eq!(
                    saved.skill_history[i]
                        .skills
                        .iter()
                        .flat_map(|s| &s.files)
                        .any(|f| f.path == path),
                    j <= i
                );
            }
        }
        server.abort();
    }
}

#[tokio::test]
async fn author_snapshot_keeps_one_exact_read_per_request_across_goal_reopen() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let path = "01_Sources/Assets/step.txt";
        let old = "original-marker ".repeat(40);
        let new = "changed-marker ".repeat(40);
        atomic_write(&w.path(path).unwrap(), old.as_bytes()).unwrap();
        let read = || {
            fixture_reply(
                &protocol,
                "",
                vec![call(0, "reused", "read_document", json!({"path":path}))],
            )
        };
        let (url, queue, requests, server) = server(vec![
            read(),
            read(),
            context_reply(&protocol),
            read(),
            context_reply(&protocol),
        ])
        .await;
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&config(url, protocol)).unwrap().as_bytes(),
        )
        .unwrap();
        let objective = "Compare versions without publishing.";
        let set = goal_output(goal_command(&w).args([
            "set",
            "--stage",
            "review",
            "--objective",
            objective,
            "--draft",
            "04_Requirements/GOAL-REFERENCE.md",
            "--json",
        ]))
        .await;
        let id = set["session_id"].as_str().unwrap();
        for expected in [3, 5] {
            let result = chat_json_output(
                json_chat(&w)
                    .args(["--session", id])
                    .output()
                    .await
                    .unwrap(),
                0,
                "completed",
            );
            assert_eq!(result.last().unwrap()["task"]["id"], set["task"]["id"]);
            assert_eq!(requests.lock().unwrap().len(), expected);
            atomic_write(&w.path(path).unwrap(), new.as_bytes()).unwrap();
        }
        let saved: Session = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap())
            .unwrap()
            .load(id)
            .unwrap();
        assert_eq!(
            serde_json::to_string(&saved.history)
                .unwrap()
                .matches(&old)
                .count(),
            2
        );
        assert!(queue.lock().unwrap().is_empty());
        let wire = requests.lock().unwrap();
        for (i, request) in wire.iter().enumerate() {
            let text = request.to_string();
            assert!(
                text.contains(objective) && text.contains("Never infer missing business facts")
            );
            assert_eq!(text.matches(&old).count(), usize::from(i >= 1));
            assert_eq!(text.matches(&new).count(), usize::from(i == 4));
            assert_eq!(text.contains("identical_to_read_document_result"), i >= 2);
            if i >= 2 {
                let items = request
                    .get("input")
                    .unwrap_or(&request["messages"])
                    .as_array()
                    .unwrap();
                let results = items
                    .iter()
                    .filter(|m| m["role"] == "tool" || m["type"] == "function_call_output")
                    .map(|m| {
                        serde_json::from_str::<Value>(
                            m.get("output").unwrap_or(&m["content"]).as_str().unwrap(),
                        )
                        .unwrap()
                    })
                    .collect::<Vec<_>>();
                let pointer = &results[1];
                let ordinal =
                    pointer["identical_to_read_document_result_in_this_request_counting_from_one"]
                        .as_u64()
                        .unwrap() as usize;
                assert_eq!(ordinal, 1);
                let full = &results[ordinal - 1];
                assert_eq!(full["content"], old);
                assert_eq!(pointer["path"], full["path"]);
                assert_eq!(pointer["sha256"], full["sha256"]);
            }
            assert_eq!(request["tools"], wire[0]["tools"]);
        }
        server.abort();
    }
}

#[tokio::test]
async fn native_contract_chat() {
    native_contract(Protocol::ChatCompletions).await
}
#[tokio::test]
async fn native_contract_responses() {
    native_contract(Protocol::Responses).await
}
async fn native_contract(protocol: Protocol) {
    for case in [
        "contained",
        "wrong",
        "revision",
        "partial",
        "repaired",
        "corrected",
        "decision",
        "mechanical",
    ] {
        let (_dir, w) = fixture();
        let mut args = grounding_args(&w, "");
        let source = "01_Sources/Assets/grounding.txt";
        let facts = "Use a manual waitlist.\nRanking exceptions remain pending.\nRetention remains pending.";
        atomic_write(&w.path(source).unwrap(), facts.as_bytes()).unwrap();
        args["citations"][0]["sha256"] = json!(hash(facts.as_bytes()));
        let (kind, id, path) = if matches!(case, "wrong" | "corrected") {
            ("brd", "BRD-WAIT", "02_Domain/BOOK-PRINT-BRD.md")
        } else {
            ("glossary", "GLOSS-WAIT", "02_Domain/GLOSS-WAIT.md")
        };
        let claim = match case {
            "revision" => "Phase two will decide whether to adopt automatic backfill.",
            "mechanical" => "The workflow has no external identifier.",
            "decision" => "A spot is reserved for 48 hours.",
            _ => "Use a manual waitlist.",
        };
        args["path"] = json!(path);
        args["content"]=json!(note(json!({"type":kind,"id":id,"title":"Waitlist","language":w.language().unwrap(),"doc_status":"draft","version":1}),&format!("# Waitlist\n\n{claim}\nRetention remains pending.")).unwrap());
        let span = |lo, hi| json!({"source_id":1,"start_line":lo,"end_line":hi});
        let mut review = json!({"decision":"supported","checked_sources":[1],"question":"","body":"","findings":[],
        "assessments":[{"unit_id":1,"classification":"structural","rationale":"Heading","evidence":[]},
        {"unit_id":2,"classification":"supported","rationale":"Manual policy","evidence":[span(1,3),span(3,3)]},
        {"unit_id":3,"classification":"supported","rationale":"Pending retention","evidence":[span(3,3)]}]});
        if matches!(case, "revision" | "decision" | "mechanical") {
            review["decision"] = json!("revise_draft");
            review["assessments"][1] = json!({"unit_id":2,"classification":"needs_clarification","rationale":"No adoption mandate","evidence":[span(1,3)]});
            review["findings"] = json!([{"unit_id":2,"decision_impact":"wording","reason":"Remove invented adoption review. Only exceptions and retention were deferred.","question":null,"suggestion":null,"deferred_until":null}]);
            if case == "decision" {
                review["decision"] = json!("needs_clarification");
                review["question"] = json!("How long should a spot be reserved?");
                review["body"] = json!(
                    "The waitlist policy leaves retention pending. The reservation deadline changes when the next person may be invited."
                );
                review["findings"][0]["question"] = review["question"].clone();
                review["findings"][0]["decision_impact"] = json!("decision");
                review["findings"][0]["reason"] = review["body"].clone();
                review["assessments"][1]["rationale"] = json!("No retention period supplied.");
            } else if case == "mechanical" {
                review["findings"][0]["reason"] = json!(
                    "Remove unsupported absence claim. Identifier mapping does not affect waitlist policy."
                );
                review["assessments"][1]["rationale"] = json!("No mapping supplied.");
            }
            if protocol == Protocol::ChatCompletions {
                review["findings"][0]
                    .as_object_mut()
                    .unwrap()
                    .retain(|_, v| !v.is_null());
            }
        }
        if matches!(case, "partial" | "repaired") {
            review["assessments"][1]["evidence"] = json!([span(1, 2), span(2, 3)]);
        }
        let reply = |id, name, args| fixture_reply(&protocol, "", vec![call(0, id, name, args)]);
        let mut script = vec![reply("draft", "write_draft", args.clone())];
        let corrected = "04_Requirements/BRD-WAIT.md";
        if case == "corrected" {
            args["path"] = json!(corrected);
            script.push(reply("corrected", "write_draft", args));
        }
        if case != "wrong" {
            script.push(reply("review", "submit_grounding_review", review.clone()));
        }
        if matches!(case, "partial" | "repaired") {
            if case == "repaired" {
                review["assessments"][1]["evidence"] = json!([span(1, 1)]);
            }
            script.push(reply("retry", "submit_grounding_review", review));
        }
        script.push(fixture_reply(&protocol, "Done.", vec![]));
        let (url, _, requests, task) = server(script).await;
        let cfg = w.path(".pm-agent/config.toml").unwrap();
        atomic_write(
            &cfg,
            toml::to_string(&config(url, protocol.clone()))
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_pm-agent"))
            .arg("--vault")
            .arg(&w.root)
            .arg("--config")
            .arg(&cfg)
            .args(["chat", "Document the manual waitlist."])
            .output()
            .await
            .unwrap();
        let db = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let s = db.load::<Session>(&db.sessions().unwrap()[0].0).unwrap();
        let req = requests.lock().unwrap();
        assert_eq!(
            s.questions.len(),
            usize::from(case == "decision"),
            "{case} {:?}",
            s.error
        );
        assert_eq!(
            w.path(corrected).unwrap().exists(),
            case == "corrected",
            "{case} {:?}",
            s.error
        );
        let author = req[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.get("function").unwrap_or(t))
            .find(|t| t["name"] == "write_draft")
            .unwrap();
        let rules: Value = serde_json::from_str(
            author["parameters"]["properties"]["path"]["description"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(rules["brd"]["create"], "04_Requirements/BRD-<key>.md");
        assert!(
            rules["roots"]
                .as_array()
                .unwrap()
                .contains(&json!("02_Domain/"))
        );
        assert_eq!(
            w.path(path).unwrap().exists(),
            matches!(case, "contained" | "repaired"),
            "{case} {:?} {:?}",
            s.error,
            s.draft_reviews.iter().map(|r| &r.error).collect::<Vec<_>>()
        );
        match case {
            "wrong" => {
                assert!(s.draft_reviews.is_empty());
                assert_eq!(req.len(), 2);
                assert!(
                    req[1]
                        .to_string()
                        .contains("Retry with the existing unique BRD")
                );
            }
            "decision" => {
                assert!(
                    w.read(&s.questions[0].path)
                        .unwrap()
                        .contains("How long should a spot be reserved?")
                );
            }
            "corrected" => {
                assert_eq!(s.draft_reviews.len(), 1);
                assert_eq!(s.draft_reviews[0].packet.path, corrected);
            }
            "contained" => {
                assert_eq!(req.len(), 3);
                let obs = &s.draft_reviews[0];
                assert_eq!(obs.packet_sha256, obs.packet.fingerprint().unwrap());
                let raw: Value = serde_json::from_str(
                    obs.response.as_ref().unwrap()["calls"][0]["arguments"]
                        .as_str()
                        .unwrap(),
                )
                .unwrap();
                assert_eq!(
                    raw["assessments"][1]["evidence"],
                    json!([span(1, 3), span(3, 3)])
                );
                let a = &s.draft_reviews[0].review.as_ref().unwrap().assessments;
                assert_eq!(a[1].evidence.len(), 1);
                assert_eq!(a[1].evidence[0].quote, facts);
                assert_eq!(a[2].evidence.len(), 1);
            }
            "partial" | "repaired" => {
                assert_eq!(s.draft_reviews.len(), 2);
                assert!(req[2].to_string().contains("Partial overlap"));
            }
            _ => {
                let wire = req[1].to_string();
                assert!(
                    wire.contains("decision_scope")
                        && wire.contains("Deferring timing or exceptions")
                        && wire.contains("needs_decision")
                        && wire.contains("revise_draft")
                );
                assert_eq!(
                    serde_json::to_value(&s.draft_reviews[0]).unwrap()["outcome"],
                    "revision_required"
                );
            }
        }
        assert_eq!(
            output.status.success(),
            case != "partial",
            "{case} {:?}",
            output
        );
        task.abort();
    }
}

#[tokio::test]
async fn brd_target_discovery_and_scope_require_exact_unique_identity() {
    use pm_agent::grounding::Packet;
    let (_dir, w) = fixture();
    let mut args = grounding_args(&w, "");
    let path = "04_Requirements/Course signup.md";
    let draft = |kind, id| {
        note(json!({"type":kind,"title":"Waitlist","id":id,"version":1,"doc_status":"draft","language":"en"}),"# Waitlist").unwrap()
    };
    let content = draft("brd", "BRD-SIGNUP");
    args["content"] = json!(content);
    let scope = |path: &str| {
        pm_agent::clarification::ask_metadata(
            &w,
            &json!({"question":"Which ranking?","blocking_scope":"records","affected_paths":[path]}),
            "QUESTION-ONE",
            "test",
        )
    };
    for invalid in [
        "02_Domain/BRD-SIGNUP.md",
        "04_Requirements/../BRD-SIGNUP.md",
        "04_Requirements/./BRD-SIGNUP.md",
        "04_Requirements//BRD-SIGNUP.md",
        "04_Requirements/Baselines/BRD-SIGNUP.md",
        "04_Requirements/BRD-SIGNUP|alias.md",
    ] {
        args["path"] = json!(invalid);
        assert!(Packet::prepare(&w, &args).is_err(), "{invalid}");
        assert!(scope(invalid).is_err(), "{invalid}");
    }
    let pbi = "05_Backlog/PBI-WAIT.md";
    scope(pbi).unwrap();
    atomic_write(&w.path(pbi).unwrap(), draft("pbi", "PBI-WAIT").as_bytes()).unwrap();
    scope(pbi).unwrap();
    let canonical = "04_Requirements/BRD-SIGNUP.md";
    args["path"] = json!(canonical);
    Packet::prepare(&w, &args).unwrap();
    scope(canonical).unwrap();
    atomic_write(&w.path(path).unwrap(), content.as_bytes()).unwrap();
    assert!(Packet::prepare(&w, &args).is_err());
    assert!(scope(canonical).is_err());
    let query = || async {
        tools::execute(
            &w,
            "query_documents_v2",
            &json!({"type":"brd","query":"BRD-SIGNUP"}),
        )
        .await
        .unwrap()
    };
    let row = &query().await["documents"][0];
    assert_eq!(
        row["draft_target"],
        json!({"kind":"brd","path":path,"id":"BRD-SIGNUP","expected_hash":hash(content.as_bytes())})
    );
    args["path"] = json!(path);
    args["expected_hash"] = row["sha256"].clone();
    Packet::prepare(&w, &args).unwrap();
    atomic_write(&w.path(canonical).unwrap(), content.as_bytes()).unwrap();
    assert!(Packet::prepare(&w, &args).is_err());
    assert!(
        query().await["documents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d.get("draft_target").is_none())
    );
    let other = draft("prd", "PRD-OTHER");
    atomic_write(&w.path(canonical).unwrap(), other.as_bytes()).unwrap();
    args["path"] = json!(canonical);
    args["expected_hash"] = json!(hash(other.as_bytes()));
    assert!(Packet::prepare(&w, &args).is_err());
}
fn reviewed_write(w: &Workspace, protocol: &Protocol, args: &Value, id: &str) -> [String; 2] {
    let source = args["citations"][0]["path"].as_str().unwrap();
    let review = json!({"decision":"supported","checked_sources":[source],"assessments":assessment_values(args["content"].as_str().unwrap(),source,&w.read(source).unwrap()),"findings":[],"question":"","body":""});
    [
        fixture_reply(protocol, "", vec![call(0, id, "write_draft", args.clone())]),
        fixture_reply(
            protocol,
            "",
            vec![call(0, "review", "submit_grounding_review", review)],
        ),
    ]
}

#[tokio::test]
async fn explicit_preview_survives_goal_and_reopen_for_each_candidate() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for goal in [true, false] {
            let (_dir, w) = fixture();
            let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
            let path = args["path"].as_str().unwrap();
            let mut plan = args.clone();
            let next = "09_Operations/PLAN-GROUND.md";
            plan["path"] = json!(next);
            plan["content"] = json!(
                args["content"]
                    .as_str()
                    .unwrap()
                    .replace("PRD-GROUND", "PLAN-GROUND")
                    .replace("\"prd\"", "\"plan\"")
            );
            let (url, queue, requests, server) = server(
                [
                    reviewed_write(&w, &protocol, &args, "prd"),
                    reviewed_write(&w, &protocol, &plan, "plan"),
                ]
                .concat(),
            )
            .await;
            atomic_write(
                &w.path(".pm-agent/config.toml").unwrap(),
                toml::to_string(&config(url, protocol.clone()))
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
            let mut cmd = json_chat(&w);
            if goal {
                let set = goal_output(goal_command(&w).args([
                    "set",
                    "--objective",
                    "Prepare both drafts.",
                    "--draft",
                    path,
                    "--draft",
                    next,
                    "--json",
                ]))
                .await;
                cmd.args(["--session", set["session_id"].as_str().unwrap()]);
            }
            let out = cmd
                .args(["--preview-drafts", "Prepare both drafts."])
                .output()
                .await
                .unwrap();
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let id = store.sessions().unwrap()[0].0.clone();
            let load = || store.load::<Session>(&id).unwrap();
            assert!(!w.path(path).unwrap().exists());
            chat_json_output(out, 0, "waiting_draft_review");
            let first = load().draft_preview.unwrap();
            let resume = |options: &[&str]| {
                let mut cmd = json_chat(&w);
                cmd.args(["--session", &id]).args(options);
                async move { cmd.output().await.unwrap() }
            };
            chat_json_output(resume(&[]).await, 0, "waiting_draft_review");
            assert_eq!(load().draft_preview.unwrap().id, first.id);
            assert_eq!(requests.lock().unwrap().len(), 2);
            chat_json_output(
                resume(&["--apply-draft", &first.id]).await,
                0,
                "waiting_draft_review",
            );
            let saved = load();
            assert_eq!(
                w.read(path).unwrap(),
                saved.draft_reviews[0].packet.candidate
            );
            let second = saved.draft_preview.unwrap();
            assert_eq!(second.path, next);
            assert_ne!(second.id, first.id);
            assert!(!resume(&["--apply-draft", &first.id]).await.status.success());
            assert!(resume(&["--deny"]).await.status.success());
            assert!(load().draft_preview.is_none());
            assert!(!w.path(next).unwrap().exists());
            assert_eq!(requests.lock().unwrap().len(), 4);
            if !goal {
                queue
                    .lock()
                    .unwrap()
                    .extend(reviewed_write(&w, &protocol, &plan, "independent"));
                queue
                    .lock()
                    .unwrap()
                    .push_back(fixture_reply(&protocol, "Saved.", vec![]));
                chat_json_output(
                    resume(&["Start a separate plan task."]).await,
                    0,
                    "completed",
                );
                assert_eq!(
                    w.read(next).unwrap(),
                    load().draft_reviews.last().unwrap().packet.candidate
                );
            }
            server.abort();
        }
    }
}
#[tokio::test]
async fn sprint_changes_require_exact_confirmation_but_same_assignment_edits_save() {
    let (_dir, w) = fixture();
    let path = "05_Backlog/PBI-WORK.md";
    let source = "01_Sources/Assets/work.txt";
    let facts = "Work, owner Pat, Dev estimate 1/2/3. Sprint options 2 or 3.";
    let pin = hash(facts.as_bytes());
    atomic_write(&w.path(source).unwrap(), facts.as_bytes()).unwrap();
    let (url, queue, requests, server) = server(vec![]).await;
    let protocol = Protocol::ChatCompletions;
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&config(url, protocol.clone()))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    for (i, sprint) in [Some(2), Some(2), Some(2), Some(3), Some(3), None]
        .into_iter()
        .enumerate()
    {
        let before = w.read(path).ok();
        let expected = before.as_ref().map(|s| hash(s.as_bytes()));
        let draft=note(json!({"type":"pbi","id":"PBI-WORK","doc_status":"draft","title":format!("Work {i}"),"language":w.language().unwrap(),"delivery_status":"proposed","owner":"Pat","sprint":sprint}),"# Work\n\n## Estimates\n\n| Role | O | M | P |\n|---|---|---|---|\n| Dev | 1 | 2 | 3 |").unwrap();
        let args = json!({"path":path,"expected_hash":expected,"content":draft,"citations":[{"path":source,"sha256":pin}]});
        queue
            .lock()
            .unwrap()
            .extend(reviewed_write(&w, &protocol, &args, "schedule"));
        if i > 0 && i != 3 {
            queue.lock().unwrap().push_back(chat("Saved.", vec![]));
        }
        let count = requests.lock().unwrap().len();
        let out = json_chat(&w)
            .arg("Draft the work item.")
            .output()
            .await
            .unwrap();
        let state = if i == 2 {
            "completed"
        } else {
            "waiting_draft_review"
        };
        let result = chat_json_output(out, 0, state);
        let id = result.last().unwrap()["session_id"].as_str().unwrap();
        let load = || store.load::<Session>(id).unwrap();
        let reviewed = load();
        let candidate = &reviewed.draft_reviews[0].packet.candidate;
        if i != 2 {
            assert_eq!(requests.lock().unwrap().len(), count + 2);
            assert_eq!(w.read(path).ok(), before);
            assert!(
                w.save_draft(
                    path,
                    &draft,
                    expected.as_deref(),
                    args["citations"].as_array().unwrap()
                )
                .is_err()
            );
            let token = &reviewed.draft_preview.unwrap().id;
            if i == 0 {
                assert!(
                    json_chat(&w)
                        .args(["--session", id, "--deny"])
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
                assert_eq!(w.read(path).ok(), before);
                continue;
            }
            if i == 3 {
                atomic_write(&w.path(source).unwrap(), b"changed").unwrap();
                assert!(
                    !json_chat(&w)
                        .args(["--session", id, "--apply-draft", token])
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
                assert_eq!(w.read(path).ok(), before);
                atomic_write(&w.path(source).unwrap(), facts.as_bytes()).unwrap();
                assert!(
                    !json_chat(&w)
                        .args(["--session", id, "--apply-draft", token])
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
                assert_eq!(w.read(path).ok(), before);
                assert_eq!(requests.lock().unwrap().len(), count + 2);
                continue;
            }
            chat_json_output(
                json_chat(&w)
                    .args(["--session", id, "--apply-draft", token])
                    .output()
                    .await
                    .unwrap(),
                0,
                "completed",
            );
        }
        assert_eq!(requests.lock().unwrap().len(), count + 3);
        assert_eq!(w.read(path).unwrap(), *candidate);
        let (meta, _) = workspace::parse_note(candidate).unwrap();
        assert_eq!(meta["sprint"], json!(sprint));
        assert_eq!(meta["version"], i - usize::from(i > 3));
        assert_eq!(meta["delivery_status"], "proposed");
    }
    server.abort();
}

#[tokio::test]
async fn active_goal_keeps_preview_across_ordinary_followups_until_replaced() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let (_dir, w) = fixture();
        let mut args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
        let path = args["path"].as_str().unwrap().to_owned();
        let summary = fixture_reply(&protocol, "Ready to draft.", vec![]);
        let (url, queue, requests, server) = server(vec![summary.clone()]).await;
        atomic_write(
            &w.path(".pm-agent/config.toml").unwrap(),
            toml::to_string(&config(url, protocol.clone()))
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let set = goal_output(goal_command(&w).args([
            "set",
            "--objective",
            "Prepare and validate.",
            "--draft",
            &path,
            "--validate",
            "--json",
        ]))
        .await;
        let id = set["session_id"].as_str().unwrap();
        let task = &set["task"]["id"];
        let run = |options: &[&str]| {
            let mut cmd = json_chat(&w);
            cmd.args(["--session", id]).args(options);
            async move { cmd.output().await.unwrap() }
        };
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let load = || store.load::<Session>(id).unwrap();
        let events = chat_json_output(
            run(&["--preview-drafts", "Summarize first."]).await,
            0,
            "completed",
        );
        assert_eq!(&events.last().unwrap()["task"]["id"], task);
        let denied = run(&[
            "--decision-draft",
            "create",
            "QUESTION-1",
            "04_Requirements/BRD-A.md",
        ])
        .await;
        assert!(!denied.status.success());
        assert!(String::from_utf8_lossy(&denied.stdout).contains("active Goal"));
        let mut cancelled = None;
        for compact in [false, true] {
            if compact {
                let mut session = load();
                compact_fixture_exchange(
                    &mut session.history,
                    &protocol,
                    "old",
                    Some(json!({"content":"obsolete transcript data ".repeat(32000)})),
                );
                store.save(id, &session).unwrap();
            }
            let count = requests.lock().unwrap().len();
            queue
                .lock()
                .unwrap()
                .extend(reviewed_write(&w, &protocol, &args, "proposal"));
            queue.lock().unwrap().push_back(summary.clone());
            let out = run(&["繼續同一個 Goal，依剛才的來源起草需求"]).await;
            assert!(!w.path(&path).unwrap().exists());
            let events = chat_json_output(out, 0, "waiting_draft_review");
            if compact {
                assert!(events.iter().any(|e| e["type"] == "context.compacted"));
            }
            assert_eq!(&events.last().unwrap()["task"]["id"], task);
            assert_eq!(requests.lock().unwrap().len(), count + 2);
            if !compact {
                assert!(run(&["--deny"]).await.status.success());
                cancelled = Some(
                    events.last().unwrap()["pending"]["preview_id"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                );
                let resumed = chat_json_output(run(&[]).await, 0, "completed");
                assert_eq!(&resumed.last().unwrap()["task"]["id"], task);
                continue;
            }
            let saved = load();
            let preview = saved.draft_preview.unwrap();
            let stale = cancelled.as_deref().unwrap();
            assert_ne!(preview.id, stale);
            assert!(!run(&["--apply-draft", stale]).await.status.success());
            assert!(!w.path(&path).unwrap().exists());
            let candidate = &saved.draft_reviews.last().unwrap().packet.candidate;
            let events =
                chat_json_output(run(&["--apply-draft", &preview.id]).await, 0, "completed");
            let end = events.last().unwrap();
            assert_eq!(&end["task"]["id"], task);
            assert_eq!(w.read(&path).unwrap(), *candidate);
            assert_eq!(
                end["goal"]["drafts"][0]["receipt"]["sha256"],
                hash(candidate.as_bytes())
            );
        }
        goal_output(goal_command(&w).args(["clear", "--session", id, "--json"])).await;
        let next = goal_output(goal_command(&w).args([
            "set",
            "--session",
            id,
            "--objective",
            "Revise the draft.",
            "--draft",
            &path,
            "--json",
        ]))
        .await;
        assert_ne!(&next["task"]["id"], task);
        let old = w.read(&path).unwrap();
        args["content"] = json!(old.replace("Grounding fixture", "Updated fixture"));
        args["expected_hash"] = json!(hash(old.as_bytes()));
        queue
            .lock()
            .unwrap()
            .extend(reviewed_write(&w, &protocol, &args, "revision"));
        queue.lock().unwrap().push_back(summary);
        chat_json_output(run(&["Revise the title."]).await, 0, "completed");
        assert!(load().draft_preview.is_none());
        assert_eq!(
            workspace::parse_note(&w.read(&path).unwrap()).unwrap().0["version"],
            2
        );
        server.abort();
    }
}

#[tokio::test]
async fn explicit_skill_and_preview_keep_the_same_author_contract() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        let mut expected_tools = None;
        for mode in ["plain", "flag", "marker", "named"] {
            let (_d, w) = fixture();
            let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
            let path = args["path"].as_str().unwrap();
            let mut replies = reviewed_write(&w, &protocol, &args, "write").to_vec();
            replies.push(fixture_reply(&protocol, "Saved.", vec![]));
            let (url, _, requests, server) = server(replies).await;
            atomic_write(
                &w.path(".pm-agent/config.toml").unwrap(),
                toml::to_string(&config(url, protocol.clone()))
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
            let mut cmd = json_chat(&w);
            let prompt = "$pm-prd Draft the duration requirements.";
            match mode {
                "flag" => cmd.args(["--preview-drafts", prompt]),
                "marker" => cmd.arg(format!("[preview-drafts] {prompt}")),
                "named" => cmd.args([
                    "--preview-drafts",
                    "--skill",
                    "pm-prd",
                    "Draft the duration requirements.",
                ]),
                _ => cmd.arg(prompt),
            };
            let output = cmd.output().await.unwrap();
            let paused = mode != "plain";
            let end = chat_json_output(
                output,
                0,
                if paused {
                    "waiting_draft_review"
                } else {
                    "completed"
                },
            )
            .pop()
            .unwrap();
            let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let id = end["session_id"].as_str().unwrap();
            let saved = store.load::<Session>(id).unwrap();
            let req = requests.lock().unwrap()[0].clone();
            let instr = req["instructions"]
                .as_str()
                .or_else(|| req["messages"][0]["content"].as_str())
                .unwrap();
            let tools = req["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| {
                    x["name"]
                        .as_str()
                        .or_else(|| x["function"]["name"].as_str())
                        .unwrap()
                })
                .collect::<Vec<_>>();
            assert_eq!(saved.selected_skills, ["pm-prd"]);
            assert!(instr.contains("Hand off a linked PRD"));
            assert!(instr.contains("Model scenarios and target workflows"));
            assert!(tools.contains(&"write_draft"));
            assert_eq!(
                expected_tools.get_or_insert_with(|| req["tools"].clone()),
                &req["tools"]
            );
            assert_eq!(w.path(path).unwrap().exists(), !paused);
            if paused {
                let token = saved.draft_preview.unwrap().id;
                assert!(
                    !json_chat(&w)
                        .args(["--session", id, "--apply-draft", "wrong"])
                        .output()
                        .await
                        .unwrap()
                        .status
                        .success()
                );
                assert!(!w.path(path).unwrap().exists());
                chat_json_output(
                    json_chat(&w)
                        .args(["--session", id, "--apply-draft", &token])
                        .output()
                        .await
                        .unwrap(),
                    0,
                    "completed",
                );
            }
            assert_eq!(
                w.read(path).unwrap(),
                saved.draft_reviews[0].packet.candidate
            );
            assert_eq!(requests.lock().unwrap().len(), 3);
            server.abort();
        }
    }
}

#[tokio::test]
async fn managed_publication_replay() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        managed_adoption(protocol.clone(), true).await;
        managed_adoption(protocol, false).await;
    }
}

async fn managed_adoption(protocol: Protocol, selected: bool) {
    replay_adoption(protocol, selected, false).await;
}

#[tokio::test]
async fn ordinary_five_target_publication_survives_reviewed_successors() {
    replay_adoption(Protocol::Responses, false, true).await;
}

async fn replay_adoption(protocol: Protocol, selected: bool, overlap: bool) {
    let (_dir, w) = fixture();
    if !selected || protocol == Protocol::Responses {
        delivery_focus(&w);
    }
    let fact = "Print booking receipts.";
    let src = format!("01_Sources/Assets/{}.md", hash(fact.as_bytes()));
    let src = src.as_str();
    atomic_write(&w.path(src).unwrap(), fact.as_bytes()).unwrap();
    let brd = "04_Requirements/BRD-PRINT.md";
    let prd = "04_Requirements/PRD-PRINT.md";
    let req = "04_Requirements/REQ-PRINT.md";
    let mut rows = vec![
        (brd, "brd", json!({}), vec![]),
        (prd, "prd", json!({"parents":["BRD-PRINT"]}), vec![brd]),
        (
            req,
            "requirement",
            json!({"requirement_kind":"FR","parents":["PRD-PRINT"]}),
            vec![prd, brd],
        ),
        (
            "05_Backlog/PBI-PRINT.md",
            "pbi",
            json!({"work_type":"feature","parents":["PRD-PRINT"],"satisfies":["REQ-PRINT"],"delivery_status":"proposed"}),
            vec![req, prd, brd],
        ),
        (
            "08_Verification/Cases/TC-PRINT.md",
            "testcase",
            json!({"requirements":["REQ-PRINT"],"covers_ac":["PBI-PRINT#AC-01"]}),
            vec![req, prd, brd, "05_Backlog/PBI-PRINT.md"],
        ),
        (
            "09_Operations/PLAN-PRINT.md",
            "delivery_plan",
            json!({"advisory_only":true}),
            vec![],
        ),
    ];
    if selected || overlap {
        rows.push((
            "05_Backlog/PBI-ENABLE.md",
            "pbi",
            json!({"work_type":"enabler","delivery_status":"proposed"}),
            vec![],
        ));
    }
    let affected = if selected { &rows[1..] } else { &rows[1..2] };
    let paths = if overlap {
        vec![brd, prd, rows[3].0, rows[5].0, rows[6].0]
    } else {
        affected.iter().map(|r| r.0).collect::<Vec<_>>()
    };
    let b2 = "01_Sources/Assets/acceptance.md";
    let b3 = "01_Sources/Assets/estimates.md";
    for (p, text) in [
        (b2, "Preserve the existing room and time."),
        (b3, "Estimates cover the display-only change."),
    ] {
        atomic_write(&w.path(p).unwrap(), text.as_bytes()).unwrap();
    }
    let body = if overlap {
        format!(
            "Receipt printing per [[{src}]] and [[{b2}]]. Estimate per [[{b3}]]. Existing pending drafts [[{brd}]], [[{prd}]] and [[{}]].",
            rows[5].0
        )
    } else {
        format!("Receipt printing per [[{src}]].")
    };
    let draft = |path: &str, kind: &str, extra: &Value, text: &str| {
        let id = Path::new(path).file_stem().unwrap().to_str().unwrap();
        let mut m = json!({"type":kind,"id":id,"title":"Receipt printing","version":1,"language":w.language().unwrap(),"doc_status":"draft","contexts":["test"],"owner":"Operations","evidence":["EVD-REG"]});
        m.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let text = match kind {
            "pbi" => format!("AC-01: {text}"),
            "testcase" => {
                format!("Print a legacy booking without a number and check AC-01. {text}")
            }
            _ => text.to_owned(),
        };
        note(m, &format!("# Receipt printing\n\n{text}")).unwrap()
    };
    for (path, kind, meta, _) in &rows {
        let file = w.path(path).unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut initial = meta.clone();
        if overlap {
            let mut original = vec![src, b2];
            if *path == prd {
                original.push(brd);
            }
            if matches!(*kind, "pbi" | "delivery_plan" | "testcase") {
                original.push(b3);
            }
            initial["sources"] = Value::Array(
                original
                    .iter()
                    .map(|p| json!({"resource":p,"sha256":hash(w.read(p).unwrap().as_bytes())}))
                    .collect(),
            );
        }
        atomic_write(&file, draft(path, kind, &initial, fact).as_bytes()).unwrap();
    }
    let reply =
        |name: &str, args: Value| fixture_reply(&protocol, "", vec![call(0, "repeat", name, args)]);
    let ids = paths
        .iter()
        .map(|path| Path::new(path).file_stem().unwrap().to_str().unwrap())
        .collect::<Vec<_>>();
    let (url,queue,observed,server)=server(vec![reply("ask_clarification",json!({"question":"How should legacy receipts print?","body":body,"blocking_scope":"records","decision_impact":"decision","affected_ids":ids,"draft_context":paths}))]).await;
    let cfg = config(url, protocol.clone());
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&cfg).unwrap().as_bytes(),
    )
    .unwrap();
    let rt = Runtime::open(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "workflow").unwrap();
    rt.input(
        &mut s,
        "$pm-workflow Revise the receipt drafts.\nDeliverables: PRD -> REQ -> PBI -> TC -> plan",
    )
    .unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        s.status,
        Status::WaitingClarification,
        "{:?}",
        s.history.last()
    );
    let q = s.questions[0].path.clone();
    let decision = "Print unnumbered on receipts missing a booking number.";
    rt.answer(&mut s, &q, decision).unwrap();
    queue.lock().unwrap().extend([
        reply(
            "resolve_clarification",
            json!({"path":q,"disposition":"decision","resolution":decision}),
        ),
        fixture_reply(&protocol, "Staged.", vec![]),
    ]);
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    confirm_phase(&w, &rt.store, &mut s);
    let original = serde_json::to_value(s.task_status(&w).unwrap()).unwrap();
    let published = w.read(&q).unwrap();
    let question = workspace::parse_note(&published).unwrap().0;
    let id = question["id"].as_str().unwrap();
    let digest = hash(published.as_bytes());
    assert!(
        serde_json::to_value(&s).unwrap()["phase"]["published_scope"][&digest]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == prd)
    );
    let asset = question["answer_path"].as_str().unwrap();
    let answer = w.read(asset).unwrap();
    let cli = DecisionFixture {
        w: &w,
        session: &s.id,
        q: &q,
        queue: &queue,
        observed: &observed,
    };
    // A published ID cannot move its pinned authority to a new path.
    let requests = observed.lock().unwrap().len();
    for path in paths.iter().filter(|_| !overlap) {
        let moved = path.replace(".md", "-MOVED.md");
        let bytes = w.read(path).unwrap();
        let old = w.path(path).unwrap();
        let new = w.path(&moved).unwrap();
        std::fs::rename(&old, &new).unwrap();
        let choices = cli.chat(&["--decision-draft", "list"], true).await;
        assert!(
            !choices["available"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["target"] == moved),
            "{moved}"
        );
        assert!(
            choices["blocked"].as_array().unwrap().iter().any(|r| r
                .as_str()
                .is_some_and(|r| r.contains(path) && r.contains("Restore"))),
            "{choices}"
        );
        cli.chat(&["--decision-draft", "revise", id, &moved], false)
            .await;
        assert_eq!(observed.lock().unwrap().len(), requests);
        assert!(!old.exists());
        if *path == prd {
            // The original path is also unusable with a different or duplicate ID.
            for replacement in [bytes.replace("PRD-PRINT", "PRD-OTHER"), bytes.clone()] {
                atomic_write(&old, replacement.as_bytes()).unwrap();
                cli.chat(&["--decision-draft", "revise", id, path], false)
                    .await;
                assert_eq!(w.read(path).unwrap(), replacement);
                assert_eq!(observed.lock().unwrap().len(), requests);
            }
        }
        assert_eq!(w.read(&moved).unwrap(), bytes);
        std::fs::rename(new, old).unwrap();
    }
    let pin = |p: &str| json!({"path":p,"sha256":hash(w.read(p).unwrap().as_bytes())});
    let original_prd = pin(prd);
    if overlap {
        // The independent enabler can advance before refreshing the stale PRD.
        let sibling = rows.pop().unwrap();
        rows.insert(1, sibling);
    }
    let start = usize::from(!overlap);
    let mut reflected = 0;
    for (i, (path, kind, meta, parents)) in rows[start..].iter().enumerate() {
        if overlap && i == 1 {
            assert_eq!(pin(prd), original_prd);
            let unchanged = pin(req);
            let calls = rt.store.calls(&s.id).unwrap().len();
            let mut blocked = json!({"path":req,"expected_hash":unchanged["sha256"],"content":draft(req,"requirement",&json!({"requirement_kind":"FR","parents":["PRD-PRINT"]}),decision),"citations":[pin(prd),pin(src),pin(b2)]});
            link_decision_dependencies(&w, &mut blocked, &mut json!({"checked_sources":[]}));
            let n = observed.lock().unwrap().len();
            queue.lock().unwrap().extend([
                reply("write_draft", blocked),
                fixture_reply(&protocol, "Refresh the PRD.", vec![]),
            ]);
            let report = cli.chat(&[], true).await;
            assert_eq!(report["task"]["id"], original["id"]);
            assert_eq!(observed.lock().unwrap().len(), n + 2);
            let rejected: Session = rt.store.load(&s.id).unwrap();
            let turn =
                serde_json::to_string(&rejected.history[rejected.history.len() - 2]).unwrap();
            assert!(
                turn.contains("Source changed")
                    || turn.contains("source_review")
                    || turn.contains("Conflicting"),
                "{turn}"
            );
            assert_eq!(pin(req), unchanged);
            assert_eq!(pin(prd), original_prd);
            assert_eq!(rt.store.calls(&s.id).unwrap().len(), calls);
        }
        if overlap && *path == req {
            assert_ne!(pin(prd), original_prd);
        }
        let direct = paths.contains(path);
        if direct {
            reflected += 1;
        }
        let mut parents = parents.clone();
        if !selected && *kind == "delivery_plan" {
            parents = vec!["05_Backlog/PBI-PRINT.md", req, prd, brd];
        }
        let before = w.read(path).unwrap();
        let mut fields = meta.clone();
        if fields["work_type"] == "enabler" {
            fields["origins"] = json!([id]);
        }
        let content = draft(path, kind, &fields, decision);
        let mut args = json!({"path":path,"content":content,"expected_hash":pin(path)["sha256"],"citations":[pin(src),pin(&q)]});
        let mut review = json!({"decision":"supported","checked_sources":[src,q,asset],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
        review["assessments"][1]["evidence"] =
            json!([{"path":asset,"line":fixture_line(&answer,decision)}]);
        review["assessments"][1]["applies_decisions"] = json!([id]);
        if protocol == Protocol::Responses {
            review["decision_impact"] = Value::Null;
            review["assessments"][0]["applies_decisions"] = Value::Null;
        }
        if matches!(*kind, "testcase" | "delivery_plan") {
            let (mut meta, body) = workspace::parse_note(&content).unwrap();
            meta.as_object_mut().unwrap().remove("contexts");
            meta.as_object_mut().unwrap().remove("evidence");
            args["content"] = json!(note(meta, &body).unwrap());
            if *kind == "testcase" || !selected {
                for p in [
                    "01_Sources/Evidence/EVD-REG.md",
                    "02_Domain/test/CONTEXT.md",
                ] {
                    args["citations"].as_array_mut().unwrap().push(pin(p));
                    review["checked_sources"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(p));
                }
            }
        } else {
            decision_dependencies(&w, &mut args, &mut review).await;
        }
        if selected && *kind != "delivery_plan" {
            let registry = "01_Sources/Notes/SRC-REG.md";
            args["citations"]
                .as_array_mut()
                .unwrap()
                .push(pin(registry));
            review["checked_sources"]
                .as_array_mut()
                .unwrap()
                .push(json!(registry));
        }
        for parent in &parents {
            args["citations"].as_array_mut().unwrap().push(pin(parent));
            review["checked_sources"]
                .as_array_mut()
                .unwrap()
                .push(json!(parent));
        }
        if overlap {
            for source in [b2, b3] {
                if source == b3 && !matches!(*kind, "pbi" | "delivery_plan" | "testcase") {
                    continue;
                }
                args["citations"].as_array_mut().unwrap().push(pin(source));
                review["checked_sources"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!(source));
            }
        }
        if !selected && !direct {
            // Indirect targets use the current parent and its evidence.
            args["citations"].as_array_mut().unwrap().remove(1);
            if protocol == Protocol::Responses {
                review["assessments"][1]["applies_decisions"] = Value::Null;
            } else {
                review["assessments"][1]
                    .as_object_mut()
                    .unwrap()
                    .remove("applies_decisions");
            }
            review["assessments"][1]["evidence"] = json!([{"path":parents[0],"line":fixture_line(&w.read(parents[0]).unwrap(),decision)}]);
        }
        let count = observed.lock().unwrap().len();
        if !selected {
            queue.lock().unwrap().extend([
                reply("write_draft", args),
                reply("submit_grounding_review", review),
                fixture_reply(&protocol, "Reviewed.", vec![]),
            ]);
            let result = cli.chat(&[], true).await;
            assert_eq!(result["task"]["id"], original["id"]);
            assert_eq!(result["task"]["workflow"]["skills"], json!(["pm-workflow"]));
            let receipt = &result["clarification_receipts"][0];
            assert_eq!(receipt["state"], "published", "{receipt}");
            assert_eq!(
                receipt["adoption"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|a| a["state"] == "reflected")
                    .count(),
                reflected,
                "{path} {receipt}"
            );
            assert_eq!(observed.lock().unwrap().len(), count + 3);
            let current: Session = rt.store.load(&s.id).unwrap();
            let bytes = w.read(path).unwrap();
            assert_eq!(
                bytes,
                current.draft_reviews.last().unwrap().packet.candidate
            );
            assert_eq!(workspace::parse_note(&bytes).unwrap().0["version"], 2);
            assert_eq!(
                result["continuation"]["saved_drafts"][0]["sha256"],
                pin(path)["sha256"]
            );
            assert_eq!(w.read(&q).unwrap(), published);
            assert_eq!(w.read(asset).unwrap(), answer);
            continue;
        }
        if i == 0 {
            for rejected in [
                ["revise", id, brd],
                ["create", id, prd],
                ["revise", "QUESTION-WRONG", prd],
            ] {
                cli.chat(
                    &["--decision-draft", rejected[0], rejected[1], rejected[2]],
                    false,
                )
                .await;
            }
            assert_eq!(w.read(path).unwrap(), before);
        }
        if meta["work_type"] == "feature" {
            let (mut invalid, body) = workspace::parse_note(&content).unwrap();
            invalid["satisfies"] = json!([]);
            let mut broken = args.clone();
            broken["content"] = json!(note(invalid, &body).unwrap());
            queue
                .lock()
                .unwrap()
                .push_back(reply("write_draft", broken));
            let paused = cli
                .chat(&["--decision-draft", "revise", id, path], true)
                .await;
            assert!(
                paused["task"]["readiness"]
                    .to_string()
                    .contains("REQUIREMENT_LINK"),
                "{paused}"
            );
            assert_eq!(observed.lock().unwrap().len(), count + 1);
            assert_eq!(w.read(path).unwrap(), before);
        }
        if *kind == "delivery_plan" {
            queue.lock().unwrap().extend([
                reply("write_draft", args.clone()),
                reply("submit_grounding_review", review.clone()),
            ]);
            let cancel = cli
                .chat(&["--decision-draft", "revise", id, path], true)
                .await;
            let token = cancel["pending"]["preview_id"].as_str().unwrap();
            cli.chat(&["--deny"], true).await;
            cli.chat(&["--apply-draft", token], false).await;
            assert_eq!(w.read(path).unwrap(), before);
            assert_eq!(observed.lock().unwrap().len(), count + 2);
        }
        let count = observed.lock().unwrap().len();
        let listing = cli.chat(&["--decision-draft", "list"], true).await;
        assert_eq!(
            listing["available"].as_array().unwrap().len(),
            paths.len() - i
        );
        assert!(listing["available"].as_array().unwrap().iter().any(
            |choice| choice["question_id"] == id
                && choice["target"] == *path
                && choice["action"] == "revise"
        ));
        assert_eq!(count, observed.lock().unwrap().len());
        queue.lock().unwrap().extend([
            reply("write_draft", args),
            reply("submit_grounding_review", review),
        ]);
        let preview = cli
            .chat(&["--decision-draft", "revise", id, path], true)
            .await;
        assert_eq!(w.read(path).unwrap(), before);
        let token = preview["pending"]["preview_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{path} {preview}"));
        if *kind == "requirement" {
            for stale in [prd, src, *path] {
                let original = w.read(stale).unwrap();
                atomic_write(
                    &w.path(stale).unwrap(),
                    format!("{original}\nchanged").as_bytes(),
                )
                .unwrap();
                cli.chat(&["--apply-draft", token], false).await;
                if stale != *path {
                    assert_eq!(w.read(path).unwrap(), before);
                }
                atomic_write(&w.path(stale).unwrap(), original.as_bytes()).unwrap();
                assert_eq!(observed.lock().unwrap().len(), count + 2);
            }
        }
        let saved = cli.chat(&["--apply-draft", token], true).await;
        cli.chat(&["--apply-draft", token], false).await;
        let current: Session = rt.store.load(&s.id).unwrap();
        let bytes = w.read(path).unwrap();
        assert_eq!(
            bytes,
            current.draft_reviews.last().unwrap().packet.candidate
        );
        assert_eq!(workspace::parse_note(&bytes).unwrap().0["version"], 2);
        assert_eq!(
            saved["continuation"]["saved_drafts"][0]["sha256"],
            pin(path)["sha256"]
        );
        assert_eq!(
            saved["continuation"]["decision_draft"]["state"], "adopted",
            "{saved}"
        );
        if fields["work_type"] == "enabler" {
            let persisted = workspace::parse_note(&bytes).unwrap().0;
            assert_eq!(persisted["origins"], json!([id]));
            assert!(persisted["satisfies"].is_null());
            assert!(persisted["sprint"].is_null());
        }
        let options = current.draft_options(&w).unwrap();
        assert_eq!(options.adopted.len(), i + 1);
        assert_eq!(options.available.len(), paths.len() - i - 1);
        assert_eq!(observed.lock().unwrap().len(), count + 2);
        assert_eq!(w.read(&q).unwrap(), published);
        assert_eq!(w.read(asset).unwrap(), answer);
    }
    if !selected {
        if overlap {
            let current: Session = rt.store.load(&s.id).unwrap();
            assert_eq!(current.draft_options(&w).unwrap().adopted.len(), 5);
            let locked = serde_json::to_value(&current).unwrap();
            let key = question["draft_context"][brd]["sha256"].as_str().unwrap();
            assert!(locked["phase"]["context_versions"][key].is_string());
            for tamper in [true, false] {
                let mut broken = locked.clone();
                if tamper {
                    broken["phase"]["context_versions"][key] = json!("untrusted");
                } else {
                    broken["phase"]
                        .as_object_mut()
                        .unwrap()
                        .remove("context_versions");
                }
                let damaged: Session = serde_json::from_value(broken).unwrap();
                let rows =
                    serde_json::to_value(damaged.clarification_receipts(&w).unwrap()).unwrap();
                assert_eq!(rows[0]["state"], "stale_or_changed");
                assert_eq!(
                    rows[0]["historical_publication"],
                    "unverified_draft_lineage"
                );
                assert!(damaged.draft_options(&w).unwrap().adopted.is_empty());
            }
            let mut broken = current.clone();
            broken.draft_reviews.retain(|r| r.packet.path != brd);
            assert!(broken.draft_options(&w).unwrap().adopted.is_empty());
            for damaged in [&q[..], asset] {
                let bytes = w.read(damaged).unwrap();
                atomic_write(&w.path(damaged).unwrap(), format!("{bytes}\n").as_bytes()).unwrap();
                assert!(current.draft_options(&w).unwrap().adopted.is_empty());
                atomic_write(&w.path(damaged).unwrap(), bytes.as_bytes()).unwrap();
            }
            let old = w.read(b3).unwrap();
            atomic_write(&w.path(b3).unwrap(), b"Re-estimate").unwrap();
            let stale = serde_json::to_value(current.clarification_receipts(&w).unwrap()).unwrap();
            assert_eq!(
                stale[0]["historical_publication"],
                "reassess_publication_sources"
            );
            assert_ne!(stale[0]["state"], "published");
            let options = current.draft_options(&w).unwrap();
            assert_eq!(options.adopted.len(), 2, "{stale}");
            assert!(options.available.is_empty());
            assert_eq!(
                stale[0]["adoption"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|row| row["state"] == "pending")
                    .count(),
                3
            );
            let common = w.read(b2).unwrap();
            atomic_write(&w.path(b2).unwrap(), b"Common evidence changed").unwrap();
            let global = serde_json::to_value(current.clarification_receipts(&w).unwrap()).unwrap();
            assert!(global[0].get("adoption").is_none());
            assert!(current.draft_options(&w).unwrap().adopted.is_empty());
            atomic_write(&w.path(b2).unwrap(), common.as_bytes()).unwrap();
            atomic_write(&w.path(b3).unwrap(), old.as_bytes()).unwrap();
            assert_eq!(current.draft_options(&w).unwrap().adopted.len(), 5);
        }
        server.abort();
        return;
    }
    // Before the later edit, each drift invalidates the corresponding proof.
    // Reinstating the exact bytes restores it without any new review or save.
    let requests = observed.lock().unwrap().len();
    let current: Session = rt.store.load(&s.id).unwrap();
    for path in [
        q.as_str(),
        asset,
        src,
        "01_Sources/Evidence/EVD-REG.md",
        "01_Sources/Notes/SRC-REG.md",
        brd,
        prd,
    ] {
        let original = w.read(path).unwrap();
        let altered = format!("{original}\n");
        atomic_write(&w.path(path).unwrap(), altered.as_bytes()).unwrap();
        let options = current.draft_options(&w).unwrap();
        assert!(!options.adopted.iter().any(|a| a.contains(prd)), "{path}");
        assert!(
            !options.available.iter().any(|a| a.target() == prd),
            "{path}"
        );
        cli.chat(&["--decision-draft", "revise", id, prd], false)
            .await;
        assert_eq!(w.read(path).unwrap(), altered);
        atomic_write(&w.path(path).unwrap(), original.as_bytes()).unwrap();
        assert_eq!(
            current.draft_options(&w).unwrap().adopted.len(),
            paths.len()
        );
        assert_eq!(observed.lock().unwrap().len(), requests);
    }
    // A later ordinary edit can remove the applied unit. The Goal must
    // not finish from a save alone or carry stale children forward.
    let mut task: Session = rt.store.load(&s.id).unwrap();
    pm_agent::goals::set(
        &w,
        &mut task,
        pm_agent::goals::Criteria {
            objective: "Update the PRD and retain the published scope.".into(),
            drafts: vec![prd.into()],
            require_validation: false,
        },
    )
    .unwrap();
    rt.store.save(&s.id, &task).unwrap();
    let content = draft(prd, "prd", &rows[1].2, fact);
    let mut args = json!({"path":prd,"content":content,"expected_hash":pin(prd)["sha256"],"citations":[pin(src),pin(brd)]});
    let mut review = json!({"decision":"supported","checked_sources":[src,brd],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
    link_decision_dependencies(&w, &mut args, &mut review);
    if protocol == Protocol::Responses {
        review["decision_impact"] = Value::Null;
    }
    queue.lock().unwrap().extend([
        reply("write_draft", args),
        reply("submit_grounding_review", review),
        fixture_reply(&protocol, "Draft saved.", vec![]),
    ]);
    let result = cli.chat(&[], true).await;
    assert_eq!(
        workspace::parse_note(&w.read(prd).unwrap()).unwrap().0["version"],
        3
    );
    assert_eq!(result["goal"]["status"], "active");
    let adoption = result["clarification_receipts"][0]["adoption"]
        .as_array()
        .unwrap();
    assert_eq!(
        adoption
            .iter()
            .filter(|r| r["state"] == "reflected")
            .count(),
        2 // Independent enabler and advisory plan still apply the answer.
    );
    assert_eq!(w.read(asset).unwrap(), answer);
    let bytes = w.read(prd).unwrap();
    let snapshot: Value = rt.store.load(&s.id).unwrap();
    let requests = observed.lock().unwrap().len();
    let question_file = w.path(&q).unwrap();
    atomic_write(&question_file, b"---\ninvalid: [\n---\n").unwrap();
    cli.chat(&[], false).await;
    assert_eq!(w.read(&q).unwrap(), "---\ninvalid: [\n---\n");
    std::fs::remove_file(&question_file).unwrap();
    cli.chat(&[], false).await;
    assert_eq!(observed.lock().unwrap().len(), requests);
    assert!(!question_file.exists());
    atomic_write(&question_file, published.as_bytes()).unwrap();
    rt.store.save(&s.id, &snapshot).unwrap();

    let changed = format!("{published}\n");
    for (path, original, altered, legacy) in [
        (q.as_str(), published.as_str(), changed.as_str(), false),
        (q.as_str(), published.as_str(), changed.as_str(), true),
        (src, fact, "Changed evidence", false),
    ] {
        let count = observed.lock().unwrap().len();
        let mut journal = snapshot.clone();
        if legacy {
            journal["phase"]
                .as_object_mut()
                .unwrap()
                .remove("published_scope");
        }
        rt.store.save(&s.id, &journal).unwrap();
        atomic_write(&w.path(path).unwrap(), altered.as_bytes()).unwrap();
        let options = cli.chat(&["--decision-draft", "list"], true).await;
        assert_eq!(options["available"], json!([]));
        cli.chat(&["--decision-draft", "revise", id, prd], false)
            .await;
        assert_eq!(observed.lock().unwrap().len(), count);
        queue
            .lock()
            .unwrap()
            .push_back(fixture_reply(&protocol, "Done.", vec![]));
        let continued = cli.chat(&[], true).await;
        assert_eq!(
            continued["clarification_receipts"][0]["state"],
            "stale_or_changed"
        );
        assert!(
            continued["clarification_receipts"][0]
                .get("adoption")
                .is_none()
        );
        assert_eq!(continued["goal"]["status"], "active", "{path}");
        assert_eq!(observed.lock().unwrap().len(), count + 1);
        assert_eq!(w.read(prd).unwrap(), bytes);
        assert_eq!(w.read(path).unwrap(), altered);
        assert_eq!(w.read(asset).unwrap(), answer);
        atomic_write(&w.path(path).unwrap(), original.as_bytes()).unwrap();
    }
    assert_eq!(w.read(&q).unwrap(), published);
    // The same stale publication must not block an independent BRD Goal.
    atomic_write(&question_file, changed.as_bytes()).unwrap();
    let mut independent: Session = rt.store.load(&s.id).unwrap();
    pm_agent::goals::clear(&mut independent).unwrap();
    pm_agent::goals::set(
        &w,
        &mut independent,
        pm_agent::goals::Criteria {
            objective: "Update only the independent BRD.".into(),
            drafts: vec![brd.into()],
            require_validation: false,
        },
    )
    .unwrap();
    rt.store.save(&s.id, &independent).unwrap();
    let content = draft(brd, "brd", &rows[0].2, "Print receipts for bookings.");
    let mut args = json!({"path":brd,"content":content,"expected_hash":pin(brd)["sha256"],"citations":[pin(src)]});
    let mut review = json!({"decision":"supported","checked_sources":[src],"assessments":assessment_values(&content,src,fact),"findings":[],"question":"","body":""});
    link_decision_dependencies(&w, &mut args, &mut review);
    if protocol == Protocol::Responses {
        review["decision_impact"] = Value::Null;
    }
    queue.lock().unwrap().extend([
        reply("write_draft", args),
        reply("submit_grounding_review", review),
        fixture_reply(&protocol, "BRD saved.", vec![]),
    ]);
    let result = cli.chat(&[], true).await;
    assert_eq!(result["goal"]["status"], "completed", "{}", result["goal"]);
    assert_eq!(
        result["clarification_receipts"][0]["state"],
        "stale_or_changed"
    );
    assert_eq!(
        result["continuation"]["saved_drafts"][0]["sha256"],
        pin(brd)["sha256"]
    );
    assert_eq!(w.read(prd).unwrap(), bytes);
    assert_eq!(w.read(&q).unwrap(), changed);
    assert_eq!(w.read(asset).unwrap(), answer);
    server.abort();
}

// Set PM_AGENT_OLD_CLI to the v0.2.3 binary for the two-binary upgrade.
// Regular CI creates the same journal shape by omitting the later scope cache.
#[tokio::test]
async fn published_scope_upgrade() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for case in [
            "summary",
            "conflict",
            "summary-conflict",
            "unrelated",
            "multiple",
            "id-only",
        ] {
            upgrade_scope(protocol.clone(), case).await;
        }
    }
}

#[tokio::test]
async fn mixed_publication_scope() {
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for case in [
            "mixed-current",
            "mixed-source",
            "mixed-conflict",
            "mixed-path-cache",
            "mixed-unmapped",
            "mixed-question",
            "mixed-path",
            "mixed-unrelated",
        ] {
            upgrade_scope(protocol.clone(), case).await;
        }
    }
}

async fn upgrade_scope(protocol: Protocol, case: &str) {
    let (_dir, w) = fixture();
    if protocol == Protocol::Responses {
        delivery_focus(&w);
    }
    let target = "04_Requirements/BRD-PAPER.md";
    let other = "04_Requirements/BRD-EXPORT.md";
    let mixed = case.starts_with("mixed-");
    let path = match case {
        "mixed-path" | "unrelated" => other,
        "mixed-unrelated" => "04_Requirements/BRD-FREE.md",
        _ => target,
    };
    let citation = "01_Sources/Assets/paper-brief.md";
    let reply =
        |name: &str, args: Value| fixture_reply(&protocol, "", vec![call(0, "repeat", name, args)]);
    let mut ask = json!({"question":"How should blank numbers print?","body":"Printing receipts.","blocking_scope":"records","decision_impact":"decision","affected_paths":[target]});
    if case == "multiple" {
        ask["related"] = json!([{"question":"Which format for export?","body":"Separate export.","blocking_scope":"records","decision_impact":"decision","affected_paths":[other]}]);
    }
    if case == "id-only" || mixed {
        let first=note(json!({"id":"BRD-PAPER","type":"brd","doc_status":"draft","version":1,"language":w.language().unwrap(),"title":"Receipts"}),"# Receipts").unwrap();
        atomic_write(&w.path(target).unwrap(), first.as_bytes()).unwrap();
        ask.as_object_mut().unwrap().remove("affected_paths");
        ask["affected_ids"] = json!(["BRD-PAPER"]);
        if mixed {
            atomic_write(&w.path(citation).unwrap(), b"Paper brief.").unwrap();
            ask["body"] = json!(format!("Receipt format per [[{citation}]]."));
            ask["affected_paths"] = json!([other]);
        }
    }
    let (url, queue, observed, server) = server(vec![reply("ask_clarification", ask)]).await;
    atomic_write(
        &w.path(".pm-agent/config.toml").unwrap(),
        toml::to_string(&config(url, protocol.clone()))
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let old = std::env::var_os("PM_AGENT_OLD_CLI").filter(|_| !mixed);
    let run = |args: Vec<&str>| {
        let mut cmd = tokio::process::Command::new(
            old.as_deref()
                .unwrap_or_else(|| std::ffi::OsStr::new(env!("CARGO_BIN_EXE_pm-agent"))),
        );
        cmd.arg("--vault").arg(&w.root).args(args);
        async move {
            let o = cmd.output().await.unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8(o.stdout).unwrap()
        }
    };
    run(vec!["chat", "Prepare paper receipts."]).await;
    let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
    let id = store.sessions().unwrap()[0].0.clone();
    let questions = store.load::<Session>(&id).unwrap().questions;
    let q = questions[0].path.clone();
    for question in &questions {
        let q = &question.path;
        let answer = if q == &questions[0].path {
            "Leave the receipt number blank."
        } else {
            "Use CSV."
        };
        queue.lock().unwrap().extend([
            reply(
                "resolve_clarification",
                json!({"path":q,"disposition":"decision","resolution":answer}),
            ),
            fixture_reply(&protocol, "Staged.", vec![]),
        ]);
        run(vec!["chat", "--session", &id, "--answer", q, answer]).await;
    }
    let preview = run(vec!["chat", "--session", &id, "--finish-grilling"]).await;
    run(vec![
        "chat",
        "--session",
        &id,
        "--finish-grilling",
        preview.split_whitespace().last().unwrap(),
    ])
    .await;
    assert_eq!(questions.len(), if case == "multiple" { 2 } else { 1 });
    let published = w.read(&q).unwrap();
    let meta = workspace::parse_note(&published).unwrap().0;
    let asset = meta["answer_path"].as_str().unwrap();
    let summary = w.read(asset).unwrap();
    let mut journal: Value = store.load(&id).unwrap();
    assert!(store.load::<Session>(&id).unwrap().draft_reviews.is_empty());
    assert_eq!(journal["phase"]["last"][2], hash(summary.as_bytes()));
    if old.is_some() {
        assert!(journal["phase"].get("published_scope").is_none());
    }
    if old.is_none() && !mixed {
        journal["phase"]
            .as_object_mut()
            .unwrap()
            .remove("published_bindings");
        journal["phase"]
            .as_object_mut()
            .unwrap()
            .remove("published_scope");
        store.save(&id, &journal).unwrap();
    }
    let cli = DecisionFixture {
        w: &w,
        session: &id,
        q: &q,
        queue: &queue,
        observed: &observed,
    };
    if case == "id-only" {
        let count = observed.lock().unwrap().len();
        let moved = w.path(other).unwrap();
        std::fs::rename(w.path(target).unwrap(), &moved).unwrap();
        let bytes = w.read(other).unwrap();
        let options = cli.chat(&["--decision-draft", "list"], true).await;
        assert_eq!(options["available"][0]["target"], other, "{options}");
        assert_eq!(options["available"][0]["action"], "revise");
        atomic_write(&moved, bytes.replace("BRD-PAPER", "BRD-OTHER").as_bytes()).unwrap();
        cli.chat(
            &[
                "--decision-draft",
                "revise",
                meta["id"].as_str().unwrap(),
                other,
            ],
            false,
        )
        .await;
        assert_eq!(observed.lock().unwrap().len(), count);
        server.abort();
        return;
    }
    run(vec![
        "goal",
        "set",
        "--session",
        &id,
        "--objective",
        "Draft the requested BRD.",
        "--draft",
        path,
    ])
    .await;
    journal = store.load(&id).unwrap();
    if mixed {
        let digest = hash(published.as_bytes());
        assert_eq!(
            journal["phase"]["published_bindings"][&digest]["BRD-PAPER"],
            target
        );
        assert_eq!(
            journal["phase"]["published_scope"][&digest],
            json!([other, target])
        );
        if matches!(case, "mixed-path-cache" | "mixed-unmapped") {
            journal["phase"]
                .as_object_mut()
                .unwrap()
                .remove("published_bindings");
            if case == "mixed-unmapped" {
                journal["phase"]
                    .as_object_mut()
                    .unwrap()
                    .remove("published_scope");
            }
            store.save(&id, &journal).unwrap();
        }
    }
    if case.ends_with("conflict") {
        journal["phase"]["published_scope"] = json!({(hash(published.as_bytes())):[other]});
        store.save(&id, &journal).unwrap();
    }
    if case == "mixed-source" {
        atomic_write(&w.path(citation).unwrap(), b"Revised paper brief.").unwrap();
    } else if !matches!(case, "conflict" | "mixed-current") {
        atomic_write(&w.path(&q).unwrap(), format!("{published}\n").as_bytes()).unwrap();
    }
    let before = w.read(&q).unwrap();
    let existing = w.read(target).ok();
    let count = observed.lock().unwrap().len();
    cli.chat(
        &[
            "--decision-draft",
            "create",
            meta["id"].as_str().unwrap(),
            target,
        ],
        false,
    )
    .await;
    assert_eq!(observed.lock().unwrap().len(), count);
    assert_eq!(w.read(target).ok(), existing);
    let fact = "Print a paper receipt.";
    let src = format!("01_Sources/Assets/{}.md", hash(fact.as_bytes()));
    atomic_write(&w.path(&src).unwrap(), fact.as_bytes()).unwrap();
    let content=note(json!({"type":"brd","title":"Receipts","doc_status":"draft","id":Path::new(path).file_stem().unwrap().to_str().unwrap(),"language":w.language().unwrap()}),"# Receipts\n\nPrint a paper receipt.").unwrap();
    let mut args = json!({"path":path,"content":content,"expected_hash":w.read(path).ok().map(|v| hash(v.as_bytes())),"citations":[{"path":src,"sha256":hash(fact.as_bytes())}]});
    let mut review = json!({"decision":"supported","checked_sources":[src],"assessments":assessment_values(&content,&src,fact),"findings":[],"question":"","body":""});
    decision_dependencies(&w, &mut args, &mut review).await;
    if protocol == Protocol::Responses {
        review["decision_impact"] = Value::Null;
    }
    let count = observed.lock().unwrap().len();
    queue.lock().unwrap().extend([
        reply("write_draft", args),
        reply("submit_grounding_review", review),
        fixture_reply(&protocol, "Saved.", vec![]),
    ]);
    let result = cli.chat(&[], true).await;
    let current: Session = store.load(&id).unwrap();
    assert_eq!(observed.lock().unwrap().len(), count + 3);
    assert_eq!(
        w.read(path).unwrap(),
        current.draft_reviews.last().unwrap().packet.candidate
    );
    assert_eq!(
        result["goal"]["status"],
        if matches!(case, "unrelated" | "mixed-unrelated") {
            "completed"
        } else {
            "active"
        },
        "{case} {protocol:?}"
    );
    assert_eq!(
        result["continuation"]["saved_drafts"][0]["sha256"],
        hash(w.read(path).unwrap().as_bytes())
    );
    let receipt = &result["clarification_receipts"][0];
    if case == "mixed-current" {
        assert_eq!(receipt["state"], "published");
        let rows = receipt["adoption"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r["state"] == "pending"));
    } else {
        assert_eq!(receipt["state"], "stale_or_changed");
        assert!(receipt.get("adoption").is_none());
    }
    if path != target {
        assert_eq!(w.read(target).ok(), existing);
    }
    assert_eq!(w.read(&q).unwrap(), before);
    assert_eq!(w.read(asset).unwrap(), summary);
    server.abort();
}

// Captured on 0685e75 with the same synthetic inputs and loopback server.
// Keep the complete bodies (including tool schemas and history) in the digest.
#[tokio::test]
async fn embedded_prompts_preserve_wire_requests_and_context() {
    let mut actual = String::new();
    for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
        for language in ["en", "zh-TW"] {
            for mode in ["full", "delivery-focused"] {
                let (_dir, w) = fixture();
                let settings = "00_Governance/Settings.md";
                let (mut meta, body) = workspace::parse_note(&w.read(settings).unwrap()).unwrap();
                meta["document_language"] = json!(language);
                meta["clarification_mode"] = json!(mode);
                atomic_write(
                    &w.path(settings).unwrap(),
                    note(meta, &body).unwrap().as_bytes(),
                )
                .unwrap();
                let (url, _, requests, server) = server(vec![context_reply(&protocol); 2]).await;
                let mut cfg = config(url, protocol.clone());
                cfg.response_language = Some(language.into());
                let rt = Runtime::open(w, cfg.clone()).await.unwrap();
                let mut s = Session::new(&cfg, "workflow").unwrap();
                s.id = "00000000-0000-4000-8000-000000000001".into();
                let (tx, _rx) = events();
                for input in [
                    "Check {policy} and 開發.\nKeep  spaces.",
                    "Continue {language}.",
                ] {
                    rt.input(&mut s, input).unwrap();
                    rt.run(&mut s, None, &tx, &CancellationToken::new())
                        .await
                        .unwrap();
                    assert_eq!(s.status, Status::Completed);
                }
                server.abort();
                let requests = requests.lock().unwrap();
                assert_eq!(requests.len(), 2);
                let contexts: Vec<_> = s
                    .request_ledger
                    .as_ref()
                    .unwrap()
                    .requests
                    .iter()
                    .map(|a| &a.terminal.as_ref().unwrap().context_sha256)
                    .collect();
                assert_eq!(contexts.len(), 2);
                let wire = hash(&serde_json::to_vec(&*requests).unwrap());
                let context = hash(&serde_json::to_vec(&contexts).unwrap());
                actual.push_str(&format!(
                    "{protocol:?} {language} {mode} {wire} {context}\n"
                ));
            }
        }
    }
    assert_eq!(actual, include_str!("fixtures/prompt-requests.txt"));
}
