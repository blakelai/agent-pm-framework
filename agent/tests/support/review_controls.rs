use super::*;
use pm_agent::{baselines, records::Records};

#[tokio::test]
async fn public_review_diagnostic() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for (raw, expected) in [
            (r#""PRIVATE-SENTINEL""#, "schema /type"),
            (r#"{"PRIVATE-SENTINEL":}"#, "line 1, column"),
        ] {
            let (_dir, w) = fixture();
            let args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
            let [author, _] = reviewed_write(&w, &protocol, &args, "draft");
            let invalid = fixture_reply(
                &protocol,
                "",
                vec![
                    json!({"index":0,"id":"one","function":{"name":"submit_grounding_review","arguments":raw}}),
                ],
            );
            let (url, _, requests, server) = server(vec![author, invalid]).await;
            let cfg = config(url, protocol.clone());
            atomic_write(
                &w.path(".pm-agent/config.toml").unwrap(),
                toml::to_string(&cfg).unwrap().as_bytes(),
            )
            .unwrap();
            let output = json_chat(&w)
                .arg("Create draft.")
                .with_legacy_session()
                .output()
                .await
                .unwrap();
            assert!(!String::from_utf8_lossy(&output.stdout).contains("PRIVATE-SENTINEL"));
            assert!(!String::from_utf8_lossy(&output.stderr).contains("PRIVATE-SENTINEL"));
            let events = chat_json_output(output, 2, "failed");
            let diagnostic = events.last().unwrap()["diagnostic"].as_str().unwrap();
            assert!(
                diagnostic.contains("/continue") && diagnostic.contains(expected),
                "{diagnostic}"
            );
            assert_eq!(requests.lock().unwrap().len(), 2);
            server.abort();
        }
    }
}

async fn recovery(protocol: Protocol, case: &str) {
    let (_dir, w) = fixture();
    let mut args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
    let path = w.path(args["path"].as_str().unwrap()).unwrap();
    let baseline = if matches!(case, "baseline" | "unchanged" | "unrelated") {
        let original=note(json!({"id":"PRD-GROUND","type":"contract","title":"Grounding fixture","version":1,"doc_status":"draft","language":"en"}),"# Grounding fixture\n\nPrevious text.").unwrap();
        atomic_write(&path, original.as_bytes()).unwrap();
        args["expected_hash"] = json!(hash(original.as_bytes()));
        Some(
            baselines::capture(
                &Records::load(&w).unwrap(),
                "BL-PREVIEW",
                &["PRD-GROUND".into()],
            )
            .unwrap(),
        )
    } else {
        None
    };
    let before = std::fs::read(&path).ok();
    if matches!(case, "args" | "preview" | "legacy_args") {
        args["preview"] = json!(true);
    }
    let [author, valid] = reviewed_write(&w, &protocol, &args, "draft");
    let paused = matches!(
        case,
        "attempt" | "protocol_pair" | "terminal" | "legacy" | "failure" | "missing_terminal"
    );
    let budget = |body: String| {
        if protocol == Protocol::ChatCompletions && paused {
            body.replace(
                "data: [DONE]",
                r#"data: {"choices":[],"usage":{"total_tokens":12}}

data: [DONE]"#,
            )
        } else {
            body
        }
    };
    let author = budget(author);
    let valid = budget(valid);
    let first = if paused {
        valid.clone()
    } else if case == "item" {
        valid.replace(
            r#""type":"function_call""#,
            r#""type":"function_call","status":"incomplete""#,
        )
    } else {
        fixture_reply(&protocol, "", vec![])
    };
    let policy = w
        .path("90_Agent/Evidence-and-Clarification-Policy.md")
        .unwrap();
    let mutate = case == "guidance";
    let success = valid.clone();
    let (url, _, requests, server) = server_with_hook(
        if paused {
            vec![author, first, fixture_reply(&protocol, "Saved.", vec![])]
        } else {
            vec![
                author,
                first,
                valid,
                fixture_reply(&protocol, "Saved.", vec![]),
            ]
        },
        move |body| {
            if mutate && body == success {
                let mut text = std::fs::read_to_string(&policy).unwrap();
                text.push_str("\nNew evidence rule.\n");
                atomic_write(&policy, text.as_bytes()).unwrap();
            }
        },
    )
    .await;
    let mut cfg = config(url, protocol.clone());
    if paused {
        cfg.session_limits.max_total_tokens = Some(18);
    }
    let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
    let mut s = Session::new(&cfg, "prd").unwrap();
    rt.input(&mut s, "Create draft.").unwrap();
    rt.run(&mut s, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).ok(), before, "{case} {protocol:?}");
    assert_eq!(requests.lock().unwrap().len(), 2, "{case} {:?}", s.error);
    assert_eq!(s.draft_reviews.len(), 1);
    if paused {
        assert_eq!(s.status, Status::LimitReached);
        assert!(s.draft_reviews[0].review.is_some());
    } else {
        assert_eq!(s.status, Status::Failed, "{case} {:?}", s.error);
        assert!(s.draft_reviews[0].review.is_none());
    }
    let mut data = serde_json::to_value(&s).unwrap();
    if case.starts_with("legacy") {
        let r = data["draft_reviews"][0].as_object_mut().unwrap();
        r.remove("terminal");
        r.remove("authorization_sha256");
        data["request_ledger"]["requests"][1]
            .as_object_mut()
            .unwrap()
            .remove("review");
    }
    match case {
        "args" | "legacy_args" => {
            let mut a = args.clone();
            a["preview"] = json!(false);
            data["pending"][0]["arguments"] = json!(a.to_string());
        }
        "execution" | "legacy_execution" => {
            data["pending"][0]["execution_id"] = json!("pm-exec-fake")
        }
        "attempt" => data["draft_reviews"][0]["terminal"]["attempt"] = json!(2),
        "protocol_pair" => {
            let t = &mut data["draft_reviews"][0]["terminal"];
            let (name, end) = if protocol == Protocol::Responses {
                ("chat_completions", "tool_calls")
            } else {
                ("responses", "completed")
            };
            t["protocol"] = json!(name);
            t["finish"] = json!(end);
        }
        "lost_owner" | "legacy_lost_owner" => {
            data["draft_reviews"][0]["execution_id"] = Value::Null
        }
        "changed_owner" => data["draft_reviews"][0]["execution_id"] = json!("pm-exec-other"),
        "lost_record" => data["draft_reviews"] = json!([]),
        "permission" => data["preview_drafts"] = json!(true),
        "terminal" => data["draft_reviews"][0]["terminal"]["completed"] = json!(false),
        "failure" => data["draft_reviews"][0]["terminal"]["failure"] = json!("incomplete"),
        "mapping" => data["tool_executions"] = json!({}),
        "missing_terminal" => {
            data["draft_reviews"][0]
                .as_object_mut()
                .unwrap()
                .remove("terminal");
        }
        "baseline" | "unrelated" => {
            let id = if case == "baseline" {
                "BL-PREVIEW"
            } else {
                "BL-OTHER"
            };
            let decision=note(json!({"id":"DEC-PREVIEW","type":"decision","title":"Baseline decision","decision_type":"baseline_approval","baseline_id":id,"baseline_sha256":baseline.unwrap()["manifest_sha256"],"workflow_status":"accepted","decided_by":"Synthetic fixture","decided_at":"2026-10-15T00:00:00Z","decision_evidence":"Fixture","language":"en"}),"# Baseline decision").unwrap();
            atomic_write(
                &w.path("07_Decisions/DEC-PREVIEW.md").unwrap(),
                decision.as_bytes(),
            )
            .unwrap();
        }
        _ => {}
    }
    rt.save(&serde_json::from_value(data).unwrap()).unwrap();
    drop(rt);
    cfg.session_limits.max_total_tokens = None;
    let rt = Runtime::open_chat(w.clone(), cfg).await.unwrap();
    let mut saved: Session = rt.store.load(&s.id).unwrap();
    saved.request_continue();
    rt.run(&mut saved, None, &events().0, &CancellationToken::new())
        .await
        .unwrap();
    let allowed = matches!(case, "item" | "unchanged" | "unrelated" | "legacy");
    let count = match case {
        "item" | "unchanged" | "unrelated" => 4,
        "guidance" | "preview" | "legacy" => 3,
        _ => 2,
    };
    assert_eq!(
        requests.lock().unwrap().len(),
        count,
        "{case} {protocol:?} {:?}",
        saved.error
    );
    if allowed {
        assert_eq!(saved.status, Status::Completed, "{case} {:?}", saved.error);
        assert_ne!(std::fs::read(&path).ok(), before);
    } else {
        assert_eq!(std::fs::read(&path).ok(), before, "{case} {protocol:?}");
        assert!(rt.store.calls(&s.id).unwrap().is_empty());
        assert_eq!(
            saved.status,
            if case == "preview" {
                Status::WaitingDraftReview
            } else {
                Status::Failed
            },
            "{case} {:?}",
            saved.error
        );
    }
    if case == "preview" {
        let token = saved.draft_preview.as_ref().unwrap().id.clone();
        let path = w
            .path("90_Agent/Evidence-and-Clarification-Policy.md")
            .unwrap();
        let mut contents = std::fs::read_to_string(&path).unwrap();
        contents.push_str("\nChanged after preview.\n");
        atomic_write(&path, contents.as_bytes()).unwrap();
        assert!(rt.confirm_draft(&mut saved, &token).is_err());
        assert!(serde_json::to_value(&saved).unwrap()["draft_preview"]["confirmed_at"].is_null());
        assert_eq!(requests.lock().unwrap().len(), 3);
    }
    server.abort();
}
#[tokio::test]
async fn unfinished_item() {
    recovery(Protocol::Responses, "item").await;
}
macro_rules! controls {
    ($($name:ident),*) => {
        $(
            #[tokio::test]
            async fn $name() {
                for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
                    recovery(protocol, stringify!($name)).await;
                }
            }
        )*
    };
}
controls!(
    attempt,
    protocol_pair,
    lost_owner,
    legacy_lost_owner,
    changed_owner,
    lost_record,
    args,
    execution,
    permission,
    preview,
    terminal,
    failure,
    legacy,
    guidance,
    baseline,
    unchanged,
    unrelated,
    legacy_args,
    legacy_execution,
    mapping,
    missing_terminal
);

pub(super) fn invalid_proofs(saved: &Session) -> Vec<Value> {
    let original = serde_json::to_value(saved).unwrap();
    let mut cases = vec![];
    for (field, value) in [
        ("response", Value::Null),
        ("review", Value::Null),
        ("execution_scopes", json!([{"changed":true}])),
        ("terminal", Value::Null),
    ] {
        let mut data = original.clone();
        data["draft_reviews"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()[field] = value;
        cases.push(data);
    }
    for field in ["args", "completed", "attempt", "calls"] {
        let mut data = original.clone();
        let last = data["draft_reviews"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap();
        match field {
            "args" => last["response"]["calls"][0]["arguments"] = json!("{}"),
            "calls" => last["response"]["calls"] = json!([]),
            "attempt" => {
                last["terminal"]["attempt"] = if last["terminal"]["attempt"] == 1 {
                    json!(2)
                } else {
                    json!(1)
                }
            }
            _ => last["terminal"]["completed"] = json!(false),
        }
        cases.push(data);
    }
    let mut steered = original;
    steered["steering"] = json!([{"correction_id":"change","turn_id":"turn","received_at":"now","sha256":"changed","requests_before_correction":saved.draft_reviews.last().unwrap().request_number,"superseded_calls":[]}]);
    cases.push(steered);
    cases
}

#[tokio::test]
async fn confirmation_and_commit_require_replayed_support() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        for retry in [false, true] {
            let (_dir, w) = fixture();
            let mut args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
            args["preview"] = json!(true);
            let [author, good] = reviewed_write(&w, &protocol, &args, "draft");
            let mut replies = vec![author];
            if retry {
                replies.push(fixture_reply(&protocol, "", vec![]));
            }
            replies.extend([good, fixture_reply(&protocol, "Done.", vec![])]);
            let (url, _, requests, server) = server(replies).await;
            let cfg = config(url, protocol.clone());
            let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
            let mut s = Session::new(&cfg, "prd").unwrap();
            rt.input(&mut s, "Create draft.").unwrap();
            rt.run(&mut s, None, &events().0, &CancellationToken::new())
                .await
                .unwrap();
            if retry {
                s = rt.store.load(&s.id).unwrap();
                s.request_continue();
                rt.run(&mut s, None, &events().0, &CancellationToken::new())
                    .await
                    .unwrap();
            }
            let token = s.draft_preview.as_ref().unwrap().id.clone();
            let before = requests.lock().unwrap().len();
            for data in invalid_proofs(&s) {
                let mut broken = serde_json::from_value(data).unwrap();
                assert!(rt.confirm_draft(&mut broken, &token).is_err());
            }
            rt.confirm_draft(&mut s, &token).unwrap();
            let path = w.path(args["path"].as_str().unwrap()).unwrap();
            for data in invalid_proofs(&s) {
                let mut broken = serde_json::from_value(data).unwrap();
                rt.run(&mut broken, None, &events().0, &CancellationToken::new())
                    .await
                    .unwrap();
                assert!(!path.exists() && rt.store.calls(&s.id).unwrap().is_empty());
                assert_eq!(requests.lock().unwrap().len(), before);
            }
            rt.save(&s).unwrap();
            rt.run(&mut s, None, &events().0, &CancellationToken::new())
                .await
                .unwrap();
            assert!(path.exists());
            assert_eq!(rt.store.calls(&s.id).unwrap().len(), 1);
            assert_eq!(requests.lock().unwrap().len(), before + 1);
            server.abort();
        }
    }
}

#[tokio::test]
async fn legacy_supported_preview_can_outlive_the_new_retry_limit() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let mut args = grounding_args(&w, "Integer durations from 1 through 7 are valid.");
        args["preview"] = json!(true);
        let [author, good] = reviewed_write(&w, &protocol, &args, "draft");
        let (url, _, requests, server) = server(vec![
            author,
            fixture_reply(&protocol, "", vec![]),
            good,
            fixture_reply(&protocol, "Done.", vec![]),
        ])
        .await;
        let cfg = config(url, protocol.clone());
        let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "prd").unwrap();
        rt.input(&mut s, "Create draft.").unwrap();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        s.request_continue();
        rt.run(&mut s, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        let token = s.draft_preview.as_ref().unwrap().id.clone();
        let path = w.path(args["path"].as_str().unwrap()).unwrap();
        // v0.2.7 recorded every attempt, without reviewer terminal or
        // reservation fields. Insert the second zero-call attempt.
        let mut data = serde_json::to_value(&s).unwrap();
        let rows = data["request_ledger"]["requests"].as_array_mut().unwrap();
        for row in rows.iter_mut() {
            row.as_object_mut().unwrap().remove("review");
        }
        rows.insert(2, rows[1].clone());
        let reviews = data["draft_reviews"].as_array_mut().unwrap();
        for r in reviews.iter_mut() {
            r.as_object_mut().unwrap().remove("authorization_sha256");
            r.as_object_mut().unwrap().remove("terminal");
        }
        reviews.insert(1, reviews[0].clone());
        reviews[1]["request_number"] = json!(3);
        reviews[2]["request_number"] = json!(4);
        for defect in [
            "missing",
            "missing_first",
            "order",
            "scope",
            "packet",
            "owner",
            "failed_proof",
            "support",
            "ledger",
            "mixed",
        ] {
            let mut broken = data.clone();
            let reviews = broken["draft_reviews"].as_array_mut().unwrap();
            match defect {
                "missing" => {
                    reviews.remove(1);
                }
                "missing_first" => {
                    reviews.remove(0);
                }
                "order" => reviews.swap(0, 1),
                "scope" => reviews[1]["execution_scopes"] = json!([{"changed":true}]),
                "packet" => reviews[1]["packet_sha256"] = json!("corrupt"),
                "owner" => reviews[1]["execution_id"] = json!("pm-exec-fake"),
                "failed_proof" => reviews[1]["response"] = Value::Null,
                "support" => reviews[2]["response"] = Value::Null,
                "ledger" => broken["request_ledger"]["requests"][3]["state"] = json!("failed"),
                "mixed" => {
                    reviews[1]["terminal"] =
                        serde_json::to_value(&s.draft_reviews[0].terminal).unwrap()
                }
                _ => unreachable!(),
            }
            let mut bad: Session = serde_json::from_value(broken).unwrap();
            assert!(rt.confirm_draft(&mut bad, &token).is_err(), "{defect}");
        }
        assert!(!path.exists());
        assert_eq!(requests.lock().unwrap().len(), 3);
        rt.store.save(&s.id, &data).unwrap();
        let mut ready = rt.store.load(&s.id).unwrap();
        rt.confirm_draft(&mut ready, &token).unwrap();
        rt.run(&mut ready, None, &events().0, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(ready.status, Status::Completed, "{:?}", ready.error);
        assert!(path.exists());
        assert!(rt.confirm_draft(&mut ready, &token).is_err());
        assert_eq!(requests.lock().unwrap().len(), 4);
        assert_eq!(rt.store.calls(&s.id).unwrap().len(), 1);
        server.abort();
    }
}
