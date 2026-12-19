//! Resume direct clarification at each Vault/SQLite publication boundary.
use super::*;
use crate::session_contract::{config, fixture};
use axum::{Router, routing::post};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Debug, PartialEq)]
struct Interrupted(usize);

impl Runtime {
    pub(super) fn check_ask_interruption(&self, written: usize) {
        if self.interrupt_ask_after_files == Some(written) {
            // Unwind past run_controlled: returning an ordinary tool error would save Failed.
            std::panic::panic_any(Interrupted(written));
        }
    }
}

const QUESTIONS: [(&str, &str); 2] = [
    ("Who books the classroom?", "The booking owner is missing."),
    ("When does booking close?", "The closing time is missing."),
];

/// Index actual question notes by path, retaining their exact bytes across reopening.
fn notes(w: &Workspace, session_id: &str) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(w.path("07_Decisions").unwrap()).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if !name.starts_with("QUESTION-") || !name.ends_with(".md") {
            continue;
        }
        let path = format!("07_Decisions/{name}");
        let raw = w.read(&path).unwrap();
        let (meta, body) = parse_note(&raw).unwrap();
        assert_eq!(meta["session_id"], session_id);
        assert_eq!(meta["id"], name.strip_suffix(".md").unwrap());
        assert_eq!(meta["workflow_status"], "open");
        let (title, rationale) = QUESTIONS
            .iter()
            .find(|(title, _)| meta["title"] == *title)
            .unwrap();
        assert_eq!(body.trim(), format!("# {title}\n\n{rationale}"));
        files.insert(path, raw);
    }
    files
}

async fn exercise_reopen(stop: Option<usize>, alter: bool) {
    let (_dir, w) = fixture();
    let args = json!({"question": QUESTIONS[0].0, "body": QUESTIONS[0].1,
        "related":[{"question": QUESTIONS[1].0, "body": QUESTIONS[1].1}]});
    let response = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"ask-booking",
        "type":"function","function":{"name":"ask_clarification","arguments":args.to_string()}}]},"finish_reason":"tool_calls"}]});
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let router = Router::new().route(
        "/v1/chat/completions",
        post(move || {
            count.fetch_add(1, Ordering::SeqCst);
            let body = format!("data: {response}\n\ndata: [DONE]\n\n");
            async move { ([("content-type", "text/event-stream")], body) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = config(
        format!("http://{}/v1", listener.local_addr().unwrap()),
        crate::config::Protocol::ChatCompletions,
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
    let mut session = Session::new(&cfg, "workflow").unwrap();
    rt.input(&mut session, "Review classroom booking").unwrap();
    let id = session.id.clone();
    rt.interrupt_ask_after_files = stop;
    let (events, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = events.clone();
    let attempt = tokio::spawn(async move {
        rt.run(&mut session, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
    })
    .await;
    if let Some(n) = stop {
        let panic = attempt.unwrap_err().into_panic();
        assert_eq!(panic.downcast_ref::<Interrupted>(), Some(&Interrupted(n)));
    } else {
        attempt.unwrap();
    }

    let before = notes(&w, &id);
    assert_eq!(before.len(), stop.unwrap_or(QUESTIONS.len()));
    let mut titles: Vec<_> = before
        .values()
        .map(|raw| {
            parse_note(raw).unwrap().0["title"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    let mut expected: Vec<_> = QUESTIONS[..before.len()]
        .iter()
        .map(|(title, _)| *title)
        .collect();
    titles.sort();
    expected.sort();
    assert_eq!(titles, expected);
    let rt = Runtime::open_chat(Workspace::open(&w.root).unwrap(), cfg.clone())
        .await
        .unwrap();
    let mut saved: Session = rt.store.load(&id).unwrap();
    let mut planned_notes = BTreeMap::new();
    if stop.is_some() {
        assert_eq!(saved.status, Status::Running);
        assert!(saved.questions.is_empty() && saved.clarification_round.is_empty());
        assert_eq!(saved.pending.len(), 1);
        assert_eq!(saved.pending[0].id, "ask-booking");
        assert_eq!(saved.pending[0].name, "ask_clarification");
        assert_eq!(
            serde_json::from_str::<Value>(&saved.pending[0].arguments).unwrap(),
            args
        );
        assert!(!saved.history.iter().any(|m| m["role"] == "tool"));
        let (state, raw) = rt
            .store
            .call_result_for(&id, &saved.pending[0])
            .unwrap()
            .unwrap();
        assert_eq!(state, "started");
        let plan: QuestionIntent = serde_json::from_str(&raw.unwrap()).unwrap();
        for q in plan.questions {
            assert_eq!(hash(q.document.as_bytes()), q.sha256);
            assert!(planned_notes.insert(q.path, q.document).is_none());
        }
        assert_eq!(planned_notes.len(), 2);
        if alter {
            let path = before.keys().next().unwrap();
            let mut changed = before[path].clone();
            changed.push_str("Manual edit");
            std::fs::write(w.path(path).unwrap(), &changed).unwrap();
            saved.request_continue();
            rt.run(&mut saved, None, &events, &CancellationToken::new())
                .await
                .unwrap();
            assert_eq!(saved.status, Status::NeedsReconciliation);
            assert_eq!(w.read(path).unwrap(), changed);
            assert_eq!(saved.pending.len(), 1);
            assert_eq!(requests.load(Ordering::SeqCst), 1);
            assert!(
                rt.reconcile(&mut saved, "all done")
                    .unwrap_err()
                    .to_string()
                    .contains("/recover-questions")
            );
            assert!(crate::approval::discard_pending(&w, &rt.store, &mut saved).is_err());
            let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let mut reopened: Session = store.load(&id).unwrap();
            recover_questions(&w, &store, &mut reopened, &events).unwrap();
            assert_eq!(reopened.status, Status::NeedsReconciliation);
            assert_eq!(w.read(path).unwrap(), changed);
            std::fs::write(w.path(path).unwrap(), &before[path]).unwrap();
            recover_questions(&w, &store, &mut reopened, &events).unwrap();
            assert_eq!(reopened.status, Status::WaitingClarification);
            assert!(recover_questions(&w, &store, &mut reopened, &events).is_err());
        } else {
            saved.request_continue();
            rt.run(&mut saved, None, &events, &CancellationToken::new())
                .await
                .unwrap();
        }
    }
    let after = notes(&w, &id);
    if stop.is_some() {
        assert_eq!(after, planned_notes);
    }
    let saved: Session = rt.store.load(&id).unwrap();
    assert_eq!(saved.status, Status::WaitingClarification);
    assert!(saved.pending.is_empty());
    assert_eq!(saved.questions.len(), 2);
    assert_eq!(saved.clarification_round.len(), 2);
    for ((q, path), (title, _)) in saved
        .questions
        .iter()
        .zip(&saved.clarification_round)
        .zip(QUESTIONS)
    {
        assert_eq!(&q.path, path);
        assert_eq!(q.question, title);
        assert_eq!(parse_note(&after[path]).unwrap().0["title"], title);
    }
    let replies: Vec<_> = saved
        .history
        .iter()
        .filter(|m| m["role"] == "tool")
        .collect();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["tool_call_id"], "ask-booking");
    let receipt: Value = serde_json::from_str(replies[0]["content"].as_str().unwrap()).unwrap();
    assert_eq!(receipt["question_paths"], json!(saved.clarification_round));
    assert_eq!(after.len(), 2);
    for (path, raw) in before {
        assert_eq!(after[&path], raw);
    }
    drop(rt);

    let rt = Runtime::open_chat(Workspace::open(&w.root).unwrap(), cfg)
        .await
        .unwrap();
    let mut reopened: Session = rt.store.load(&id).unwrap();
    assert_eq!(reopened.clarification_round, saved.clarification_round);
    reopened.request_continue();
    assert!(
        rt.run(&mut reopened, None, &events, &CancellationToken::new())
            .await
            .unwrap_err()
            .to_string()
            .contains("session is paused")
    );
    assert_eq!(
        rt.store.load::<Value>(&id).unwrap(),
        serde_json::to_value(&saved).unwrap()
    );
    assert_eq!(notes(&w, &id), after);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn before_first_question_write() {
    exercise_reopen(Some(0), false).await;
}
#[tokio::test]
async fn after_first_question_write() {
    exercise_reopen(Some(1), false).await;
}
#[tokio::test]
async fn after_all_questions_before_session_save() {
    exercise_reopen(Some(2), false).await;
}
#[tokio::test]
async fn completed_round_reopened_without_replay() {
    exercise_reopen(None, false).await;
}

#[tokio::test]
async fn manually_edited_partial_round_requires_reconciliation() {
    exercise_reopen(Some(1), true).await;
}

#[tokio::test]
async fn grounding_question_reopens_at_each_publication_boundary_without_review_replay() {
    for (written, conflict, legacy) in [
        (0, false, None),
        (1, false, None),
        (1, true, None),
        (1, false, Some("started")),
        (1, false, Some("completed")),
    ] {
        let (_dir, w) = fixture();
        let source = "01_Sources/Assets/interview.txt";
        atomic_write(&w.path(source).unwrap(), b"Deposit unknown.").unwrap();
        let target = "04_Requirements/PRD-BOOKING.md";
        let claim = "Deposit is 30%.";
        let content=note(json!({"id":"PRD-BOOKING","type":"prd","title":"Booking","doc_status":"draft","language":w.language().unwrap()}),&format!("# Booking\n\n{claim}")).unwrap();
        let args = json!({"path":target,"content":content,"expected_hash":null,"citations":[{"path":source,"sha256":hash(b"Deposit unknown.")}]});
        let review = json!({"decision":"needs_clarification","checked_sources":[source],
            "assessments":[{"unit_id":1,"classification":"structural","rationale":"Heading","evidence":[]},{"unit_id":2,"classification":"needs_clarification","rationale":"No decision","evidence":[]}],
            "findings":[{"unit_id":2,"reason":"Unknown amount"}],"question":QUESTIONS[0].0,"body":QUESTIONS[0].1});
        let tool = |i, id, name, args: Value| json!({"index":i,"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}});
        let fixtures = [
            vec![
                tool(0, "draft", "write_draft", args),
                tool(1, "later", "pm", json!({"command":"coverage","args":[]})),
            ],
            vec![tool(0, "review", "submit_grounding_review", review)],
        ];
        let requests = Arc::new(AtomicUsize::new(0));
        let seen = requests.clone();
        let router=Router::new().route("/v1/chat/completions",post(move |_: axum::body::Bytes|{
            let calls=&fixtures[seen.fetch_add(1,Ordering::SeqCst)];
            let response=json!({"choices":[{"delta":{"tool_calls":calls},"finish_reason":"tool_calls"}]});
            async move {([("content-type","text/event-stream")],format!("data: {response}\n\ndata: [DONE]\n\n"))}
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = config(
            format!("http://{}/v1", listener.local_addr().unwrap()),
            crate::config::Protocol::ChatCompletions,
        );
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "prd").unwrap();
        rt.input(&mut s, "Draft classroom policy.").unwrap();
        let id = s.id.clone();
        rt.interrupt_ask_after_files = Some(written);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let events = tx.clone();
        let crash = tokio::spawn(async move {
            rt.run(&mut s, None, &events, &CancellationToken::new())
                .await
                .unwrap()
        })
        .await
        .unwrap_err()
        .into_panic();
        assert_eq!(
            crash.downcast_ref::<Interrupted>(),
            Some(&Interrupted(written))
        );
        let rt = Runtime::open_chat(Workspace::open(&w.root).unwrap(), cfg)
            .await
            .unwrap();
        let mut s: Session = rt.store.load(&id).unwrap();
        let plan = QuestionIntent::pending(&rt.store, &s).unwrap().unwrap();
        let packet = plan.grounding.unwrap().packet_sha256;
        assert_eq!(packet, s.draft_reviews[0].packet_sha256);
        let q = &plan.questions[0];
        assert_eq!(notes(&w, &id).len(), written);
        if let Some(old_state) = legacy {
            // Model the two persisted layouts from before grounding intents.
            let result=(old_state=="completed").then(||json!({"status":"blocked_by_grounding","question_path":q.path,"packet_sha256":packet}).to_string());
            rusqlite::Connection::open(w.path(".pm-agent/runtime.sqlite3").unwrap())
                .unwrap()
                .execute(
                    "UPDATE ledger SET status=?1,result=?2 WHERE session=?3 AND call_id=?4",
                    rusqlite::params![old_state, result, id, s.pending[0].local_id()],
                )
                .unwrap();
            s.request_continue();
            rt.run(&mut s, None, &tx, &CancellationToken::new())
                .await
                .unwrap();
            assert!(s.error.as_deref().unwrap().contains("matching backup"));
            assert!(s.questions.is_empty() && s.pending.len() == 2);
            assert!(crate::approval::discard_pending(&w, &rt.store, &mut s).is_err());
            assert!(rt.reconcile(&mut s, "inspected").is_err());
            assert!(recover_questions(&w, &rt.store, &mut s, &tx).is_err());
            assert_eq!(w.read(&q.path).unwrap(), q.document);
            assert!(!w.path(target).unwrap().exists());
            assert_eq!(requests.load(Ordering::SeqCst), 2);
            server.abort();
            continue;
        }
        if conflict {
            std::fs::write(w.path(&q.path).unwrap(), "Manual edit").unwrap();
        }
        s.request_continue();
        rt.run(&mut s, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        if conflict {
            assert_eq!(s.status, Status::NeedsReconciliation);
            assert_eq!(w.read(&q.path).unwrap(), "Manual edit");
            assert!(rt.reconcile(&mut s, "finished").is_err());
            assert!(crate::approval::discard_pending(&w, &rt.store, &mut s).is_err());
            std::fs::rename(w.path(&q.path).unwrap(), _dir.path().join("saved-edit.txt")).unwrap();
            s = rt.store.load(&id).unwrap();
            recover_questions(&w, &rt.store, &mut s, &tx).unwrap();
        }
        let mut saved: Session = rt.store.load(&id).unwrap();
        assert_eq!(saved.status, Status::WaitingClarification);
        assert_eq!(saved.clarification_round, vec![q.path.clone()]);
        assert_eq!(notes(&w, &id)[&q.path], q.document);
        assert_eq!(saved.questions.len(), 1);
        assert!(saved.pending.is_empty());
        assert!(recover_questions(&w, &rt.store, &mut saved, &tx).is_err());
        let calls = rt.store.calls(&id).unwrap();
        assert_eq!(calls.len(), 1);
        let result: Value = serde_json::from_str(calls[0].result.as_ref().unwrap()).unwrap();
        assert_eq!(result["status"], "blocked_by_grounding");
        assert_eq!(result["packet_sha256"], packet);
        assert_eq!(result["question_path"], q.path);
        assert!(saved.history.iter().any(|m| {
            m["tool_call_id"] == "later"
                && m["content"]
                    .as_str()
                    .unwrap()
                    .contains("blocked_by_clarification")
        }));
        assert!(!w.path(target).unwrap().exists());
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        server.abort();
    }
}

#[tokio::test]
async fn deferred_question_recovery_retains_the_original_pending_write_once() {
    for boundary in [0, 1] {
        let (_dir, w) = fixture();
        let cfg = config(
            "http://127.0.0.1:1/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
        let mut s = Session::new(&cfg, "workflow").unwrap();
        let args = json!({"question":QUESTIONS[0].0,"body":QUESTIONS[0].1,"blocking_scope":"records","affected_paths":["06_Delivery/Release.md"]});
        let ask = Call {
            id: "ask".into(),
            execution_id: None,
            name: "ask_clarification".into(),
            arguments: args.to_string(),
        };
        let draft = Call {
            id: "write".into(),
            execution_id: None,
            name: "write_draft".into(),
            arguments: "{}".into(),
        };
        s.pending = vec![ask.clone(), draft.clone()];
        s.status = Status::Running;
        rt.save(&s).unwrap();
        let id = s.id.clone();
        let mut plan = rt.plan_questions(&s, &args).unwrap();
        plan.later_gate = true;
        let q = plan.questions[0].path.clone();
        rt.store
            .begin_question_round(&id, &ask, &serde_json::to_string(&plan).unwrap())
            .unwrap();
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            plan.finish(&w, &rt.store, &mut s, &tx, |n| {
                if n == boundary {
                    std::panic::panic_any(Interrupted(n));
                }
            })
            .unwrap();
        }));
        assert_eq!(
            attempt.unwrap_err().downcast_ref::<Interrupted>(),
            Some(&Interrupted(boundary))
        );
        drop(rt);
        let rt = Runtime::open_chat(w.clone(), cfg).await.unwrap();
        let mut saved: Session = rt.store.load(&id).unwrap();
        recover_questions(&w, &rt.store, &mut saved, &tx).unwrap();
        let recovered: Session = rt.store.load(&id).unwrap();
        assert_eq!(recovered.pending, vec![draft]);
        assert_eq!(recovered.status, Status::Running);
        assert_eq!(
            recovered.later_gate_questions.get(&q),
            Some(&hash(w.read(&q).unwrap().as_bytes()))
        );
        assert_eq!(recovered.questions.len(), 1);
        assert_eq!(notes(&w, &id).len(), 1);
        assert_eq!(rt.store.calls(&id).unwrap().len(), 1);
        assert!(
            QuestionIntent::pending(&rt.store, &recovered)
                .unwrap()
                .is_none()
        );
    }
}
