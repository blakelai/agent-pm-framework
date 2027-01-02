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

#[derive(Args, Clone)]
#[command(group(clap::ArgGroup::new("input").args(["prompt", "images"]).multiple(true)))]
pub struct ChatArgs {
    prompt: Option<String>,
    /// Submit one native read or write_draft JSON request. Use - for stdin. Writes require review and exact preview confirmation.
    #[arg(long,requires="json",conflicts_with_all=["prompt","images","skills","steer_stdin","inspect","respond","approve","deny","reconcile","answer","review_source","apply_draft","discard_pending","independent"])]
    submit: Option<String>,
    #[arg(long,requires="session",conflicts_with_all=["prompt","images","skills","steer_stdin","inspect"],help="Reply to the exact saved interaction with JSON {id,response}")]
    respond: Option<String>,
    #[arg(long,requires_all=["session","json"],conflicts_with_all=["prompt","images","skills","steer_stdin","confirm_provider"],help="Inspect the saved interaction and latest receipt offline")]
    inspect: bool,
    #[arg(help = msg!(help.list_published_targets_with_list_or))]
    #[arg(long,num_args=1..=3,value_name="ACTION",requires="session",conflicts_with_all=["prompt","images","approve","deny","answer","apply_draft","finish_grilling","exclude_question","discard_pending","recover_questions","reconcile","independent","steer_stdin","skills","review_source"])]
    #[arg(hide = true)]
    decision_draft: Vec<String>,
    #[arg(help = msg!(help.review_the_phase_conclusion_or_supply))]
    #[arg(long, num_args=0..=1, default_missing_value="preview", requires="session",conflicts_with_all=["prompt","answer","images","approve","deny","apply_draft","discard_pending","recover_questions","reconcile","independent","steer_stdin","json","confirm_provider","skills"])]
    #[arg(hide = true)]
    finish_grilling: Option<String>,
    #[arg(help = msg!(help.skip_one_unanswered_question_outside_this))]
    #[arg(long,requires="session",conflicts_with_all=["prompt","images","approve","deny","answer","apply_draft","finish_grilling","discard_pending","recover_questions","reconcile","independent","steer_stdin","json","confirm_provider","skills"])]
    #[arg(hide = true)]
    exclude_question: Option<String>,
    #[arg(help = msg!(help.attach_a_local_png_or_jpeg))]
    #[arg(long = "image", value_name = "PATH", conflicts_with_all = ["approve", "apply_draft", "deny", "discard_pending", "reconcile", "independent"])]
    images: Vec<String>,
    #[arg(long, hide = true)]
    stage: Option<String>,
    #[arg(long = "skill")]
    skills: Vec<String>,
    #[arg(long)]
    session: Option<String>,
    #[arg(help = msg!(help.confirm_sending_saved_context_to_this))]
    #[arg(long, requires = "session", conflicts_with_all = ["deny", "discard_pending"])]
    confirm_provider: Option<String>,
    #[arg(long, conflicts_with = "deny")]
    #[arg(hide = true)]
    approve: bool,
    #[arg(help = msg!(help.pause_before_each_reviewed_draft_in))]
    #[arg(long, requires = "prompt", conflicts_with = "answer")]
    preview_drafts: bool,
    #[arg(help = msg!(help.confirm_the_exact_draft_preview_shown))]
    #[arg(long, requires = "session", conflicts_with_all = ["prompt", "approve", "deny", "reconcile", "independent", "answer", "skills"])]
    #[arg(hide = true)]
    apply_draft: Option<String>,
    #[arg(long)]
    #[arg(hide = true)]
    deny: bool,
    #[arg(help = msg!(help.discard_undispatched_tools_and_previews_so))]
    #[arg(long, requires = "session", conflicts_with_all = ["prompt", "approve", "apply_draft", "deny", "reconcile", "independent", "answer", "skills", "steer_stdin"])]
    #[arg(hide = true)]
    discard_pending: bool,
    #[arg(help = msg!(help.verify_and_restore_the_original_pending))]
    #[arg(long, requires="session", conflicts_with_all=["prompt","images","approve","apply_draft","deny","discard_pending","reconcile","independent","answer","skills","steer_stdin","confirm_provider"])]
    #[arg(hide = true)]
    recover_questions: bool,
    #[arg(long)]
    #[arg(hide = true)]
    reconcile: Option<String>,
    #[arg(help = msg!(help.review_one_stale_split_estimate_pbi))]
    #[arg(long,requires="session",conflicts_with_all=["prompt","images","approve","deny","answer","apply_draft","finish_grilling","exclude_question","discard_pending","recover_questions","reconcile","independent","steer_stdin","json","confirm_provider","skills"])]
    #[arg(hide = true)]
    review_source: Option<String>,
    #[arg(help = msg!(help.accept_the_exact_reviewed_pins_and))]
    #[arg(long, requires = "review_source")]
    #[arg(hide = true)]
    accept_source: Option<String>,
    #[arg(help = msg!(help.continue_evidence_backed_independent_work_without))]
    #[arg(long, requires = "session", conflicts_with_all = ["prompt", "answer", "approve", "deny", "reconcile"])]
    #[arg(hide = true)]
    independent: bool,
    #[arg(help = msg!(help.associate_the_message_with_this_question))]
    #[arg(long, requires_all = ["session", "input"], conflicts_with_all = ["approve", "deny", "reconcile"])]
    #[arg(hide = true)]
    answer: Option<String>,
    #[arg(help = msg!(help.stream_versioned_execution_events_as_json))]
    #[arg(long)]
    json: bool,
    #[arg(help = msg!(help.receive_correction_frames_as_jsonl_on))]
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

    use pm_agent::runtime::{Action, ChatAnswer};
    let mut args = args.clone();
    let mut input = None;
    if let Some(id) = &args.session {
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
        let mut saved: Session = store.load(id)?;
        saved.inspect_interruption(&store)?;
        if saved.is_chat() {
            ensure!(
                !args.approve
                    && !args.deny
                    && args.answer.is_none()
                    && args.apply_draft.is_none()
                    && !args.discard_pending
                    && !args.recover_questions
                    && args.reconcile.is_none()
                    && args.stage.is_none()
                    && args.finish_grilling.is_none()
                    && args.exclude_question.is_none()
                    && args.review_source.is_none()
                    && args.decision_draft.is_empty()
                    && !args.independent,
                "Legacy action unavailable. Use --inspect --json and --respond with the exact interaction ID."
            );
        }
        if args.inspect {
            let stream = json.as_mut().context("Inspection requires JSON")?;
            stream.start(&saved)?;
            stream.finish(&workspace, &saved)?;
            return Ok(0);
        }
        if let Some(raw) = &args.respond {
            match saved.check_response(serde_json::from_str(raw)?)? {
                Action::Approve {} => {
                    if let Some(p) = saved.draft_preview {
                        args.apply_draft = Some(p.id)
                    } else {
                        args.approve = true
                    }
                }
                Action::Deny {} => args.deny = true,
                Action::Discard {} => args.discard_pending = true,
                Action::Reconcile { outcome } => args.reconcile = Some(outcome),
                reply => input = Some(reply),
            }
        }
    }
    if args.decision_draft == ["list"] {
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
        let saved: Session = store.load(
            args.session
                .as_deref()
                .context(msg!(chat_cli.session_required))?,
        )?;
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
            println!(msg!(chat_cli.continue_the_original_task_or_select));
            for c in options.available {
                println!(
                    msg!(fmt chat_cli.decision_draft),
                    c.title,
                    c.action(),
                    c.question_id(),
                    c.target()
                );
            }
            for row in options.blocked {
                println!(msg!(fmt chat_cli.blocked), row = row);
            }
            for row in options.adopted {
                println!(msg!(fmt chat_cli.adopted), row = row);
            }
        }
        return Ok(0);
    }
    if let Some(id) = &args.exclude_question {
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
        let mut session: Session = store.load(
            args.session
                .as_deref()
                .context(msg!(chat_cli.session_required))?,
        )?;
        session.exclude_question(&workspace, &store, id)?;
        println!(
            msg!(fmt chat_cli.outside_current_scope_unanswered_dependent_work),
            id = id
        );
        return Ok(0);
    }

    if let Some(token) = &args.finish_grilling {
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
        let mut session: Session = store.load(
            args.session
                .as_deref()
                .context(msg!(chat_cli.session_required))?,
        )?;
        let result = session.finish_grilling(
            &workspace,
            &store,
            (token != "preview").then_some(token.as_str()),
        )?;
        if let Some((preview, digest)) = result.rsplit_once("\nConfirm with /finish-grilling ") {
            println!(
                msg!(fmt chat_cli.confirm_with_chat_session_finish_grilling),
                session.id,
                preview = preview,
                digest = digest
            );
        } else {
            println!("{result}");
            for q in session.questions.iter().filter(|q| q.is_pending()) {
                if pm_agent::clarification::execution::classify_estimate(&workspace, &q.path, None)
                    .is_ok()
                {
                    println!(
                        msg!(fmt chat_cli.if_only_effort_is_undecided_review),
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
            .context(msg!(chat_cli.use_session_with_deny))?;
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
                .unwrap_or(msg!(chat_cli.question_round_recovered_resume_this_chat))
        } else if args.discard_pending {
            session = pm_agent::approval::discard_reopened(&workspace, &lock, &store, id)?;
            if session.status == Status::NeedsReconciliation {
                msg!(chat_cli.record_the_interrupted_tool_s_actual)
            } else {
                msg!(chat_cli.pending_tools_cleared_resume_this_session)
            }
        } else {
            let call = session
                .pending
                .first()
                .context(msg!(chat_cli.no_call_awaiting_approval))?
                .clone();
            let draft = session.status == Status::WaitingDraftReview;
            pm_agent::approval::deny(&workspace, &store, &mut session, &call)?;
            if draft {
                msg!(chat_cli.draft_preview_discarded_agent_response_stopped)
            } else {
                msg!(chat_cli.tool_use_denied_agent_response_stopped)
            }
        };
        if let Some(stream) = json {
            stream.finish(&workspace, &session)?;
        } else {
            eprintln!(
                msg!(fmt chat_cli.session_state),
                session.id,
                session.status,
                message = message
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
        saved.inspect_interruption(&store)?;
        if saved.discard_after_reconcile.is_some() {
            ensure!(
                args.prompt.is_none()
                    && !args.approve
                    && args.skills.is_empty()
                    && !args.steer_stdin,
                msg!(chat_cli.reconcile_the_saved_discard_separately_then)
            );
            if let Some(stream) = json {
                stream.start(&saved)?;
            }
            pm_agent::approval::reconcile_before_discard(&workspace, &store, &mut saved, observed)?;
            if let Some(stream) = json {
                stream.finish(&workspace, &saved)?;
            } else {
                eprintln!(
                    msg!(fmt chat_cli.session_state_cancelled_outcome_recorded_and),
                    saved.id
                );
            }
            return Ok(0);
        }
    }

    // A saved pause can be inspected with JSON without loading provider or MCP configuration.
    if let Some(stream) = json
        && input.is_none()
        && args.decision_draft.is_empty()
        && args.submit.is_none()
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
        let mut saved: Session = store.load(id)?;
        let original = saved.status;
        saved.inspect_interruption(&store)?;
        if original != saved.status && saved.status == Status::NeedsReconciliation {
            store.save(id, &saved)?;
        }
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
        None => {
            ensure!(args.stage.is_none(), "Select a Skill instead of a stage");
            Session::chat(&config)?
        }
    };
    session.inspect_interruption(&store)?;
    if session.is_chat() {
        ensure!(
            args.decision_draft.is_empty() && !args.independent,
            "Legacy session control"
        );
    }
    if let Some(stream) = json {
        stream.start(&session)?;
    }
    if let Some(endpoint) = &args.confirm_provider {
        session.confirm_provider_transfer(&config, endpoint)?;
    }
    session
        .check_provider_transfer(&config)
        .context(msg!(chat_cli.resume_with_confirm_provider_endpoint_after))?;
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
            msg!(chat_cli.cannot_change_skills_while_a_tool)
        );
        session.select_skills(&runtime.workspace, &args.skills)?;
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
    if let Some(reply) = &input {
        let (question, answer) = match reply {
            Action::Text { question, text } => (question, ChatAnswer::Text(text)),
            Action::Selection { question, index } => (question, ChatAnswer::Selection(*index)),
            Action::Defer { question } => (question, ChatAnswer::Defer),
            Action::Decline { question } => (question, ChatAnswer::Decline),
            _ => unreachable!(),
        };
        session.answer_chat(&runtime.workspace, &runtime.store, question, answer)?;
    } else if !args.decision_draft.is_empty() {
        let [action, id, path] = args.decision_draft.as_slice() else {
            anyhow::bail!(msg!(chat_cli.select_exactly_one_decision_draft));
        };
        runtime.decision_draft(&mut session, action, id, path)?;
    } else if args.independent {
        runtime.continue_independent(&mut session)?;
    } else if let Some(input) = &args.submit {
        let request = if input == "-" {
            serde_json::from_reader(std::io::stdin().lock())?
        } else {
            serde_json::from_str(input)?
        };
        runtime.submit_document(&mut session, request)?;
    } else if args.prompt.is_some() || !images.is_empty() {
        let prompt = args.prompt.as_deref().unwrap_or_default();
        if let Some(id) = &args.answer {
            runtime.answer_with_images(&mut session, id, prompt, &images)?;
        } else {
            let marked;
            let prompt = if args.preview_drafts {
                marked = format!(msg!(fmt chat_cli.preview_drafts), prompt = prompt);
                &marked
            } else {
                prompt
            };
            runtime.input_with_skills(&mut session, prompt, &images, &args.skills)?;
        }
    } else {
        session.request_continue();
    }

    if !(session.is_chat() && session.status == Status::WaitingClarification
        || args.approve && session.status == Status::WaitingApproval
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
                reject(msg!(chat_cli.could_not_read_correction_input).into());
                break;
            }
        };
        if n == 0 {
            break;
        }
        if n > MAX_FRAME {
            if !reject(msg!(chat_cli.correction_frame_exceeds_the_size_limit).into()) {
                break;
            }
            if frame.last() != Some(&b'\n') && reader.skip_until(b'\n').is_err() {
                break;
            }
            continue;
        }
        let result = serde_json::from_slice::<Input>(&frame)
            .map_err(|_| anyhow::anyhow!(msg!(chat_cli.expected_one_json_correction_with_turn)))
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
            println!(
                msg!(fmt chat_cli.correction_from_completed_response),
                text = text
            );
        }
        Event::Notice(text) => eprintln!("\n{text}"),
        Event::ContextCompacted(report) => eprintln!(
            msg!(fmt chat_cli.compacted_older_history_items_for_model),
            report.archived_items
        ),
        Event::Tool { call, state, .. } => {
            eprintln!(msg!(fmt chat_cli.tool), call.name, state = state)
        }
        _ => {}
    }
    Ok(())
}

fn print_session(workspace: &Workspace, session: &Session) -> Result<()> {
    if let Some(request) = session.interaction() {
        eprintln!(
            "--respond {{\"id\":\"{}\",\"response\":...}}\n{}",
            request.id,
            serde_json::to_string_pretty(&request)?
        );
    } else if session.status == Status::WaitingDraftReview {
        let preview = session
            .draft_preview
            .as_ref()
            .context(msg!(chat_cli.missing_saved_draft_preview))?;
        eprintln!(
            msg!(fmt chat_cli.draft_preview_apply_pm_agent_vault),
            preview.id,
            pm_agent::diagnostics::readable(&preview.text),
            session.id,
            preview.id,
            session.id
        );
    }
    eprintln!(
        msg!(fmt chat_cli.session_state_resume_pm_agent_vault),
        session.id, session.status, session.id
    );
    if let Some(check) = session.handoff_summary(workspace) {
        eprintln!("{check}");
    }
    let (continuation, receipts) = session.continuation_and_receipts(workspace)?;
    if let Some(warning) = session.receipt_warning(workspace, &receipts) {
        eprintln!("{warning}");
    }
    if let Some(summary) = continuation.and_then(|result| result.summary()) {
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
