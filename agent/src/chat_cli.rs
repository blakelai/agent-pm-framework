mod json_lines;

use anyhow::{Context, Result, ensure};
use clap::Args;
use pm_agent::{
    chat_images::{self, Image},
    config::Config,
    provider::Event,
    runtime::{Runtime, Session, Status},
    steering::{Feedback, Input, MAX_TEXT_BYTES, Turn},
    store::Store,
    workspace::{Workspace, WorkspaceLock},
};
use std::{
    io::{BufRead, Read, Write},
    path::Path,
};
use tokio_util::sync::CancellationToken;

#[derive(Args)]
#[command(group(clap::ArgGroup::new("input").args(["prompt", "images"]).multiple(true)))]
pub struct ChatArgs {
    prompt: Option<String>,
    /// List published targets with list, or preview one with create|revise|revise-only QUESTION_ID PATH.
    #[arg(long,num_args=1..=3,value_name="ACTION",requires="session",conflicts_with_all=["prompt","images","approve","deny","answer","apply_draft","finish_grilling","exclude_question","discard_pending","recover_questions","reconcile","independent","steer_stdin","skills","review_source"])]
    decision_draft: Vec<String>,
    /// Review the phase conclusion, or supply its exact displayed digest to save.
    #[arg(long, num_args=0..=1, default_missing_value="preview", requires="session",conflicts_with_all=["prompt","answer","images","approve","deny","apply_draft","discard_pending","recover_questions","reconcile","independent","steer_stdin","json","confirm_provider","skills"])]
    finish_grilling: Option<String>,
    /// Skip one unanswered question outside this task, preserving the Vault blocker.
    #[arg(long,requires="session",conflicts_with_all=["prompt","images","approve","deny","answer","apply_draft","finish_grilling","discard_pending","recover_questions","reconcile","independent","steer_stdin","json","confirm_provider","skills"])]
    exclude_question: Option<String>,
    /// Attach a local PNG or JPEG for the model. Repeat for multiple images.
    #[arg(long = "image", value_name = "PATH", conflicts_with_all = ["approve", "apply_draft", "deny", "discard_pending", "reconcile", "independent"])]
    images: Vec<String>,
    #[arg(long, default_value = "workflow")]
    stage: String,
    #[arg(long = "skill")]
    skills: Vec<String>,
    #[arg(long)]
    session: Option<String>,
    /// Confirm sending saved context to this exact configured provider endpoint.
    #[arg(long, requires = "session", conflicts_with_all = ["deny", "discard_pending"])]
    confirm_provider: Option<String>,
    #[arg(long, conflicts_with = "deny")]
    approve: bool,
    /// Pause before each reviewed draft in this task.
    #[arg(long, requires = "prompt", conflicts_with = "answer")]
    preview_drafts: bool,
    /// Confirm the exact draft preview shown by Chat.
    #[arg(long, requires = "session", conflicts_with_all = ["prompt", "approve", "deny", "reconcile", "independent", "answer", "skills"])]
    apply_draft: Option<String>,
    #[arg(long)]
    deny: bool,
    /// Discard undispatched tools and previews so the session can plan again.
    #[arg(long, requires = "session", conflicts_with_all = ["prompt", "approve", "apply_draft", "deny", "reconcile", "independent", "answer", "skills", "steer_stdin"])]
    discard_pending: bool,
    /// Verify and restore the original pending clarification round without model requests.
    #[arg(long, requires="session", conflicts_with_all=["prompt","images","approve","apply_draft","deny","discard_pending","reconcile","independent","answer","skills","steer_stdin","confirm_provider"])]
    recover_questions: bool,
    #[arg(long)]
    reconcile: Option<String>,
    /// Review one stale split-estimate PBI or downstream case. No write without --accept-source.
    #[arg(long,requires="session",conflicts_with_all=["prompt","images","approve","deny","answer","apply_draft","finish_grilling","exclude_question","discard_pending","recover_questions","reconcile","independent","steer_stdin","json","confirm_provider","skills"])]
    review_source: Option<String>,
    /// Accept the exact reviewed pins and retain only the shown expected effort for unchanged work.
    #[arg(long, requires = "review_source")]
    accept_source: Option<String>,
    /// Continue evidence-backed independent work without answering open questions.
    #[arg(long, requires = "session", conflicts_with_all = ["prompt", "answer", "approve", "deny", "reconcile"])]
    independent: bool,
    /// Associate the message with this question ID or exact path.
    #[arg(long, requires_all = ["session", "input"], conflicts_with_all = ["approve", "deny", "reconcile"])]
    answer: Option<String>,
    /// Stream versioned execution events as JSON Lines on stdout.
    #[arg(long)]
    json: bool,
    /// Receive correction frames as JSONL on stdin while this Chat turn runs.
    #[arg(long, requires = "json", conflicts_with = "deny")]
    steer_stdin: bool,
}

pub async fn run(args: &ChatArgs, vault: &Path, config: Option<&Path>) -> Result<i32> {
    let turn = Turn::default();
    let mut json = args.json.then(|| json_lines::Stream::new(turn.id()));
    match run_chat(args, vault, config, &mut json, &turn).await {
        Ok(code) => Ok(code),
        Err(error) => match &mut json {
            Some(stream) => {
                stream.error(&error)?;
                Ok(1)
            }
            None => Err(error),
        },
    }
}

async fn run_chat(
    args: &ChatArgs,
    vault: &Path,
    config: Option<&Path>,
    json: &mut Option<json_lines::Stream>,
    turn: &Turn,
) -> Result<i32> {
    let workspace = Workspace::open(vault)?;
    let default_config = workspace.path(".pm-agent")?.join("config.toml");
    let config = config.unwrap_or(&default_config);
    let lock = WorkspaceLock::acquire(&workspace)?;

    if args.decision_draft == ["list"] {
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
        let saved: Session = store.load(args.session.as_deref().context("Session required")?)?;
        let options = saved.draft_options(&workspace)?;
        if args.json {
            let available = options
                .available
                .iter()
                .map(|c| {
                    serde_json::json!({
                        "question_id":c.question_id(),"title":c.title,
                        "target":c.target(),"action":c.action()
                    })
                })
                .collect::<Vec<_>>();
            println!(
                "{}",
                serde_json::json!({"available":available,"blocked":options.blocked,"adopted":options.adopted})
            );
        } else {
            println!("Continue the original task or select one target for preview.");
            for c in options.available {
                println!(
                    "{} · --decision-draft {} {} {:?}",
                    c.title,
                    c.action(),
                    c.question_id(),
                    c.target()
                );
            }
            for row in options.blocked {
                println!("Blocked · {row}");
            }
            for row in options.adopted {
                println!("Adopted · {row}");
            }
        }
        return Ok(0);
    }
    if let Some(id) = &args.exclude_question {
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
        let mut session: Session =
            store.load(args.session.as_deref().context("Session required")?)?;
        session.exclude_question(&workspace, &store, id)?;
        println!(
            "Outside current scope: {id}. Unanswered; dependent work remains blocked. Use --independent to continue."
        );
        return Ok(0);
    }

    if let Some(token) = &args.finish_grilling {
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
        let mut session: Session =
            store.load(args.session.as_deref().context("Session required")?)?;
        let result = session.finish_grilling(
            &workspace,
            &store,
            (token != "preview").then_some(token.as_str()),
        )?;
        if let Some((preview, digest)) = result.rsplit_once("\nConfirm with /finish-grilling ") {
            println!(
                "{preview}\nConfirm with chat --session {} --finish-grilling {digest}",
                session.id
            );
        } else {
            println!("{result}");
            for q in session.questions.iter().filter(|q| q.is_pending()) {
                if pm_agent::clarification::execution::classify_estimate(&workspace, &q.path, None)
                    .is_ok()
                {
                    println!(
                        "If only effort is undecided, review independent test design with questions estimate-scope {} then confirm with --expect <review_sha256> before chat --session {} --independent.",
                        q.path, session.id
                    );
                }
            }
        }
        return Ok(0);
    }
    if args.deny || args.discard_pending || args.recover_questions {
        let id = args
            .session
            .as_deref()
            .context("Use --session with --deny")?;
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
        let mut session: Session = store.load(id)?;
        if let Some(stream) = json {
            stream.start(&session)?;
        }
        let message = if args.recover_questions {
            let (events, _) = tokio::sync::mpsc::unbounded_channel();
            pm_agent::runtime::recover_questions(&workspace, &store, &mut session, &events)?;
            session
                .error
                .as_deref()
                .unwrap_or("Question round recovered. Resume this Chat and open F12.")
        } else if args.discard_pending {
            session = pm_agent::approval::discard_reopened(&workspace, &lock, &store, id)?;
            if session.status == Status::NeedsReconciliation {
                "Record the interrupted tool's actual outcome with --reconcile before continuing."
            } else {
                "Pending tools cleared. Resume this session to plan again."
            }
        } else {
            let call = session
                .pending
                .first()
                .context("No call awaiting approval")?
                .clone();
            let draft = session.status == Status::WaitingDraftReview;
            pm_agent::approval::deny(&workspace, &store, &mut session, &call)?;
            if draft {
                "Draft preview discarded; Agent response stopped."
            } else {
                "Tool use denied; Agent response stopped."
            }
        };
        if let Some(stream) = json {
            stream.finish(&workspace, &session)?;
        } else {
            eprintln!(
                "Session: {}\nState: {:?}\n{message}",
                session.id, session.status
            );
        }
        return Ok(if session.status == Status::NeedsReconciliation {
            2
        } else {
            0
        });
    }

    if let (Some(id), Some(observed)) = (&args.session, &args.reconcile) {
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
        let mut saved: Session = store.load(id)?;
        if saved.discard_after_reconcile.is_some() {
            ensure!(
                args.prompt.is_none()
                    && !args.approve
                    && args.skills.is_empty()
                    && !args.steer_stdin,
                "Reconcile the saved discard separately, then resume to continue"
            );
            if let Some(stream) = json {
                stream.start(&saved)?;
            }
            pm_agent::approval::reconcile_before_discard(&workspace, &store, &mut saved, observed)?;
            if let Some(stream) = json {
                stream.finish(&workspace, &saved)?;
            } else {
                eprintln!(
                    "Session: {}\nState: Cancelled\nOutcome recorded and pending tools discarded. Resume this session to plan again.",
                    saved.id
                );
            }
            return Ok(0);
        }
    }

    // A saved pause can be inspected with JSON without loading provider or MCP configuration.
    if let Some(stream) = json
        && args.decision_draft.is_empty()
        && args.prompt.is_none()
        && args.images.is_empty()
        && !args.approve
        && args.apply_draft.is_none()
        && args.reconcile.is_none()
        && !args.independent
        && args.confirm_provider.is_none()
        && args.skills.is_empty()
        && let Some(id) = &args.session
    {
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
        let saved: Session = store.load(id)?;
        if matches!(
            saved.status,
            Status::WaitingClarification
                | Status::WaitingApproval
                | Status::WaitingDraftReview
                | Status::NeedsReconciliation
        ) {
            stream.start(&saved)?;
            stream.finish(&workspace, &saved)?;
            return Ok(exit_code(saved.status));
        }
    }

    let config = Config::load(config)?;
    let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
    let mut session = match &args.session {
        Some(id) => store.load::<Session>(id)?,
        None => Session::new(&config, &args.stage)?,
    };
    if let Some(stream) = json {
        stream.start(&session)?;
    }
    if let Some(endpoint) = &args.confirm_provider {
        session.confirm_provider_transfer(&config, endpoint)?;
    }
    session.check_provider_transfer(&config).context(
        "Resume with --confirm-provider ENDPOINT after reviewing where saved messages, tool results and images will be sent",
    )?;
    chat_images::check_count(args.images.len())?;
    let images = args
        .images
        .iter()
        .map(|path| Image::from_file(&workspace, path))
        .collect::<Result<Vec<_>>>()?;
    let runtime = Runtime::open_chat(workspace, config).await?;
    if let Some(path) = &args.review_source {
        println!(
            "{}",
            runtime
                .review_source(&mut session, path, args.accept_source.as_deref())
                .await?
        );
        return Ok(0);
    }
    let new_input = (args.prompt.is_some() || !images.is_empty()) && args.answer.is_none();
    if !args.skills.is_empty() && !new_input {
        ensure!(
            session.pending.is_empty(),
            "Cannot change Skills while a tool is pending"
        );
        pm_agent::skills::Catalog::discover(&runtime.workspace)?.resolve(&args.skills)?;
        for name in &args.skills {
            if !session.selected_skills.contains(name) {
                session.selected_skills.push(name.clone());
            }
        }
    }
    let approved = if args.approve {
        let approved = session.pending.first().map(|c| c.local_id().to_owned());
        runtime.decision(&mut session, true)?;
        approved
    } else {
        None
    };
    if let Some(preview_id) = &args.apply_draft {
        runtime.confirm_draft(&mut session, preview_id)?;
    }
    if let Some(result) = &args.reconcile {
        runtime.reconcile(&mut session, result)?;
    }
    if !args.decision_draft.is_empty() {
        let [action, id, path] = args.decision_draft.as_slice() else {
            anyhow::bail!("Select exactly one decision draft");
        };
        runtime.decision_draft(&mut session, action, id, path)?;
    } else if args.independent {
        runtime.continue_independent(&mut session)?;
    } else if args.prompt.is_some() || !images.is_empty() {
        let prompt = args.prompt.as_deref().unwrap_or_default();
        if let Some(id) = &args.answer {
            runtime.answer_with_images(&mut session, id, prompt, &images)?;
        } else {
            let marked;
            let prompt = if args.preview_drafts {
                marked = format!("[preview-drafts] {prompt}");
                &marked
            } else {
                prompt
            };
            runtime.input_with_skills(&mut session, prompt, &images, &args.skills)?;
        }
    } else {
        session.request_continue();
    }

    if !(args.approve && session.status == Status::WaitingApproval
        || session.status == Status::WaitingDraftReview)
    {
        stream_run(
            &runtime,
            &mut session,
            approved,
            json,
            turn,
            args.steer_stdin,
        )
        .await?;
    } else if json.is_none()
        && let Some(error) = &session.error
    {
        eprintln!("{error}");
    }

    if let Some(stream) = json {
        stream.finish(&runtime.workspace, &session)?;
    } else {
        print_session(&runtime.workspace, &session)?;
    }
    Ok(exit_code(session.status))
}

async fn stream_run(
    runtime: &Runtime,
    session: &mut Session,
    approved: Option<String>,
    json: &mut Option<json_lines::Stream>,
    turn: &Turn,
    steer_stdin: bool,
) -> Result<()> {
    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    let signal_handler = tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        signal.cancel();
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    if steer_stdin {
        let (turn, tx) = (turn.clone(), tx.clone());
        // An open pipe must never delay Chat exit. This process owns the reader.
        std::thread::Builder::new()
            .name("chat-steering".into())
            .spawn(move || {
                let input = std::io::stdin();
                receive_corrections(input.lock(), &turn, &tx);
            })?;
    }
    let operation = runtime.run_with_turn(session, approved, &tx, &cancel, turn);
    tokio::pin!(operation);
    let result = loop {
        tokio::select! {
            result = &mut operation => break result,
            Some(event) = rx.recv() => {
                if let Err(error) = print_event(&runtime.workspace, json, event) {
                    cancel.cancel();
                    let _ = operation.await;
                    break Err(error);
                }
            }
        }
    };
    signal_handler.abort();
    // Drain events already queued before a runtime error or normal return.
    while let Ok(event) = rx.try_recv() {
        print_event(&runtime.workspace, json, event)?;
    }
    result
}

fn receive_corrections(
    mut reader: impl BufRead,
    turn: &Turn,
    events: &tokio::sync::mpsc::UnboundedSender<Event>,
) {
    // JSON escaping can expand each UTF-8 byte to six input bytes plus frame metadata.
    const MAX_FRAME: usize = 6 * MAX_TEXT_BYTES + 1024;
    let reject = |reason: String| {
        events
            .send(Event::Steering(Feedback::Rejected { reason }))
            .is_ok()
    };
    let mut frame = Vec::new();
    while !events.is_closed() {
        frame.clear();
        let n = match (&mut reader)
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut frame)
        {
            Ok(n) => n,
            Err(_) => {
                reject("Could not read correction input".into());
                break;
            }
        };
        if n == 0 {
            break;
        }
        if n > MAX_FRAME {
            if !reject("Correction frame exceeds the size limit".into()) {
                break;
            }
            if frame.last() != Some(&b'\n') && reader.skip_until(b'\n').is_err() {
                break;
            }
            continue;
        }
        let result = serde_json::from_slice::<Input>(&frame)
            .map_err(|_| anyhow::anyhow!("Expected one JSON correction with turn_id and text"))
            .and_then(|input| turn.submit(input));
        if let Err(error) = result
            && !reject(error.to_string())
        {
            break;
        }
    }
}

fn print_event(
    workspace: &Workspace,
    json: &mut Option<json_lines::Stream>,
    event: Event,
) -> Result<()> {
    if let Some(stream) = json {
        return stream.event(workspace, &event);
    }
    match event {
        Event::Text(text) => {
            print!("{text}");
            let _ = std::io::stdout().flush();
        }
        Event::ReplaceText { text, .. } => {
            println!("\n[Correction from completed response]\n{text}");
        }
        Event::Notice(text) => eprintln!("\n{text}"),
        Event::ContextCompacted(report) => eprintln!(
            "\nCompacted {} older history items for model replay. Full local history is saved.",
            report.archived_items
        ),
        Event::Tool { call, state, .. } => eprintln!("\nTool: {} — {state}", call.name),
        _ => {}
    }
    Ok(())
}

fn print_session(workspace: &Workspace, session: &Session) -> Result<()> {
    if session.status == Status::WaitingDraftReview {
        let preview = session
            .draft_preview
            .as_ref()
            .context("Missing saved draft preview")?;
        eprintln!(
            "\nDraft preview {}\n{}\nApply: pm-agent --vault <workspace> --config <config> chat --session {} --apply-draft {}\nDiscard: pm-agent --vault <workspace> chat --session {} --deny",
            preview.id,
            pm_agent::diagnostics::readable(&preview.text),
            session.id,
            preview.id,
            session.id
        );
    }
    eprintln!(
        "\nSession: {}\nState: {:?}\nResume: pm-agent --vault <workspace> --config <config> chat --session {} [reply]",
        session.id, session.status, session.id
    );
    if let Some(summary) = session
        .continuation(workspace)?
        .and_then(|result| result.summary())
    {
        eprintln!("{}", pm_agent::diagnostics::readable(&summary));
    }
    if let Some(goal) = &session.goal {
        eprintln!("\n{}", goal.report(workspace).markdown());
    }
    Ok(())
}

fn exit_code(status: Status) -> i32 {
    match status {
        Status::Failed | Status::Cancelled | Status::NeedsReconciliation | Status::LimitReached => {
            2
        }
        _ => 0,
    }
}
