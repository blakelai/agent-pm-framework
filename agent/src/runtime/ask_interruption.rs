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
            server.abort();
            return;
        }
        saved.request_continue();
        rt.run(&mut saved, None, &events, &CancellationToken::new())
            .await
            .unwrap();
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
