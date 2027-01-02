mod answer_form;
mod approval_prompt;
mod chat_actions;
mod completion;
mod delivery;
mod editor;
mod file_argument;
mod file_search;
mod form;
mod inspection;
mod markdown;
mod materials;
mod planner;
mod progress;
mod project_link;
mod questionnaire;
mod questions;
mod recovery;
mod refresh;
mod scenarios;
mod selection;
mod tool_display;
mod transcript;
mod view;
use crate::{
    chat_images::{self, ClipboardContent, ClipboardWriter},
    config::Config,
    provider::{Call, Event},
    runtime::{
        ProviderTransfer, RoundRecoveryAction, RoundRecoveryReview, Runtime, Session, Status,
    },
    skills::Catalog,
    store::Store,
    tools,
    workspace::{Workspace, WorkspaceLock},
};
use anyhow::{Context, Result, bail};
use crossterm::{
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        EventStream, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
        PushKeyboardEnhancementFlags,
    },
    execute,
};
use futures_util::StreamExt;
use std::path::PathBuf;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
pub use view::App;
use view::{Command, Panel};

enum Outcome {
    Session(Box<Session>),
    Pm { call: Call, result: String },
    Probe(crate::probe::Observation),
    Error(String),
    RejectedInput { text: String, error: String },
}
enum Action {
    Message(String),
    Continue,
    Independent,
    DecisionDraft(String, String, String),
    SelectedDraft(Box<crate::runtime::DraftChoice>),
    ResumeRound,
    Answer(String, String),
    Reconcile(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferChoice {
    session_id: String,
    checkpoint: Option<usize>,
    pub transfer: ProviderTransfer,
}

impl std::fmt::Display for TransferChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.transfer.fmt(f)
    }
}

impl std::error::Error for TransferChoice {}

fn confirm_destination(
    app: &mut App,
    config: &Config,
    session: &mut Session,
    branching: bool,
) -> Result<()> {
    let confirmed = app.confirmed_transfer.take();
    if let Some(transfer) = session.provider_transfer(config)? {
        let origin = app.rewind_draft.as_ref().filter(|_| branching);
        let choice = TransferChoice {
            session_id: origin
                .map_or(&session.id, |origin| &origin.session_id)
                .clone(),
            checkpoint: origin.map(|origin| origin.history_index),
            transfer,
        };
        if confirmed.as_ref() != Some(&choice) {
            return Err(choice.into());
        }
        session.confirm_provider_transfer(config, &choice.transfer.destination)?;
    }
    Ok(())
}
enum ComposerRequest {
    Paste(u64),
    Attach(u64, String),
    Copy(String),
}
enum ComposerResult {
    Read(u64, Result<ClipboardContent>),
    Copy(Result<()>),
}

fn composer_worker(
    workspace: Workspace,
    mut requests: mpsc::UnboundedReceiver<ComposerRequest>,
    results: mpsc::UnboundedSender<ComposerResult>,
) {
    let mut writer = ClipboardWriter::default();
    while let Some(request) = requests.blocking_recv() {
        let result = match request {
            ComposerRequest::Paste(generation) => {
                ComposerResult::Read(generation, chat_images::clipboard())
            }
            ComposerRequest::Attach(generation, path) => ComposerResult::Read(
                generation,
                chat_images::Image::from_file(&workspace, &path).map(ClipboardContent::Image),
            ),
            ComposerRequest::Copy(text) => ComposerResult::Copy(writer.set_text(text)),
        };
        if results.send(result).is_err() {
            break;
        }
    }
}

struct InputModes;
impl Drop for InputModes {
    fn drop(&mut self) {
        let _ = execute!(
            std::io::stdout(),
            PopKeyboardEnhancementFlags,
            DisableMouseCapture,
            DisableBracketedPaste
        );
        ratatui::restore();
    }
}
pub async fn run(workspace: Workspace, config_path: PathBuf, lock: WorkspaceLock) -> Result<()> {
    lock.verify(&workspace)?;
    let mut app = App::new(crate::retrieval::refresh(&workspace, false)?.0);
    if let Ok(catalog) = Catalog::discover(&workspace) {
        app.update_skills(&catalog);
    }
    if let Ok(config) = Config::load(&config_path) {
        app.model = config.active()?.model.clone();
    }
    let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
    let mut monitor = refresh::Monitor::new(&workspace, &app.docs);
    let mut terminal = ratatui::init();
    let _modes = InputModes;
    execute!(
        std::io::stdout(),
        EnableMouseCapture,
        EnableBracketedPaste,
        PushKeyboardEnhancementFlags(
            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
        )
    )?;
    let mut events = EventStream::new();
    let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<Outcome>();
    let mut cancellation = CancellationToken::new();
    let mut exit_when_idle = false;
    let mut repaint = tokio::time::interval(std::time::Duration::from_millis(33));
    let mut dirty = true;
    let mut polling = tokio::time::interval(refresh::INTERVAL);
    polling.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let (refresh_tx, mut refresh_rx) = mpsc::unbounded_channel();
    let (inspect_tx, mut inspect_rx) = mpsc::unbounded_channel();
    let mut inspection_running = false;
    let mut inspection_ticket = 0u64;
    let (material_tx, mut material_rx) = mpsc::unbounded_channel();
    let mut material_running = false;
    let mut material_ticket = 0u64;
    let (recovery_tx, mut recovery_rx) = mpsc::unbounded_channel();
    let (composer_tx, mut composer_rx) = mpsc::unbounded_channel();
    let (composer_requests, requests) = mpsc::unbounded_channel();
    // An immediate paste is processed after the preceding transcript copy.
    let composer_workspace = workspace.clone();
    tokio::task::spawn_blocking(move || composer_worker(composer_workspace, requests, composer_tx));
    let (file_requests, requests) = mpsc::unbounded_channel();
    let (file_results, mut file_matches) = mpsc::unbounded_channel();
    let file_workspace = workspace.clone();
    tokio::task::spawn_blocking(move || {
        file_search::worker(file_workspace, requests, file_results)
    });
    let mut previous_query = None;
    let mut file_ticket = 0u64;
    let mut draft_read_running = false;
    loop {
        let current_query = app.file_query().map(|q| (q.to_owned(), app.file_usage()));
        if current_query != previous_query {
            previous_query = current_query;
            file_ticket = file_ticket.wrapping_add(1);
            if let Some((query, usage)) = &previous_query {
                let _ = file_requests.send((file_ticket, query.clone(), usage.clone()));
            }
        }
        tokio::select! {
            Some((ticket, query, items)) = file_matches.recv() => {
                if ticket == file_ticket { dirty |= app.finish_file_search(&query, items); }
            },
            Some(result) = composer_rx.recv() => {
                match result {
                    ComposerResult::Read(generation, result) => {
                        draft_read_running = false;
                        app.finish_draft_read(generation, result);
                    }
                    ComposerResult::Copy(result) => app.finish_copy(result),
                }
                dirty = true;
            },
            _ = polling.tick(), if !matches!(&app.panel, Panel::Recovery(p) if p.running()) => {
                let retry = app.refresh_error.is_some()
                    || app.answer_form.as_ref().is_some_and(answer_form::AnswerForm::refresh_unavailable);
                if let Some(request) = monitor.request(refresh::View::of(&app), retry) {
                    let workspace = workspace.clone();
                    let sender = refresh_tx.clone();
                    tokio::spawn(async move {
                        let read = request.clone();
                        let result = tokio::task::spawn_blocking(move || refresh::scan(&workspace, &read))
                            .await.context(msg!(tui.refresh_worker_failed)).and_then(|r| r);
                        let _ = sender.send((request, result));
                    });
                }
            },
            Some((request, result)) = refresh_rx.recv() => {
                if monitor.finish(&request, result, &mut app) {
                    refresh_chat_questions(&workspace, &mut app);
                    dirty = true;
                }
            },
            Some((ticket, result)) = inspect_rx.recv() => {
                inspection_running = false;
                if let Panel::Inspector(inspector) = &mut app.panel { dirty |= inspector.finish(ticket, result); }
            },
            Some((ticket, result)) = material_rx.recv() => {
                material_running = false;
                if let Panel::Materials(panel) = &mut app.panel {dirty |= panel.finish(ticket, result);}
            },
            Some(result) = recovery_rx.recv() => {
                if let Panel::Recovery(panel) = &mut app.panel { panel.finish(result); }
                app.busy = false;
                monitor.invalidate();
                dirty = true;
            },
            _ = repaint.tick() => {
                if app.mode == view::Mode::Chat { dirty |= app.tick_chat(std::time::Instant::now()); }
                if dirty { app.refresh_answer_choices(&workspace); terminal.draw(|f| app.draw(f))?; dirty = false; }
            },
            Some(event)=rx.recv()=>{ dirty = true; app.provider_event(event); },
            Some(outcome)=done_rx.recv()=>{
                while let Ok(event) = rx.try_recv() { app.provider_event(event); }
                dirty = true;
                monitor.invalidate();
                app.busy=false;
                app.progress.finish(msg!(tui.operation_finished));
                let failed = matches!(outcome, Outcome::Error(_) | Outcome::RejectedInput { .. });
                match outcome {
                    Outcome::Session(s)=>{
                        finish_chat_outcome(&workspace,&store,&mut app,*s,cancellation.is_cancelled());
                    },
                    Outcome::Pm {call, result}=>{
                        let value = serde_json::from_str(&result).unwrap_or_default();
                        let label = if tool_display::failed(&value) {msg!(tui.project_operation_reported_errors_expand_for)} else {msg!(tui.project_operation_finished_review_the_result)};
                        app.status = label.into();
                        app.progress.finish(label);
                        app.messages.tool_at(&call, msg!(tui.result_recorded), Some(&result), Some(&workspace));
                    },
                    Outcome::Probe(observation)=>{
                        app.notice(&observation.markdown());
                        app.status=if observation.report.cancelled() {msg!(tui.probe_cancelled_partial_observations_saved)} else {msg!(tui.probe_finished_review_individual_observations)}.into();
                        app.progress.finish(app.status.clone());
                    },
                    Outcome::Error(text)=>{
                        app.progress.finish(msg!(tui.failed_expand_the_error_for_details));
                        if let Some(id)=app.session.as_ref().map(|s|s.id.clone())
                            && let Ok(saved)=store.load::<Session>(&id) {finish_chat_outcome(&workspace,&store,&mut app,saved,cancellation.is_cancelled());}
                        app.notice(&format!(msg!(fmt tui.error), text));
                    },
                    Outcome::RejectedInput{text,error}=>{
                        app.progress.finish(msg!(tui.input_was_not_accepted_review_the));
                        if app.input.text.is_empty() { app.input.insert(&text); }
                        app.notice(&format!(msg!(fmt tui.input_was_not_accepted_draft_retained), error = error, text = text));
                    },
                }
                app.finish_steering();
                refresh::manual(&workspace,&mut app,false);
                if exit_when_idle && !failed { break; }
                exit_when_idle = false;
            },
            event=events.next()=>{
                dirty = true;
                let Some(event)=event else {break;};
                let event = event?;
                app.refresh_answer_choices(&workspace);
                let command = app.event(event);
                if command != Command::None { monitor.invalidate(); }
                match command {
                    Command::Recovery => app.panel=Panel::Recovery(recovery::Recovery::default()),
                    Command::CloseRecovery | Command::ClosePlanning | Command::CloseDelivery
                    | Command::CloseQuestions | Command::CloseMaterials | Command::CloseInspection => app.panel=Panel::Workspace,
                    Command::RecoveryJob(job) => {
                        if let Panel::Recovery(panel)=&mut app.panel && !app.busy {
                            let cancel=CancellationToken::new();
                            panel.start(&job,cancel.clone());
                            app.busy=true;
                            let workspace=workspace.clone();let lock=lock.clone();let sender=recovery_tx.clone();
                            tokio::spawn(async move {
                                let result=tokio::task::spawn_blocking(move || recovery::execute(&workspace,&lock,job,&cancel))
                                    .await.context(msg!(tui.recovery_worker_failed)).and_then(|r|r);
                                let _=sender.send(result);
                            });
                        }
                    },
                    Command::None=>{},
                    Command::Quit=>{
                        if app.busy { cancellation.cancel(); app.progress.cancel(); exit_when_idle = true; app.status=msg!(tui.stopping_before_exit_waiting_for_the).into(); }
                        else { break; }
                    },
                    Command::Cancel=>{cancellation.cancel();app.progress.cancel();app.status=msg!(tui.cancelling_waiting_for_the_operation_outcome).into();},
                    Command::Refresh=>refresh::manual(&workspace,&mut app,true),
                    Command::Open(target)=>{
                        let result=if target.starts_with("https://") || target.starts_with("http://") {open_document(PathBuf::from(target))} else {workspace.path(&target).and_then(open_document)};
                        if let Err(e)=result {app.notice(&format!(msg!(fmt tui.error_open_document), crate::diagnostics::format_error(&e)));}
                    },
                    Command::OpenProjectLink{target,source}=>{
                        let result = project_link::open(&workspace, &mut app, &target, source.as_deref());
                        if let Err(e) = result {
                            let message = format!(msg!(fmt tui.could_not_open), target = target, e = e);
                            app.focus_question();
                            if let Some(form) = app.answer_form.as_mut().filter(|form| form.visible) {
                                form.message = message;
                            } else {
                                app.notice(&message);
                            }
                        }
                    },
                    command @ (Command::PasteClipboard | Command::AttachImage(_))=>{
                        if draft_read_running { app.status=msg!(tui.previous_read_is_finishing_try_again).into(); }
                        else {
                            let generation = app.start_draft_read();
                            let request = if let Command::AttachImage(path) = command {
                                ComposerRequest::Attach(generation, path)
                            } else {
                                ComposerRequest::Paste(generation)
                            };
                            draft_read_running = composer_requests.send(request).is_ok();
                            if !draft_read_running {
                                app.finish_draft_read(generation, Err(anyhow::anyhow!(msg!(tui.input_worker_unavailable))));
                            }
                        }
                    },
                    Command::CopyText(text)=>{
                        if composer_requests.send(ComposerRequest::Copy(text)).is_err() {
                            app.finish_copy(Err(anyhow::anyhow!(msg!(tui.clipboard_worker_unavailable))));
                        }
                    },
                    Command::RefreshSkills=>match Catalog::discover(&workspace) { Ok(c)=>app.update_skills(&c), Err(e)=>{app.clear_skills();app.notice(&format!(msg!(fmt tui.error_load_skills), crate::diagnostics::format_error(&e)));} },
                    Command::Skills=>match Catalog::discover(&workspace) {Ok(c)=>app.skills_menu(c),Err(e)=>app.notice(&format!(msg!(fmt tui.error_load_skills), crate::diagnostics::format_error(&e)))},
                    Command::Planning=>{
                        let snapshot=crate::schedule::Snapshot::load(&workspace);
                        if let Panel::Planner(planner)=&mut app.panel {planner.replace(snapshot);} else {app.panel=Panel::Planner(Box::new(planner::Planner::new(snapshot)));}
                    },
                    Command::OpenScenarios=>if let Panel::Planner(planner)=&mut app.panel {
                        match crate::scenarios::list(&workspace) {
                            Ok(ids)=>planner.scenarios=Some(scenarios::Browser::new(ids)),
                            Err(e)=>planner.message=format!(msg!(fmt tui.saved_scenarios_unavailable), e = e),
                        }
                    },
                    Command::CloseScenarios=>if let Panel::Planner(planner)=&mut app.panel { planner.scenarios=None; },
                    Command::LoadScenario(id)=>if let Panel::Planner(planner)=&mut app.panel && let Some(panel)=&mut planner.scenarios {
                        match crate::scenarios::load(&workspace,&id) {
                            Ok(comparison)=>panel.load(comparison),
                            Err(e)=>panel.message=format!(msg!(fmt tui.scenario_unavailable), e = e),
                        }
                    },
                    Command::ReviewScenario{comparison,scenario}=>if let Panel::Planner(planner)=&mut app.panel && let Some(panel)=&mut planner.scenarios {
                        match crate::scenarios::review(&workspace,&comparison,&scenario) {
                            Ok(review)=>panel.review(review),
                            Err(e)=>panel.message=format!(msg!(fmt tui.review_unavailable), e = e),
                        }
                    },
                    Command::ApplyScenario{comparison,scenario,review}=>{
                        let result=crate::scenarios::apply(&workspace,&lock,&comparison,&scenario,&review);
                        if result.is_ok() { refresh::manual(&workspace,&mut app,false); }
                        if let Panel::Planner(planner)=&mut app.panel && let Some(panel)=&mut planner.scenarios {
                            panel.result(match result {
                                Ok(value)=>value["warning"].as_str().map(String::from).unwrap_or_else(|| format!(msg!(fmt tui.applied_reviewed_assignments),value["audit_path"].as_str().unwrap_or_default())),
                                Err(e)=>format!(msg!(fmt tui.scenario_could_not_be_applied), e = e),
                            });
                        }
                    },
                    Command::Delivery=>{
                        let snapshot=crate::delivery::Snapshot::load(&workspace);
                        if let Panel::Delivery(delivery)=&mut app.panel {delivery.replace(snapshot);} else {app.panel=Panel::Delivery(delivery::Delivery::new(snapshot));}
                    },
                    Command::Questions=>{
                        let snapshot=crate::clarification::Snapshot::load(&workspace);
                        if let Panel::Questions(q)=&mut app.panel {q.replace(snapshot);} else {app.panel=Panel::Questions(questions::Questions::new(snapshot));}
                    }
                    Command::Materials=>{
                        let catalog=crate::materials::Catalog::load(&workspace);
                        if let Panel::Materials(panel)=&mut app.panel {panel.replace(catalog);} else {app.panel=Panel::Materials(materials::Materials::new(catalog));}
                    },
                    Command::MaterialReview{id,hash}=>match crate::editing::Edit::material_review(&workspace,&id,&hash) {
                        Ok(edit)=>app.form=Some(form::Form::new(edit)),
                        Err(e)=>if let Panel::Materials(panel)=&mut app.panel {panel.message=format!(msg!(fmt tui.material_review_unavailable), e = e);},
                    },
                    Command::MaterialInspect(id)=>{
                        if let Panel::Materials(panel)=&mut app.panel {
                            if material_running {panel.message=msg!(tui.previous_check_is_finishing_r_retries).into();}
                            else {
                                material_running=true;material_ticket=material_ticket.wrapping_add(1);
                                let ticket=material_ticket;panel.start(ticket);
                                let workspace=workspace.clone();let sender=material_tx.clone();
                                tokio::spawn(async move {
                                    let result=tokio::task::spawn_blocking(move || crate::materials::inspect(&workspace,&id))
                                        .await.context(msg!(tui.material_inspection_worker_failed)).and_then(|r|r);
                                    let _=sender.send((ticket,result));
                                });
                            }
                        }
                    },
                    Command::MaterialOpen{id,note_hash,sha256}=>{
                        let result=crate::materials::open_original(&workspace,&id,&note_hash,&sha256).and_then(open_document);
                        if let Err(e)=result && let Panel::Materials(panel)=&mut app.panel {
                            panel.invalidate();panel.message=format!(msg!(fmt tui.original_not_opened), e = e);
                        }
                    },
                    Command::Inspect(request)=>{
                        if !matches!(app.panel, Panel::Inspector(_)) {
                            app.panel = Panel::Inspector(inspection::Inspector::new(request.clone()));
                        }
                        let Panel::Inspector(inspector) = &mut app.panel else { unreachable!() };
                        if inspection_running {
                            inspector.message=msg!(tui.previous_inspection_is_finishing_r_retries).into();
                        } else {
                            inspection_ticket=inspection_ticket.wrapping_add(1);
                            inspector.start(request.clone(),inspection_ticket);
                            inspection_running=true;
                            let workspace=workspace.clone();let sender=inspect_tx.clone();let ticket=inspection_ticket;
                            tokio::spawn(async move {
                                let result=tokio::task::spawn_blocking(move || crate::inspection::load(&workspace,&request))
                                    .await.context(msg!(tui.inspection_worker_failed)).and_then(|r|r);
                                let _=sender.send((ticket,result));
                            });
                        }
                    },
                    Command::Read(path)=>{refresh::manual(&workspace,&mut app,false);app.read_document(&path);},
                    Command::Schedule{path,hash,sprint}=>match crate::schedule::propose(&workspace,&path,&hash,sprint) {
                        Ok(edit)=>{
                            let reviewed=edit.preview(&workspace);
                            let mut form=form::Form::proposed(edit);
                            match reviewed {Ok(p)=>form.preview=Some(p),Err(e)=>form.message=format!("{e:#}")};
                            app.form=Some(form);
                        },
                        Err(e)=>if let Panel::Planner(planner)=&mut app.panel {planner.message=format!("{e:#}");},
                    },
                    Command::Edit(path)=>match crate::editing::Edit::load(&workspace,&path) {
                        Ok(edit)=>app.form=Some(form::Form::new(edit)),
                        Err(e)=>{
                            app.status=format!(msg!(fmt tui.edit_unavailable), e = e);
                            if let Panel::Planner(planner)=&mut app.panel {planner.message=app.status.clone();}
                            if let Panel::Delivery(delivery)=&mut app.panel {delivery.message=app.status.clone();}
                            if let Panel::Materials(panel)=&mut app.panel {panel.message=app.status.clone();}
                        },
                    },
                    Command::New(kind)=>match crate::editing::Edit::create(&workspace,&kind) {
                        Ok(edit)=>app.form=Some(form::Form::new(edit)),
                        Err(e)=>{
                            app.status=format!(msg!(fmt tui.create_unavailable), e = e);
                            if let Panel::Delivery(delivery)=&mut app.panel {delivery.message=app.status.clone();}
                        },
                    },
                    Command::ReviewEdit=>if let Some(form)=&mut app.form {
                        match form.edit.preview(&workspace) {
                            Ok(preview)=>{form.preview=Some(preview);form.message.clear();},
                            Err(e)=>form.message=format!("{e:#}"),
                        }
                    },
                    Command::SaveEdit=>{
                        let result=app.form.as_ref().and_then(|form|form.preview.as_ref().map(|p|form.edit.save(&workspace,p)));
                        match result {
                            Some(Ok(saved))=>{
                                app.form=None;
                                refresh::manual(&workspace,&mut app,false);
                                app.status=saved.warning.unwrap_or_else(||format!(msg!(fmt tui.saved_audit_pm_plan_refreshes_forecasts),saved.path,saved.audit_path.unwrap_or_default()));
                                if !app.visible().iter().any(|d|d.path==saved.path) {app.tab=0;app.filter.clear();}
                                app.selected=app.visible().iter().position(|d|d.path==saved.path).unwrap_or(0);
                                app.scroll=0;
                                if let Panel::Planner(planner)=&mut app.panel {planner.message=app.status.clone();}
                                if let Panel::Delivery(delivery)=&mut app.panel {delivery.select_path(&saved.path);delivery.message=app.status.clone();}
                                if let Panel::Materials(panel)=&mut app.panel {panel.message=format!(msg!(fmt tui.r_reloads_review_history),app.status);}
                            },
                            Some(Err(e))=>if let Some(form)=&mut app.form {form.preview=None;form.message=format!("{e:#}");},
                            None=>{},
                        }
                    },
                    Command::CloseEdit=>app.form=None,
                    Command::Approve(selection)=>{
                        match decide_tool(&workspace,&config_path,&mut app,&store,&selection,&tx,&done_tx) {
                            Ok(Some(token))=>{cancellation=token;app.start_operation();},
                            Ok(None)=>{},
                            Err(error)=>{
                                if let Ok(saved)=store.load::<Session>(&selection.session_id) {app.finish_session(saved);}
                                if let Some(choice)=error.downcast_ref::<TransferChoice>() {app.review_provider_transfer(choice.clone());}
                                else {app.notice(&format!(msg!(fmt tui.error),crate::diagnostics::format_error(&error)));}
                            },
                        }
                    },
                    Command::ManageChat=>{
                        if let Err(e)=chat_actions::menu(&workspace,&mut app){app.notice(&format!("{e:#}"));}
                    },
                    Command::ChatAction(action)=>{
                        let result=chat_actions::apply(&workspace,&store,&mut app,action).and_then(|action|match action{
                            Some(action)=>dispatch_inference(&workspace,Config::load(&config_path)?,&mut app,action,String::new(),&tx,&done_tx),
                            None=>Ok(None)
                        });
                        if let Some(token)=handle_submission(&mut app,"",result){cancellation=token;}
                    },
                    Command::OpenRound=>{
                        if let Err(e)=open_round(&workspace,&store,&mut app){app.notice(&format!("{e:#}"));}
                    },
                    Command::OpenRoundAnswers=>{
                        if let Err(e)=open_round_answers(&workspace,&mut app){app.notice(&format!("{e:#}"));}
                    },
                    Command::ConfirmRoundRecovery(review,action)=>{
                        if let Err(e)=confirm_round_recovery(&workspace,&store,&mut app,&review,action) {
                            app.notice(&format!(msg!(fmt tui.error_clarification_withdrawal_recovery), e = e));
                        }
                    },
                    Command::Questionnaire(action, path) => {
                        let result = questionnaire_command(&workspace, &mut app, &format!("{action} {path}"));
                        if let Some(form) = &mut app.answer_form {
                            form.visible = true;
                            match result {
                                Err(error) => form.message = format!("{error:#}"),
                                Ok(()) if action == "export" => form.message = format!("{} {path}", if form.chinese { msg!(zh_tw.tui.exported_to) } else { msg!(tui.exported_to) }),
                                Ok(()) => {}
                            }
                        }
                    }
                    Command::SendRound(replies)=>{
                        if let Some(form) = &mut app.answer_form { form.visible = false; }
                        match accept_round(&workspace, &store, &mut app, &replies) {
                            Ok(()) => {
                                let result = Config::load(&config_path).and_then(|config| dispatch_inference(&workspace,config,&mut app,Action::ResumeRound,String::new(),&tx,&done_tx));
                                match result {
                                    Ok(Some(token))=>{cancellation=token; app.start_operation();},
                                    Err(error) => {
                                        app.notice(msg!(tui.clarification_choices_saved_use_continue_to));
                                        if let Some(choice)=error.downcast_ref::<TransferChoice>() {app.review_provider_transfer(choice.clone());}
                                        else {app.notice(&format!("{error:#}"));}
                                    },
                                    Ok(None)=>{},
                                }
                            },
                            Err(error)=>app.notice(&format!(msg!(fmt tui.error_clarification_submission_stopped), error = error)),
                        }
                        refresh::manual(&workspace,&mut app,false);
                    },
                    Command::DecisionDraft(choice)=>{
                        let result=Config::load(&config_path).and_then(|config|{
                            anyhow::ensure!(!app.busy && app.session.is_some() && app.rewind_draft.is_none(),msg!(tui.resume_the_originating_chat));
                            let label=choice.command();
                            dispatch_inference(&workspace,config,&mut app,Action::SelectedDraft(choice),label,&tx,&done_tx)
                        });
                        if let Some(token)=handle_submission(&mut app,"",result){
                            cancellation=token;
                        }
                    },
                    Command::Submit(input)=>{
                        if let Some(token)=submit(&workspace,&config_path,&mut app,&store,input,&tx,&done_tx) {
                            cancellation=token;
                        }
                    },
                    Command::EditCheckpoint(index)=>{
                        if let Err(error) = edit_checkpoint(&workspace, &mut app, &store, index) {
                            app.rewind_error(format!(msg!(fmt tui.checkpoint_could_not_be_opened), crate::diagnostics::format_error(&error)));
                        }
                    },
                    Command::ResumeSession(id)=>{
                        if let Err(e)=resume_session(&workspace,&mut app,&store,&id) {
                            app.notice(&format!(msg!(fmt tui.error),crate::diagnostics::format_error(&e)));
                        }
                    },
                    Command::ReviewSessionDeletion(id)=>{
                        match crate::session_delete::Review::open(&workspace,&store,&id) {
                            Ok(review)=>app.confirm_session_deletion(review),
                            Err(error)=>app.notice(&format!(msg!(fmt tui.cannot_delete_session), error = error)),
                        }
                    },
                    Command::DeleteSession(review)=>{
                        match review.apply(&workspace,&store,&lock) {
                            Ok(count)=>app.session_deleted(&review.id, count),
                            Err(error)=>{
                                if app.session.as_ref().is_some_and(|session| session.id == review.id)
                                    && let Ok(saved) = store.load(&review.id)
                                {
                                    app.finish_session(saved);
                                }
                                app.notice(&format!(msg!(fmt tui.error_cannot_delete_session), error = error));
                            },
                        }
                        refresh::manual(&workspace,&mut app,false);
                    },
                    Command::ForceWithdrawSession(review)=>{
                        let result = app.session.as_ref().filter(|_| !app.busy).context(msg!(tui.open_the_originating_idle_chat)).and_then(|s| review.apply(&workspace,&store,&lock,&s.id));
                        match result {
                            Ok(session)=>{
                                app.finish_session(session);
                                app.answer_form = None;
                                app.notice(&format!(msg!(fmt tui.withdrew_questions_each_original_is_preserved), review.questions.len()));
                            }
                            Err(error)=>app.notice(&format!(msg!(fmt tui.batch_withdrawal_stopped), error = error)),
                        }
                        refresh::manual(&workspace,&mut app,false);
                        refresh_chat_questions(&workspace,&mut app);
                    },
                    Command::ForceWithdrawQuestion(review)=>{
                        if app.busy {
                            app.notice(msg!(tui.wait_for_the_active_chat_operation));
                        } else {
                            match review.apply(&workspace,&lock) {
                                Ok(())=>{
                                    refresh::manual(&workspace,&mut app,false);
                                    refresh_chat_questions(&workspace,&mut app);
                                    app.notice(&format!(msg!(fmt tui.withdrew_original_preserved_at), review.path, review.backup_path));
                                },
                                Err(error)=>app.notice(&format!(msg!(fmt tui.cannot_force_withdraw_the_question), error = error)),
                            }
                        }
                    },
                    Command::Steer { turn_id, input } => {
                        let result=app.active_turn.as_ref().context(msg!(tui.no_active_chat_turn)).and_then(|turn|
                            turn.submit(crate::steering::Input {
                                turn_id: turn_id.clone(),
                                text: input.strip_prefix("/steer").unwrap_or_default().trim_start().into(),
                            })
                        );
                        match result {
                            Ok(())=>{
                                app.user_message(&input);
                                app.queued_correction=Some((turn_id,input));
                                app.notice(msg!(tui.correction_queued_for_the_next_execution));
                            },
                            Err(error)=>{
                                app.input.insert(&input);
                                app.notice(&format!(msg!(fmt tui.error), error));
                            },
                        }
                    },
                }
            },
        }
    }
    Ok(())
}
fn open_document(path: PathBuf) -> Result<()> {
    let executable = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let status = std::process::Command::new(executable)
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?
        .wait()?;
    anyhow::ensure!(
        status.success(),
        format!(msg!(fmt tui.desktop_viewer_exited_with), status = status)
    );
    Ok(())
}
fn open_round(workspace: &Workspace, store: &Store, app: &mut App) -> Result<()> {
    let session = app.session.as_mut().context(msg!(tui.no_active_session))?;
    if session.pending_withdrawal.as_ref().is_some_and(|batch| {
        matches!(
            batch.kind,
            crate::clarification::withdrawal::Kind::DeleteSession
        )
    }) {
        session.require_withdrawal_recovery()?;
    }
    session.reconcile_round_answer(workspace, store)?;
    match session.recover_round_withdrawal(workspace, store) {
        Ok(Some(progress)) => app.notice(&format!(
            msg!(fmt tui.clarification_withdrawal_recovered),
            progress = progress
        )),
        Ok(None) => {}
        Err(error) => {
            let review = RoundRecoveryReview::open(workspace, store, &session.id)?;
            let can_answer = session.refresh_questions(workspace).is_ok()
                && session.round_questions().next().is_some();
            app.notice(&format!(
                msg!(fmt tui.error_clarification_withdrawal_needs_review),
                error = error
            ));
            app.review_round_recovery(review, can_answer);
            return Ok(());
        }
    }
    if app
        .session
        .as_ref()
        .is_some_and(|s| s.is_chat() && s.status != Status::WaitingClarification)
    {
        return chat_actions::menu(workspace, app);
    }
    open_round_answers(workspace, app)
}

fn open_round_answers(workspace: &Workspace, app: &mut App) -> Result<()> {
    let session = app.session.as_mut().context(msg!(tui.no_active_session))?;
    session.refresh_questions(workspace)?;
    app.progress.session(&session.status);
    if session.status != Status::WaitingClarification || session.round_questions().next().is_none()
    {
        app.answer_form = None;
        app.status = question_hint(session).unwrap_or_else(|| match session.status {
            Status::Ready => msg!(tui.no_round_awaiting_answers_use_continue).into(),
            _ => msg!(tui.no_current_questions_to_answer).into(),
        });
    } else {
        app.answer_form = Some(answer_form::AnswerForm::load(
            workspace,
            session,
            &mut app.answer_form,
        )?);
    }
    Ok(())
}

fn question_hint(session: &Session) -> Option<String> {
    if session.pending_withdrawal.as_ref().is_some_and(|batch| {
        matches!(
            batch.kind,
            crate::clarification::withdrawal::Kind::Round { .. }
        )
    }) || session.has_pending_round_answer()
    {
        return Some(msg!(tui.f12_reviews_interrupted_clarification_work).into());
    }
    if session.status != Status::WaitingClarification {
        return None;
    }
    let count = session.round_questions().count();
    if count > 0 {
        Some(format!(
            msg!(fmt tui.question_s_awaiting_an_answer_in),
            count = count
        ))
    } else if !session.blocked_questions.is_empty()
        || session
            .questions
            .iter()
            .any(crate::runtime::Question::is_pending)
    {
        Some(msg!(tui.questions_still_affect_this_work_use).into())
    } else {
        None
    }
}

fn refresh_chat_questions(workspace: &Workspace, app: &mut App) {
    let Some(session) = app
        .session
        .as_mut()
        .filter(|s| !app.busy && s.status == Status::WaitingClarification)
    else {
        return;
    };
    let previous = question_hint(session);
    let refreshed = session.refresh_questions(workspace).and_then(|()| {
        if session.round_questions().next().is_none() {
            app.answer_form = None;
        } else if let Some(form) = &mut app.answer_form {
            form.refresh(workspace, session)?;
        }
        Ok(())
    });
    if let Err(error) = refreshed {
        app.status = format!(
            msg!(fmt tui.could_not_verify_current_questions),
            error = error
        );
        if let Some(form) = &mut app.answer_form {
            form.set_refresh_error(&app.status);
        }
        return;
    }
    let hint = question_hint(session);
    if hint != previous || session.status == Status::Ready {
        app.progress.session(&session.status);
        app.status =
            hint.unwrap_or_else(|| msg!(tui.clarification_cleared_use_continue_to_resume).into());
    }
}

fn questionnaire_command(workspace: &Workspace, app: &mut App, input: &str) -> Result<()> {
    let (action, path) = input
        .split_once(' ')
        .map(|(action, path)| (action, path.trim()))
        .filter(|(action, path)| matches!(*action, "export" | "import") && !path.is_empty())
        .context(msg!(tui.use_questionnaire_export_path_or_questionnaire))?;
    anyhow::ensure!(!app.busy, msg!(tui.wait_until_finished));
    let session = app.session.as_ref().context(msg!(tui.no_active_session))?;
    anyhow::ensure!(
        session.status == Status::WaitingClarification
            && (session.is_chat() || session.pending.is_empty()),
        msg!(tui.no_clarification_round_is_waiting)
    );
    session.require_withdrawal_recovery()?;
    anyhow::ensure!(
        !session.has_pending_round_answer(),
        msg!(tui.press_f12_to_recover_the_interrupted)
    );
    let id = session.id.clone();
    let imported = if action == "import" {
        let file = questionnaire::read(workspace, path)?;
        anyhow::ensure!(
            file.session == id,
            msg!(tui.questionnaire_belongs_to_another_conversation_resume)
        );
        Some(file)
    } else {
        None
    };

    open_round_answers(workspace, app)?;
    let form = app
        .answer_form
        .as_mut()
        .context(msg!(tui.no_current_questions))?;
    // Failed imports and exports return to Chat so the outcome is visible there.
    form.visible = false;
    if let Some(file) = imported {
        form.import_questionnaire(file)?;
        form.visible = true;
    } else {
        let saved = questionnaire::export(workspace, path, &id, form.chinese, form.documents())?;
        let hint = if form.chinese {
            format!(msg!(fmt zh_tw.tui.export_success), saved.display())
        } else {
            format!(msg!(fmt tui.export_success), saved.display())
        };
        app.notice(&hint);
    }
    Ok(())
}

fn confirm_round_recovery(
    workspace: &Workspace,
    store: &Store,
    app: &mut App,
    review: &RoundRecoveryReview,
    action: RoundRecoveryAction,
) -> Result<()> {
    anyhow::ensure!(
        !app.busy
            && app
                .session
                .as_ref()
                .is_some_and(|s| s.id == review.session_id),
        msg!(tui.the_reviewed_conversation_is_no_longer)
    );
    let saved = review.apply(workspace, store, action)?;
    let next = if saved.status == Status::Ready {
        msg!(tui.use_continue_to_resume)
    } else {
        msg!(tui.press_f12_to_review_remaining_questions)
    };
    let outcome = match action {
        RoundRecoveryAction::Finish => msg!(tui.clarification_withdrawal_recovery_finished),
        RoundRecoveryAction::Discard => msg!(tui.remaining_withdrawal_operations_discarded),
    };
    let question_error = saved.error.clone();
    app.finish_session(saved);
    app.notice(&match question_error {
        Some(error) => format!("{outcome} {next}\n{error}"),
        None => format!("{outcome} {next}"),
    });
    Ok(())
}

fn accept_round(
    workspace: &Workspace,
    store: &Store,
    app: &mut App,
    replies: &[crate::runtime::RoundReply],
) -> Result<()> {
    let session = app.session.as_mut().context(msg!(tui.no_active_session))?;
    let chinese = questionnaire::uses_chinese(workspace, session.response_language.as_deref())?;
    if session.is_chat() {
        let id = app
            .answer_form
            .as_ref()
            .and_then(|f| f.interaction_id.as_deref())
            .context("Missing input request")?;
        let saved: Session = store.load(&session.id)?;
        saved.verify_interaction(id, crate::runtime::InteractionKind::RequestInput)?;
        session.verify_interaction(id, crate::runtime::InteractionKind::RequestInput)?;
    }
    session.submit_round(workspace, store, replies)?;
    let summary = replies
        .iter()
        .filter_map(|reply| {
            let question = session.questions.iter().find(|q| q.path == reply.path)?;
            let response = if reply.withdraw {
                if chinese {
                    msg!(zh_tw.tui.withdrawn)
                } else {
                    msg!(tui.withdrawn)
                }
            } else {
                reply.answer.as_deref().unwrap_or(if chinese {
                    msg!(zh_tw.tui.pending)
                } else {
                    msg!(tui.pending)
                })
            };
            Some(format!("{}\n{response}", question.question))
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let saved = replies
        .iter()
        .filter(|reply| reply.answer.is_some() && !reply.withdraw)
        .count();
    let deferred = replies
        .iter()
        .filter(|reply| reply.answer.is_none() && !reply.withdraw)
        .count();
    let open = session.questions.iter().filter(|q| q.is_pending()).count();
    let summary = if chinese {
        format!(
            msg!(fmt zh_tw.tui.round_saved),
            saved = saved,
            deferred = deferred,
            open = open,
            summary = summary
        )
    } else {
        format!(
            msg!(fmt tui.round_saved),
            saved = saved,
            deferred = deferred,
            open = open,
            summary = summary
        )
    };
    let session = session.clone();
    app.finish_session(session);
    app.provider_event(Event::InputAccepted {
        text: Some(summary),
        images: vec![],
    });
    Ok(())
}
fn show_continuation(workspace: &Workspace, app: &mut App) {
    let Some(session) = &app.session else { return };
    let status = app.status.clone();
    let mut hint = None;
    let handoff = session.handoff_summary(workspace);
    let summary = match session.continuation_and_receipts(workspace) {
        Ok((result, receipts)) => {
            if let Some(warning) = session.receipt_warning(workspace, &receipts) {
                hint = Some(warning);
            } else if receipts.iter().any(|r| r.has_pending_draft()) {
                hint = Some(if session.clarification_zh(workspace) {
                    msg!(zh_tw.tui.decision_draft_actions)
                } else {
                    msg!(tui.decision_draft_actions)
                });
            }
            result.and_then(|r| r.summary())
        }
        Err(_) => Some(msg!(tui.could_not_verify_draft_saves_for).into()),
    };
    if let Some(summary) = summary {
        for line in summary.lines() {
            app.notice(line);
        }
    }
    if let Some(check) = handoff {
        app.notice(&check);
    }
    if let Some(hint) = hint {
        app.notice(hint);
    }
    app.status = status;
}

fn finish_chat_outcome(
    workspace: &Workspace,
    store: &Store,
    app: &mut App,
    mut session: Session,
    stop_requested: bool,
) {
    // Esc may arrive after the worker saved a pending decision and before the UI receives it.
    let error = if stop_requested
        && matches!(
            session.status,
            Status::WaitingApproval | Status::WaitingDraftReview
        ) {
        session
            .pending
            .first()
            .cloned()
            .and_then(|call| crate::approval::deny(workspace, store, &mut session, &call).err())
    } else {
        None
    };
    let new_questions = session.status == Status::WaitingClarification
        && app
            .session
            .as_ref()
            .is_none_or(|old| old.questions.len() < session.questions.len());
    app.finish_session(session);
    if new_questions
        && app.mode == view::Mode::Chat
        && matches!(app.panel, Panel::Workspace)
        && app.form.is_none()
        && let Err(e) = open_round(workspace, store, app)
    {
        app.notice(&format!(msg!(fmt tui.answer_form_unavailable), e = e));
    }
    chat_actions::restore(app);
    show_continuation(workspace, app);
    if let Some(error) = error {
        app.notice(&format!(
            msg!(fmt tui.error),
            crate::diagnostics::format_error(&error)
        ));
    }
}
fn decide_tool(
    workspace: &Workspace,
    config_path: &std::path::Path,
    app: &mut App,
    store: &Store,
    selection: &approval_prompt::Selection,
    tx: &mpsc::UnboundedSender<Event>,
    done: &mpsc::UnboundedSender<Outcome>,
) -> Result<Option<CancellationToken>> {
    anyhow::ensure!(!app.busy, msg!(tui.wait_for_the_current_operation_to));
    anyhow::ensure!(
        app.session
            .as_ref()
            .is_some_and(|s| s.id == selection.session_id),
        msg!(tui.approval_belongs_to_a_different_conversation)
    );
    let mut session: Session = store.load(&selection.session_id)?;
    session.inspect_interruption(store)?;
    if session.is_chat() || selection.interaction_id.is_some() {
        session.verify_interaction(
            selection
                .interaction_id
                .as_deref()
                .context("Missing confirmation")?,
            crate::runtime::InteractionKind::RequestConfirmation,
        )?;
    }
    anyhow::ensure!(
        matches!(
            session.status,
            Status::WaitingApproval | Status::WaitingDraftReview
        ) && session.pending.first() == Some(&selection.call)
            && session.draft_preview.as_ref().map(|preview| &preview.id)
                == selection.preview_id.as_ref(),
        msg!(tui.pending_tool_changed_review_the_current)
    );
    if selection.decision == crate::approval::Decision::Deny {
        let result = crate::approval::deny(workspace, store, &mut session, &selection.call);
        app.finish_session(session);
        result?;
        app.notice(if selection.preview_id.is_some() {
            msg!(chat_cli.draft_preview_discarded_agent_response_stopped)
        } else {
            msg!(chat_cli.tool_use_denied_agent_response_stopped)
        });
        return Ok(None);
    }
    let config = Config::load(config_path)?;
    confirm_destination(app, &config, &mut session, false)?;
    let workspace = workspace.clone();
    let expected = selection.call.clone();
    let decision = selection.decision;
    let preview_id = selection.preview_id.clone();
    let tx = tx.clone();
    let done = done.clone();
    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    let turn = crate::steering::Turn::default();
    app.active_turn = Some(turn.clone());
    tokio::spawn(async move {
        let result = async {
            let runtime = Runtime::open_chat(workspace, config).await?;
            anyhow::ensure!(
                !signal.is_cancelled(),
                msg!(tui.cancelled_before_recording_the_tool_approval)
            );
            let approved = if let Some(preview_id) = preview_id {
                anyhow::ensure!(
                    decision == crate::approval::Decision::Once,
                    msg!(tui.confirm_this_draft_once_after_reviewing)
                );
                runtime.confirm_draft(&mut session, &preview_id)?;
                None
            } else {
                runtime.decide_approval(&mut session, &expected, decision)?
            };
            if session.status == Status::WaitingApproval {
                if let Some(error) = &session.error {
                    let _ = tx.send(Event::Notice(error.clone()));
                }
                return Ok(());
            }
            runtime
                .run_with_turn(&mut session, approved, &tx, &signal, &turn)
                .await
        }
        .await;
        let _ = done.send(match result {
            Ok(()) => Outcome::Session(Box::new(session)),
            Err(error) => Outcome::Error(crate::diagnostics::format_error(&error)),
        });
    });
    Ok(Some(cancel))
}

fn submit(
    workspace: &Workspace,
    config_path: &std::path::Path,
    app: &mut App,
    store: &Store,
    input: String,
    tx: &mpsc::UnboundedSender<Event>,
    done: &mpsc::UnboundedSender<Outcome>,
) -> Option<CancellationToken> {
    let result = dispatch(workspace, config_path, app, store, input.clone(), tx, done);
    handle_submission(app, &input, result)
}

fn handle_submission(
    app: &mut App,
    input: &str,
    result: Result<Option<CancellationToken>>,
) -> Option<CancellationToken> {
    match result {
        Ok(Some(token)) => {
            app.start_operation();
            app.messages.boundary();
            Some(token)
        }
        Ok(None) => None,
        Err(error) => {
            app.input.insert(input);
            if let Some(choice) = error.downcast_ref::<TransferChoice>() {
                app.review_provider_transfer(choice.clone());
            } else {
                app.notice(&format!(
                    msg!(fmt tui.error),
                    crate::diagnostics::format_error(&error)
                ));
            }
            None
        }
    }
}

fn dispatch(
    workspace: &Workspace,
    config_path: &std::path::Path,
    app: &mut App,
    store: &Store,
    input: String,
    tx: &mpsc::UnboundedSender<Event>,
    done: &mpsc::UnboundedSender<Outcome>,
) -> Result<Option<CancellationToken>> {
    if app.rewind_draft.is_some() {
        return dispatch_inference(
            workspace,
            Config::load(config_path)?,
            app,
            Action::Message(input.clone()),
            input,
            tx,
            done,
        );
    }
    use completion::Known;
    let input = if input.starts_with('/') {
        input.trim_end().to_owned()
    } else {
        input
    };
    if completion::legacy_control(&input) && app.session.as_ref().is_none_or(Session::is_chat) {
        bail!("Unavailable in ordinary Chat. Use F12 for questions, F7 for actions or /help.")
    }
    let known = completion::known(&input);
    if let Some((spec, "")) = known
        && !spec.optional
    {
        bail!(format!(msg!(fmt tui.use), spec.usage()));
    }
    let argument = |kind| known.filter(|(s, _)| s.kind == kind).map(|(_, arg)| arg);
    let reconcile = argument(Known::Reconcile);
    if input == "/steer" || input.starts_with("/steer ") {
        bail!(msg!(tui.use_steer_text_while_a_chat));
    }
    let reconcile = reconcile.map(str::to_owned);
    // Local commands remain visible immediately. Inference inputs wait for acceptance.
    if input.starts_with('/')
        && !matches!(
            input.as_str(),
            "/rewind" | "/continue" | "/continue-independent" | "/approve"
        )
        && !input.starts_with("/decision-draft ")
        && !input.starts_with("/answer ")
        && reconcile.is_none()
    {
        app.user_message(&input);
    }
    if input == "/exclude-question" || input.starts_with("/exclude-question ") {
        anyhow::ensure!(!app.busy, msg!(tui.wait_for_chat));
        let id = input
            .strip_prefix("/exclude-question ")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context(msg!(tui.use_exclude_question_question_id))?;
        let session = app
            .session
            .as_mut()
            .context(msg!(tui.resume_the_originating_chat))?;
        session.exclude_question(workspace, store, id)?;
        app.notice(msg!(tui.outside_current_scope_use_continue_independent));
        return Ok(None);
    }
    if input == "/decision-draft" {
        anyhow::ensure!(!app.busy, msg!(tui.wait_for_chat));
        let session = app
            .session
            .as_ref()
            .context(msg!(tui.resume_the_originating_chat))?;
        app.draft_menu(
            session.draft_options(workspace)?,
            session.clarification_zh(workspace),
        );
        return Ok(None);
    }
    if input == "/finish-grilling" || input.starts_with("/finish-grilling ") {
        anyhow::ensure!(!app.busy, msg!(tui.wait_for_chat));
        let session = app
            .session
            .as_mut()
            .context(msg!(tui.resume_the_originating_session))?;
        let result = session.finish_grilling(
            workspace,
            store,
            input.strip_prefix("/finish-grilling ").map(str::trim),
        )?;
        app.notice(&result);
        if input.starts_with("/finish-grilling ") {
            show_continuation(workspace, app);
        }
        return Ok(None);
    }
    if input == "/cancel-answer" {
        app.answer_correction = None;
        app.notice(msg!(tui.answer_correction_cancelled));
        return Ok(None);
    }
    if input == "/confirm-answer" || input.starts_with("/confirm-answer ") {
        anyhow::ensure!(!app.busy, msg!(tui.wait_for_chat));
        let review = app
            .answer_correction
            .as_ref()
            .context(msg!(tui.preview_the_correction_again_with_answer))?;
        let session = app
            .session
            .as_mut()
            .context(msg!(tui.resume_the_originating_session))?;
        let token = match input.strip_prefix("/confirm-answer ") {
            Some(token) => token.trim().to_owned(),
            None => review.token()?,
        };
        review.apply(workspace, session, store, &token)?;
        app.answer_correction = None;
        app.notice(msg!(tui.corrected_the_selected_answer_the_question));
        refresh::manual(workspace, app, false);
        return Ok(None);
    }
    if let Some((id, text)) = input
        .strip_prefix("/answer ")
        .and_then(|s| s.split_once(char::is_whitespace))
        && let Some(session) = &app.session
    {
        let records = crate::records::Records::load(workspace)?;
        if let Some(d) = records
            .active
            .iter()
            .find(|d| d.path == id || d.id.as_deref() == Some(id))
            && session.answer_option(&records, d) == Some(true)
        {
            anyhow::ensure!(
                !app.busy && app.attachments.is_empty(),
                msg!(tui.preview_a_text_correction_after_the)
            );
            let review = crate::clarification::correction::Review::open(
                workspace,
                session,
                &d.path,
                text.trim(),
            )?;
            let impacted = if review.impacted.is_empty() {
                msg!(tui.none_recorded).into()
            } else {
                review
                    .impacted
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            app.notice(&format!(
                msg!(fmt tui.correct_answer_for_previous_proposed_drafts),
                d.path, review.previous, review.replacement, impacted
            ));
            app.answer_correction = Some(review);
            return Ok(None);
        }
    }
    if input == "/work-scope" {
        let scope = crate::clarification::work_scope(workspace)?;
        if let Some(form) = app.answer_form.as_mut().filter(|f| f.visible) {
            form.work_scope = Some(scope);
        } else {
            app.notice(&scope.0);
            if scope.1 {
                app.notice(msg!(tui.use_continue_independent_to_continue_only));
            }
        }
        return Ok(None);
    }
    if let Some(arguments) = input.strip_prefix("/questionnaire")
        && (arguments.is_empty() || arguments.starts_with(' '))
    {
        let arguments = arguments.trim_start();
        questionnaire_command(workspace, app, arguments)?;
        return Ok(None);
    }
    if let Some(path) = input.strip_prefix("/force-withdraw-question")
        && (path.is_empty() || path.starts_with(char::is_whitespace))
    {
        anyhow::ensure!(!app.busy, msg!(tui.wait_until_finished));
        let path = path.trim();
        if path == "--all" {
            let id = &app
                .session
                .as_ref()
                .context(msg!(tui.resume_a_saved_chat_to_review))?
                .id;
            let review =
                crate::clarification::force_withdrawal::SessionReview::open(workspace, store, id)?;
            app.confirm_force_withdraw_session(review);
            return Ok(None);
        }
        anyhow::ensure!(
            !path.is_empty(),
            msg!(tui.use_force_withdraw_question_path_or)
        );
        let review = crate::clarification::force_withdrawal::Review::open(workspace, path)?;
        app.confirm_force_withdrawal(review);
        return Ok(None);
    }
    if input == "/recover-questions" {
        anyhow::ensure!(!app.busy, msg!(tui.wait_until_finished));
        let id = &app
            .session
            .as_ref()
            .context(msg!(tui.resume_the_saved_chat_first))?
            .id;
        let mut session: Session = store.load(id)?;
        crate::runtime::recover_questions(workspace, store, &mut session, tx)?;
        let message = session
            .error
            .clone()
            .unwrap_or_else(|| msg!(tui.question_round_recovered_open_f12_to).into());
        app.finish_session(session);
        app.notice(&message);
        return Ok(None);
    }
    if input == "/discard-pending" {
        anyhow::ensure!(!app.busy, msg!(tui.wait_until_finished));
        let id = &app.session.as_ref().context(msg!(tui.no_saved_session))?.id;
        let session = crate::approval::discard_idle_session(workspace, store, id)?;
        let message = if session.status == Status::NeedsReconciliation {
            msg!(tui.record_the_interrupted_tool_s_actual)
        } else {
            msg!(tui.pending_tools_cleared_use_continue_to)
        };
        app.finish_session(session);
        app.notice(message);
        return Ok(None);
    }
    if let Some(observed) = reconcile.as_deref()
        && let Some(current) = &app.session
        && current.discard_after_reconcile.is_some()
    {
        anyhow::ensure!(!app.busy, msg!(tui.wait_until_finished));
        let mut session: Session = store.load(&current.id)?;
        crate::approval::reconcile_before_discard(workspace, store, &mut session, observed)?;
        app.finish_session(session);
        app.user_message(&input);
        app.notice(msg!(tui.outcome_recorded_and_pending_tools_discarded));
        return Ok(None);
    }
    if matches!(input.as_str(), "/approve" | "/deny") {
        let session = app
            .session
            .as_ref()
            .context(msg!(tui.no_session_awaiting_approval))?;
        let id = session.id.clone();
        let call = session
            .pending
            .first()
            .context(msg!(chat_cli.no_call_awaiting_approval))?
            .clone();
        let decision = if input == "/approve" {
            crate::approval::Decision::Once
        } else {
            crate::approval::Decision::Deny
        };
        let selection = approval_prompt::Selection {
            interaction_id: None,
            session_id: id,
            call,
            decision,
            preview_id: None,
        };
        let result = decide_tool(workspace, config_path, app, store, &selection, tx, done)?;
        if input == "/approve" {
            app.user_message(&input);
        }
        return Ok(result);
    }
    if input == "/skills" {
        app.skills_menu(Catalog::discover(workspace)?);
        return Ok(None);
    }
    if input == "/skills clear" {
        if app.session.is_none() {
            let mut config = Config::load(config_path)?;
            if let Some(language) = &app.response_language {
                config.response_language = language.clone();
            }
            app.session = Some(Session::chat(&config)?);
        }
        if let Some(s) = &mut app.session {
            anyhow::ensure!(
                s.pending.is_empty(),
                msg!(chat_cli.cannot_change_skills_while_a_tool)
            );
            s.select_skills(workspace, &[])?;
            store.save(&s.id, s)?;
        }
        app.status = msg!(tui.task_selection_cleared_the_stage_supplies).into();
        return Ok(None);
    }
    if input == "/language" || input.starts_with("/language ") {
        if let Some(tag) = input.strip_prefix("/language ") {
            anyhow::ensure!(
                app.session.is_none(),
                msg!(tui.use_new_before_selecting_a_response)
            );
            let tag = tag.trim();
            let language = if tag == "auto" {
                None
            } else {
                crate::config::validate_response_language(tag)?;
                Some(tag.to_string())
            };
            app.response_language = Some(language);
        }
        let language = match &app.session {
            Some(session) => session.response_language.clone(),
            None => match &app.response_language {
                Some(language) => language.clone(),
                None => Config::read(config_path)?.response_language,
            },
        };
        app.append(&format!(
            msg!(fmt tui.response_language_for_new_sessions_use),
            language
                .as_deref()
                .unwrap_or(msg!(tui.auto_user_preference))
        ));
        return Ok(None);
    }
    if input == "/status" {
        app.append(&app.status_details());
        return Ok(None);
    }
    if input == "/budget" {
        let config = Config::read(config_path)?;
        app.append(
            &crate::budget::Report::new(&config.interactive_limits(), app.session.as_ref())
                .markdown(),
        );
        return Ok(None);
    }
    if input == "/goal" {
        if let Some(session) = &app.session
            && let Some(task) = session.task_status(workspace)?
        {
            app.append(&task.summary());
        }
        let goal = app
            .session
            .as_ref()
            .and_then(|session| session.goal.as_ref());
        app.append(
            &goal
                .map(|goal| goal.report(workspace).markdown())
                .unwrap_or_else(|| msg!(cli.no_saved_task_goal).into()),
        );
        return Ok(None);
    }
    if let Some(spec) = input.strip_prefix("/goal set ") {
        let (target, objective) = spec
            .split_once('|')
            .context(msg!(tui.use_goal_set_path_validate_objective))?;
        let target = target.trim();
        let (target, require_validation) = match target.strip_suffix(" --validate") {
            Some(path) => (path.trim_end(), true),
            None => (target, false),
        };
        let mut session = app
            .session
            .clone()
            .context("Create an explicit Goal using the goal CLI")?;
        crate::goals::set(
            workspace,
            &mut session,
            crate::goals::Criteria {
                objective: objective.trim().into(),
                drafts: vec![target.into()],
                require_validation,
            },
        )?;
        store.save(&session.id, &session)?;
        app.session = Some(session);
        app.notice(msg!(tui.task_goal_saved_use_goal_to));
        return Ok(None);
    }
    if input == "/goal clear" {
        let mut session = app
            .session
            .clone()
            .context(msg!(tui.no_saved_session_to_clear_a))?;
        crate::goals::clear(&mut session)?;
        store.save(&session.id, &session)?;
        app.session = Some(session);
        app.notice(msg!(tui.task_goal_cleared));
        return Ok(None);
    }
    if input == "/help" {
        app.append(&format!("\n{}\n", view::help()));
        return Ok(None);
    }
    if let Some(query) = input.strip_prefix("/search ") {
        app.set_filter(query.trim())?;
        return Ok(None);
    }
    if input == "/search" {
        app.filter.clear();
        return Ok(None);
    }
    if matches!(input.as_str(), "/session" | "/sessions") {
        app.list_sessions(&store.sessions()?);
        return Ok(None);
    }
    if argument(Known::Resume) == Some("") {
        app.sessions_menu(store.sessions()?);
        return Ok(None);
    }
    if let Some(id) = input.strip_prefix("/delete-session")
        && (id.is_empty() || id.starts_with(char::is_whitespace))
    {
        anyhow::ensure!(!app.busy, msg!(tui.wait_until_finished));
        let id = id.trim();
        anyhow::ensure!(!id.is_empty(), msg!(tui.use_delete_session_id));
        app.confirm_session_deletion(crate::session_delete::Review::open(workspace, store, id)?);
        return Ok(None);
    }
    if input == "/rewind" {
        app.open_rewind()?;
        return Ok(None);
    }
    if input == "/new" {
        app.answer_correction = None;
        app.session = None;
        app.usage = None;
        app.reset_chat();
        app.append(msg!(tui.new_session_describe_the_project_work));
        app.status = msg!(tui.new_session_previous_sessions_remain_saved).into();
        return Ok(None);
    }
    if let Some(id) = argument(Known::Resume) {
        resume_session(workspace, app, store, id.trim())?;
        return Ok(None);
    }
    if input == "/probe" || input.starts_with("/probe ") {
        let args = input
            .strip_prefix("/probe")
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>();
        let (last, profile) = match args.as_slice() {
            [] => (false, None),
            ["last"] => (true, None),
            ["last", name] => (true, Some(*name)),
            [name] => (false, Some(*name)),
            _ => bail!(msg!(tui.use_probe_profile_or_probe_last)),
        };
        let config = Config::read(config_path)?;
        if last {
            app.notice(&crate::probe::last(workspace, &config, profile)?.markdown());
            return Ok(None);
        }
        // Isolated diagnostics cannot enter Runtime, append conversation history,
        // change the session's usage/model or initialize configured MCP servers.
        let profile = profile.map(String::from);
        let workspace = workspace.clone();
        let config_path = config_path.to_owned();
        let tx = tx.clone();
        let done = done.clone();
        let cancel = CancellationToken::new();
        let signal = cancel.clone();
        tokio::spawn(async move {
            let result = async {
                let report = crate::probe::run(&config, profile.as_deref(), &tx, &signal).await?;
                let path = crate::probe::save(&workspace, &report)?;
                Ok::<_, anyhow::Error>(crate::probe::current(&config_path, report, path))
            }
            .await;
            let _ = done.send(match result {
                Ok(observation) => Outcome::Probe(observation),
                Err(e) => Outcome::Error(crate::diagnostics::format_error(&e)),
            });
        });
        return Ok(Some(cancel));
    }
    let config = Config::load(config_path);
    if let Some(command) = input.strip_prefix("/pm ") {
        let parts = file_argument::pm_args(command)?;
        let command = parts.first().context(msg!(tui.missing_pm_command))?.clone();
        let args = parts[1..].to_vec();
        let workspace = workspace.clone();
        let done = done.clone();
        let cancel = CancellationToken::new();
        let signal = cancel.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let call = Call {
                execution_id: None,
                id: format!("local-pm-{}", uuid::Uuid::new_v4()),
                name: "pm".into(),
                arguments: serde_json::json!({"command": command, "args": args}).to_string(),
            };
            let _ = tx.send(Event::Tool {
                call: call.clone(),
                state: crate::execution::ToolState::Running,
                result: None,
            });
            let operation = tools::run_pm(&workspace, &command, &args);
            tokio::pin!(operation);
            let result = tokio::select! {
                result = &mut operation => result,
                _ = signal.cancelled() => {
                    let _ = tx.send(Event::Notice(msg!(tui.stop_requested_waiting_for_the_native).into()));
                    operation.await
                }
            };
            let _ = done.send(match result {
                Ok(v) => Outcome::Pm {
                    call,
                    result: v.to_string(),
                },
                Err(e) => {
                    let error = crate::diagnostics::format_error(&e);
                    let _ = tx.send(Event::Tool {
                        call,
                        state: crate::execution::ToolState::Failed,
                        result: Some(serde_json::json!({"error": error}).to_string()),
                    });
                    Outcome::Error(error)
                }
            });
        });
        return Ok(Some(cancel));
    }
    let submitted_text = input.clone();
    let action = match input.as_str() {
        "/continue" => Action::Continue,
        _ if input.starts_with("/decision-draft ") => {
            anyhow::ensure!(!app.busy, msg!(tui.wait_for_chat));
            app.session
                .as_ref()
                .context(msg!(tui.resume_the_originating_session))?;
            let mut fields = input.splitn(4, ' ');
            fields.next();
            let (Some(action), Some(id), Some(path)) =
                (fields.next(), fields.next(), fields.next())
            else {
                bail!(msg!(tui.use_decision_draft_create_revise_revise))
            };
            Action::DecisionDraft(action.into(), id.into(), path.into())
        }
        "/continue-independent" => Action::Independent,
        _ => {
            if let Some(answer) = input.strip_prefix("/answer ") {
                let (id, text) = answer
                    .split_once(char::is_whitespace)
                    .unwrap_or((answer, ""));
                anyhow::ensure!(
                    !id.is_empty() && (!text.trim().is_empty() || !app.attachments.is_empty()),
                    msg!(tui.use_answer_question_id_text_or)
                );
                Action::Answer(id.into(), text.trim().into())
            } else if let Some(result) = reconcile {
                Action::Reconcile(result)
            } else if input.starts_with('/') {
                bail!(msg!(tui.unknown_command_use_help))
            } else {
                Action::Message(input)
            }
        }
    };
    dispatch_inference(workspace, config?, app, action, submitted_text, tx, done)
}

fn dispatch_inference(
    workspace: &Workspace,
    mut config: Config,
    app: &mut App,
    action: Action,
    submitted_text: String,
    tx: &mpsc::UnboundedSender<Event>,
    done: &mpsc::UnboundedSender<Outcome>,
) -> Result<Option<CancellationToken>> {
    if let Some(language) = &app.response_language {
        config.response_language = language.clone();
    }
    app.model = config.active()?.model.clone();
    let has_input = matches!(action, Action::Message(_) | Action::Answer(_, _));
    let images = if has_input {
        app.attachments.clone()
    } else {
        vec![]
    };
    let branching = app.rewind_draft.is_some();
    let mut session = if let Some(origin) = &app.rewind_draft {
        let parent = app
            .session
            .as_ref()
            .filter(|session| session.id == origin.session_id)
            .context(msg!(tui.the_original_conversation_is_no_longer))?;
        parent.fork_at(origin.history_index, &config)?
    } else {
        app.session
            .clone()
            .map(Ok)
            .unwrap_or_else(|| Session::chat(&config))?
    };
    session.require_withdrawal_recovery()?;
    if let Action::Message(input) = &action {
        let mut requested = crate::skills::requested(input)?;
        if branching {
            requested.extend(app.rewind_skills.iter().cloned());
        }
        Catalog::discover(workspace)?.resolve(&requested)?;
        if branching && !app.rewind_skills.is_empty() {
            session.select_skills(workspace, &app.rewind_skills)?;
        }
    }
    confirm_destination(app, &config, &mut session, branching)?;
    if !has_input && !matches!(action, Action::ResumeRound) {
        app.user_message(&submitted_text);
    }
    if !branching {
        app.session = Some(session.clone());
    }
    let workspace = workspace.clone();
    let tx = tx.clone();
    let done = done.clone();
    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    let turn = crate::steering::Turn::default();
    app.active_turn = Some(turn.clone());
    tokio::spawn(async move {
        let mut input_accepted = false;
        let result = async {
            let runtime = Runtime::open_chat(workspace, config).await?;
            match action {
                Action::Message(input) => {
                    runtime.chat_instruction(&mut session, &input, &images)?
                }
                Action::SelectedDraft(choice) => runtime.select_decision(&mut session, *choice)?,
                Action::DecisionDraft(action, id, path) => {
                    runtime.decision_draft(&mut session, &action, &id, &path)?
                }
                Action::Independent => runtime.continue_independent(&mut session)?,
                Action::Answer(id, text) => {
                    runtime.answer_with_images(&mut session, &id, &text, &images)?
                }
                Action::Continue | Action::ResumeRound => session.request_continue(),
                Action::Reconcile(result) => runtime.reconcile(&mut session, &result)?,
            }
            input_accepted = true;
            if branching {
                let _ = tx.send(Event::SessionForked(Box::new(session.clone())));
            }
            if has_input {
                let _ = tx.send(Event::InputAccepted {
                    text: (!branching).then(|| submitted_text.clone()),
                    images: images
                        .iter()
                        .map(|image| (image.id.clone(), image.label()))
                        .collect(),
                });
            }
            if session.is_chat() && session.status == Status::WaitingClarification {
                return Ok(());
            }
            runtime
                .run_with_turn(&mut session, None, &tx, &signal, &turn)
                .await
        }
        .await;
        let _ = done.send(match result {
            Ok(()) => Outcome::Session(Box::new(session)),
            Err(e) if !input_accepted && has_input => Outcome::RejectedInput {
                text: submitted_text,
                error: crate::diagnostics::format_error(&e),
            },
            Err(e) => Outcome::Error(crate::diagnostics::format_error(&e)),
        });
    });
    Ok(Some(cancel))
}

fn edit_checkpoint(
    workspace: &Workspace,
    app: &mut App,
    store: &Store,
    index: usize,
) -> Result<()> {
    let parent = app.session.as_ref().context(msg!(tui.no_saved_session))?;
    let saved: Session = store.load(&parent.id)?;
    saved.check_rewind()?;
    let item = saved
        .history
        .get(index)
        .filter(|item| parent.history.get(index) == Some(item))
        .context(msg!(tui.the_saved_checkpoint_has_changed))?;
    let prompt = saved
        .rewind_prompt(index)
        .context(msg!(tui.no_submitted_message_at_this_checkpoint))?;
    let images = chat_images::restore(workspace, item)?;
    let legacy_skills = saved.legacy_rewind_skills(index);
    let legacy_checkpoint = legacy_skills.is_some();
    let (available, unavailable) = match legacy_skills {
        Some(skills) if !skills.is_empty() => {
            let catalog = Catalog::discover(workspace)?;
            skills
                .into_iter()
                .partition::<Vec<_>, _>(|name| catalog.resolve(std::slice::from_ref(name)).is_ok())
        }
        _ => (vec![], vec![]),
    };
    app.edit_checkpoint(
        crate::runtime::RewindOrigin {
            session_id: saved.id.clone(),
            history_index: index,
        },
        prompt,
        images,
    );
    if legacy_checkpoint {
        let message = if unavailable.is_empty() {
            msg!(tui.this_older_checkpoint_has_no_saved).into()
        } else {
            format!(
                msg!(fmt tui.unavailable_checkpoint_skills),
                unavailable.join(", ")
            )
        };
        app.notice(&message);
        if !available.is_empty() {
            app.review_rewind_skills(available);
        }
    }
    Ok(())
}

fn resume_session(workspace: &Workspace, app: &mut App, store: &Store, id: &str) -> Result<()> {
    anyhow::ensure!(!app.busy, msg!(tui.wait_until_finished));
    let mut session: Session = store
        .load(id)
        .with_context(|| format!(msg!(fmt tui.could_not_load_session), id = id))?;
    session.inspect_interruption(store)?;
    let question_error = session.refresh_questions(workspace).err();
    app.status = if let Some(error) = question_error {
        format!(
            msg!(fmt tui.loaded_could_not_verify_current_questions),
            session.status,
            error = error
        )
    } else if let Some(hint) = question_hint(&session) {
        hint
    } else if session.status == Status::WaitingDraftReview {
        msg!(tui.loaded_the_pending_prd_draft_preview).into()
    } else {
        format!(msg!(fmt tui.loaded), session.status)
    };
    app.stage = session.stage.clone();
    app.usage = session.usage.clone();
    app.answer_correction = None;
    app.resume_chat(&session);
    let hint = app.status.clone();
    if !session.is_chat() {
        for notice in session.clarification_notices(workspace) {
            app.notice(&notice);
        }
    }
    app.status = hint;
    let restore = session.is_chat() && session.status == Status::WaitingClarification;
    app.session = Some(session);
    if restore {
        open_round(workspace, store, app)?;
    }
    chat_actions::restore(app);
    show_continuation(workspace, app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Document;

    pub(super) fn questionnaire_fixture() -> (tempfile::TempDir, Workspace, Store, App) {
        use crate::{
            clarification,
            session_contract::{config, fixture},
            workspace::{atomic_write, note},
        };

        let (dir, workspace) = fixture();
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let config = config(
            "http://127.0.0.1:9".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let mut session = Session::new(&config, "workflow").unwrap();
        session.status = Status::WaitingClarification;
        for (id, prompt) in [
            ("Q-OWNER", "Who owns the rollout?"),
            ("Q-DATE", "When is the rollout?"),
            ("Q-REGION", "Which region launches first?"),
        ] {
            let path = format!("07_Decisions/{id}.md");
            let metadata = clarification::ask_metadata(
                &workspace,
                &serde_json::json!({ "question": prompt }),
                id,
                &session.id,
            )
            .unwrap();
            let text = note(
                metadata,
                &format!("# {prompt}\n\nThe brief leaves this open."),
            )
            .unwrap();
            atomic_write(&workspace.path(&path).unwrap(), text.as_bytes()).unwrap();
            session.clarification_round.push(path.clone());
            session.questions.push(crate::runtime::Question {
                path,
                question: prompt.into(),
                answer: None,
                resolved: false,
                withdrawn: false,
            });
        }
        store.save(&session.id, &session).unwrap();
        let mut app = App::new(vec![]);
        app.session = Some(session);
        (dir, workspace, store, app)
    }

    fn questionnaire_key(app: &mut App, key: char) -> Command {
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent, KeyModifiers};

        app.event(TerminalEvent::Key(KeyEvent::new(
            KeyCode::Char(key),
            KeyModifiers::CONTROL,
        )))
    }

    #[test]
    fn answer_completion_filters_foreign_and_closed_records_and_never_submits_selection() {
        use crate::workspace::{atomic_write, note};
        use crossterm::event::{Event as E, KeyCode, KeyEvent, KeyModifiers};
        let (_dir, w, _, mut app) = questionnaire_fixture();
        app.mode = view::Mode::Chat;
        app.focus = view::Focus::Composer;
        for (id, field, value) in [
            ("Q-DATE", "session_id", "elsewhere"),
            ("Q-REGION", "workflow_status", "resolved"),
        ] {
            let path = format!("07_Decisions/{id}.md");
            let doc = crate::records::read(&w, &path).unwrap();
            let mut meta = doc.metadata;
            meta[field] = serde_json::json!(value);
            atomic_write(
                &w.path(&path).unwrap(),
                note(meta, &doc.body).unwrap().as_bytes(),
            )
            .unwrap();
        }
        let key = |code| E::Key(KeyEvent::new(code, KeyModifiers::NONE));
        for query in ["Q-DATE", "region", "owns"] {
            app.input.clear();
            app.event(E::Paste(format!("/answer {query}")));
            app.refresh_answer_choices(&w);
            assert_eq!(app.event(key(KeyCode::Tab)), Command::None);
            assert_eq!(
                app.input.text,
                if query == "owns" {
                    "/answer Q-OWNER ".into()
                } else {
                    format!("/answer {query}")
                }
            );
        }
        let path = "07_Decisions/Q-OWNER.md";
        assert!(crate::records::read(&w, path).unwrap().metadata["answer_path"].is_null());
        app.input.clear();
        app.event(E::Paste("/answer".into()));
        app.refresh_answer_choices(&w);
        assert_eq!(app.event(key(KeyCode::Esc)), Command::None);
        assert_eq!(app.input.text, "/answer");
    }

    #[test]
    fn correction_reviews_only_pinned_drafts_and_keeps_the_previous_answer_historical() {
        use crate::{
            clarification, records,
            workspace::{atomic_write, hash, note},
        };
        use serde_json::json;
        let (_dir, w, store, mut app) = questionnaire_fixture();
        let s = app.session.as_mut().unwrap();
        let a = s.questions[0].path.clone();
        let b = s.questions[1].path.clone();
        let first = clarification::capture_answer(
            &w,
            &records::read(&w, &a).unwrap(),
            &s.id,
            "Deposit is 20",
        )
        .unwrap();
        clarification::capture_answer(
            &w,
            &records::read(&w, &b).unwrap(),
            &s.id,
            "Booking opens Monday",
        )
        .unwrap();
        let before_b = w.read(&b).unwrap();
        let draft = "04_Requirements/REQ-DEPOSIT.md";
        let text=note(json!({"id":"REQ-DEPOSIT","type":"requirement","title":"Deposit","doc_status":"draft","sources":[{"resource":first,"sha256":hash(b"Deposit is 20")}]}),"# Deposit").unwrap();
        atomic_write(&w.path(draft).unwrap(), text.as_bytes()).unwrap();
        let open = |session: &Session| {
            clarification::correction::Review::open(&w, session, &a, "Deposit is 30").unwrap()
        };
        let preview = open(s);
        assert_eq!(preview.impacted.keys().collect::<Vec<_>>(), vec![draft]);
        drop(preview);
        assert_eq!(
            clarification::answer(&w, &records::read(&w, &a).unwrap()).unwrap(),
            "Deposit is 20"
        );
        let stale = open(s);
        atomic_write(
            &w.path(draft).unwrap(),
            format!("{text}\nRevised").as_bytes(),
        )
        .unwrap();
        assert!(stale.apply(&w, s, &store, &stale.token().unwrap()).is_err());
        let preview = open(s);
        let token = preview.token().unwrap();
        preview.apply(&w, s, &store, &token).unwrap();
        assert!(preview.apply(&w, s, &store, &token).is_err());
        assert_eq!(
            records::read(&w, &a).unwrap().metadata["answer_path"],
            first
        );
        s.stage_decision(&w, &a, "Deposit is 30").unwrap();
        let preview = s.finish_grilling(&w, &store, None).unwrap();
        s.finish_grilling(&w, &store, preview.split_whitespace().last())
            .unwrap();
        let current = records::read(&w, &a).unwrap();
        assert_eq!(current.metadata["previous_answers"][0]["path"], first);
        assert_eq!(w.read(&first).unwrap(), "Deposit is 20");
        assert_eq!(current.metadata["workflow_status"], "resolved");
        assert_eq!(
            clarification::answer(&w, &current).unwrap(),
            "Deposit is 30"
        );
        assert_eq!(w.read(&b).unwrap(), before_b);
        assert_eq!(w.read(draft).unwrap(), format!("{text}\nRevised"));
        let old = json!({"path": "04_Requirements/DRAFT.md","content":note(json!({"id":"DRAFT","title":"Draft","type":"prd","language":"en","doc_status":"draft"}),"# Booking").unwrap(),"citations":[{"path":first,"sha256":hash(b"Deposit is 20")}]});
        assert!(
            crate::grounding::Packet::prepare(&w, &old)
                .unwrap_err()
                .to_string()
                .contains("Superseded answer")
        );
        let mut restored: Session = store.load(&s.id).unwrap();
        restored.refresh_questions(&w).unwrap();
        assert!(restored.questions[0].resolved);
        assert!(restored.questions[0].answer.is_none());
        resume_session(&w, &mut app, &store, &restored.id).unwrap();
        let text = app
            .messages
            .render(240)
            .0
            .lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("Published, no further confirmation needed"),
            "{text}"
        );
        assert!(text.contains("Unresolved"));
        assert_eq!(app.session.as_ref().unwrap().history, restored.history);
    }

    #[test]
    fn work_scope_can_be_dismissed_and_reopens_with_current_blockers() {
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent};
        let (_dir, workspace, _, mut app) = questionnaire_fixture();
        open_round_answers(&workspace, &mut app).unwrap();
        let key = |code| TerminalEvent::Key(KeyEvent::from(code));
        assert_eq!(
            app.event(key(KeyCode::F(7))),
            Command::Submit("/work-scope".into())
        );
        let project = crate::clarification::work_scope(&workspace).unwrap();
        assert!(!project.1);
        app.answer_form.as_mut().unwrap().work_scope = Some(project);
        assert_eq!(app.event(key(KeyCode::Enter)), Command::None);
        app.event(key(KeyCode::Esc));
        assert!(app.answer_form.as_ref().unwrap().visible);
        for q in &app.session.as_ref().unwrap().questions {
            let d = crate::records::read(&workspace, &q.path).unwrap();
            let mut meta = d.metadata;
            meta["blocking_scope"] = serde_json::json!("records");
            meta["affected_paths"] = serde_json::json!(["04_Requirements/REQ-LARGE.md"]);
            std::fs::write(
                workspace.path(&q.path).unwrap(),
                crate::workspace::note(meta, &d.body).unwrap(),
            )
            .unwrap();
        }
        let scoped = crate::clarification::work_scope(&workspace).unwrap();
        assert!(scoped.1 && scoped.0.contains("REQ-LARGE.md"));
        app.answer_form.as_mut().unwrap().work_scope = Some(scoped);
        assert_eq!(
            app.event(key(KeyCode::Enter)),
            Command::Submit("/continue-independent".into())
        );
    }

    #[test]
    fn questionnaire_file_shortcuts_accept_a_path_and_cancel_to_the_draft() {
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent, KeyModifiers};
        let (_dir, workspace, _store, mut app) = questionnaire_fixture();
        open_round_answers(&workspace, &mut app).unwrap();
        let key = |code| TerminalEvent::Key(KeyEvent::new(code, KeyModifiers::NONE));
        for (number, action) in [(5, "export"), (6, "import")] {
            app.event(key(KeyCode::F(number)));
            app.event(TerminalEvent::Paste("exports/test round.md".into()));
            assert_eq!(
                app.event(key(KeyCode::Enter)),
                Command::Questionnaire(action, "exports/test round.md".into())
            );
        }
        app.event(key(KeyCode::F(5)));
        app.event(key(KeyCode::Esc));
        assert!(app.answer_form.as_ref().unwrap().visible);
    }

    #[test]
    fn questionnaire_commands_stage_answers_and_submit_a_partial_round() {
        use crate::{clarification, records};

        let (_dir, workspace, store, mut app) = questionnaire_fixture();
        crate::governance::settings(&workspace, Some("zh-TW")).unwrap();
        assert!(app.session.as_ref().unwrap().response_language.is_none());
        let (tx, mut events) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        let config = workspace.root.join("no-provider-config.toml");
        let path = "rollout questions.md";
        let mut command = |input: &str| {
            dispatch(
                &workspace,
                &config,
                &mut app,
                &store,
                input.into(),
                &tx,
                &done,
            )
            .map(|token| assert!(token.is_none()))
        };
        command(&format!("/questionnaire export {path}")).unwrap();
        let absolute = workspace.path(path).unwrap();
        let form = std::fs::read_to_string(&absolute).unwrap();
        assert!(command(&format!("/questionnaire export {path}")).is_err());
        assert_eq!(std::fs::read_to_string(&absolute).unwrap(), form);
        assert!(form.contains("未回答的題目請留白"));
        let answer = "平台團隊\n\n- [Rollout brief](https://example.invalid/brief)";
        let filled = form.replacen("### Answer\n", &format!("### Answer\n\n{answer}\n"), 1);
        std::fs::write(&absolute, filled.replace('\n', "\r\n")).unwrap();
        command(&format!("/questionnaire import {path}")).unwrap();
        assert!(events.try_recv().is_err() && outcomes.try_recv().is_err());

        assert!(app.answer_form.as_ref().unwrap().chinese);
        let question_path = "07_Decisions/Q-OWNER.md";
        let record = records::read(&workspace, question_path).unwrap();
        assert!(record.metadata["answer_path"].is_null());
        let Command::SendRound(replies) = questionnaire_key(&mut app, 's') else {
            panic!("Imported answers should be ready for review and submission");
        };
        assert_eq!(replies[0].answer.as_deref(), Some(answer));
        assert!(
            replies[1..]
                .iter()
                .all(|r| r.answer.is_none() && !r.withdraw)
        );
        accept_round(&workspace, &store, &mut app, &replies).unwrap();
        assert!(transcript_text(&app).contains("已儲存 1 筆回答 · 暫緩 2 題"));
        let session: Session = store.load(&app.session.as_ref().unwrap().id).unwrap();
        assert_eq!(session.status, Status::Ready);
        let record = records::read(&workspace, question_path).unwrap();
        assert!(clarification::answer(&workspace, &record).is_err());
        assert!(
            session
                .history
                .iter()
                .any(|v| v["content"].as_str().is_some_and(|s| s.contains(answer)))
        );
        assert!(
            session
                .questions
                .iter()
                .all(crate::runtime::Question::is_pending)
        );
    }

    #[test]
    fn questionnaire_export_defaults_to_the_vault_language_and_respects_chat_overrides() {
        let (_dir, workspace, _store, mut app) = questionnaire_fixture();
        crate::governance::settings(&workspace, Some("zh-TW")).unwrap();
        assert!(app.session.as_ref().unwrap().response_language.is_none());
        for (name, language, title) in [
            ("auto", None, "# 釐清問卷"),
            ("english", Some("en"), "# Clarification questionnaire"),
            ("unsupported", Some("fr"), "# Clarification questionnaire"),
        ] {
            app.session.as_mut().unwrap().response_language = language.map(str::to_owned);
            let path = format!("exports/{name}.md");
            questionnaire_command(&workspace, &mut app, &format!("export {path}")).unwrap();
            let markdown = std::fs::read_to_string(workspace.path(&path).unwrap()).unwrap();
            assert!(markdown.contains(title), "{name}");
            assert_eq!(app.answer_form.as_ref().unwrap().chinese, name == "auto");
            questionnaire_command(&workspace, &mut app, &format!("import {path}")).unwrap();
        }
    }

    #[test]
    fn questionnaire_reviews_only_edited_and_stale_questions() {
        let (_dir, workspace, _store, mut app) = questionnaire_fixture();
        let path = "exports/rollout.md";
        questionnaire_command(&workspace, &mut app, &format!("export {path}")).unwrap();
        let absolute = workspace.path(path).unwrap();
        let blank = std::fs::read_to_string(&absolute).unwrap();
        let mut count = 0;
        let filled = blank
            .split_inclusive('\n')
            .fold(String::new(), |mut text, line| {
                text.push_str(line);
                if line == "### Answer\n" {
                    count += 1;
                    text.push_str(&format!("Answer {count}\n"));
                }
                text
            });
        let filled = filled.replace("Who owns the rollout?", "Who owns first-week support?");
        let changed_path = workspace.path("07_Decisions/Q-DATE.md").unwrap();
        let mut changed = std::fs::read_to_string(&changed_path).unwrap();
        changed.push_str("\nThe schedule now depends on the holiday calendar.\n");
        std::fs::write(&changed_path, changed).unwrap();

        let session = &app.session.as_ref().unwrap().id;
        std::fs::write(
            &absolute,
            filled.replacen(session, "another-conversation", 1),
        )
        .unwrap();
        assert!(
            questionnaire_command(&workspace, &mut app, &format!("import {path}"))
                .unwrap_err()
                .to_string()
                .contains("another conversation")
        );
        std::fs::write(&absolute, filled).unwrap();
        questionnaire_command(&workspace, &mut app, &format!("import {path}")).unwrap();
        let check_counts = |app: &mut App, expected: &str| {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 26)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let screen = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(screen.contains(expected), "{expected}");
        };
        app.event(crossterm::event::Event::Key(
            crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Tab),
        ));
        check_counts(&mut app, "2 to review · 1 staged · 0 blank/deferred");
        assert_eq!(questionnaire_key(&mut app, 's'), Command::None);
        questionnaire_key(&mut app, 'y');
        check_counts(&mut app, "1 to review · 2 staged · 0 blank/deferred");
        assert_eq!(questionnaire_key(&mut app, 's'), Command::None);
        questionnaire_key(&mut app, 'd');
        check_counts(&mut app, "0 to review · 2 staged · 1 blank/deferred");
        let Command::SendRound(replies) = questionnaire_key(&mut app, 's') else {
            panic!("Unchanged answers should remain staged after reviewing the other questions");
        };
        assert_eq!(replies[0].answer.as_deref(), Some("Answer 1"));
        assert_eq!(replies[1].answer, None);
        assert_eq!(replies[2].answer.as_deref(), Some("Answer 3"));
    }

    #[test]
    fn questionnaire_requires_a_choice_before_replacing_a_staged_withdrawal() {
        let (_dir, workspace, _store, mut app) = questionnaire_fixture();
        let path = "exports/rollout.md";
        questionnaire_command(&workspace, &mut app, &format!("export {path}")).unwrap();
        let absolute = workspace.path(path).unwrap();
        let filled = std::fs::read_to_string(&absolute).unwrap().replacen(
            "### Answer\n",
            "### Answer\nPlatform team\n",
            1,
        );
        std::fs::write(absolute, filled).unwrap();

        open_round_answers(&workspace, &mut app).unwrap();
        questionnaire_key(&mut app, 'u');
        questionnaire_command(&workspace, &mut app, &format!("import {path}")).unwrap();
        assert_eq!(questionnaire_key(&mut app, 's'), Command::None);
        questionnaire_key(&mut app, 'k');
        let Command::SendRound(replies) = questionnaire_key(&mut app, 's') else {
            panic!("Keeping the current choice should allow submission");
        };
        assert!(replies[0].withdraw);
        assert_eq!(replies[0].answer, None);

        let question = workspace.path("07_Decisions/Q-OWNER.md").unwrap();
        let body = std::fs::read_to_string(&question).unwrap();
        std::fs::write(
            &question,
            format!("{body}\nConfirm ownership for the pilot.\n"),
        )
        .unwrap();
        questionnaire_command(&workspace, &mut app, &format!("import {path}")).unwrap();
        assert_eq!(questionnaire_key(&mut app, 's'), Command::None);
        questionnaire_key(&mut app, 'y');
        let Command::SendRound(replies) = questionnaire_key(&mut app, 's') else {
            panic!("Accepting the imported answer should allow submission");
        };
        assert!(!replies[0].withdraw);
        assert_eq!(replies[0].answer.as_deref(), Some("Platform team"));
    }

    #[test]
    fn questionnaire_reviews_blank_answers_for_revised_questions_before_deferring() {
        use crate::{records, workspace::note};
        use serde_json::json;

        let (_dir, workspace, store, mut app) = questionnaire_fixture();
        let path = "exports/rollout.md";
        questionnaire_command(&workspace, &mut app, &format!("export {path}")).unwrap();
        let absolute = workspace.path(path).unwrap();
        let filled = std::fs::read_to_string(&absolute).unwrap().replacen(
            "### Answer\n",
            "### Answer\nPlatform team\n",
            1,
        );
        std::fs::write(absolute, filled).unwrap();

        let date = records::read(&workspace, "07_Decisions/Q-DATE.md").unwrap();
        let mut metadata = date.metadata;
        metadata["blocking_scope"] = json!("records");
        metadata["affected_paths"] = json!(["04_Requirements/ROLLOUT.md"]);
        std::fs::write(
            workspace.path(&date.path).unwrap(),
            note(metadata, &date.body).unwrap(),
        )
        .unwrap();

        questionnaire_command(&workspace, &mut app, &format!("import {path}")).unwrap();
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let screen = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(screen.contains("The question or context differs from the current record."));
        assert!(screen.contains("The questionnaire leaves this answer blank."));
        assert!(!screen.contains("Ctrl+Y"));
        assert_eq!(questionnaire_key(&mut app, 's'), Command::None);
        questionnaire_key(&mut app, 'y');
        assert_eq!(questionnaire_key(&mut app, 's'), Command::None);
        questionnaire_key(&mut app, 'd');
        let Command::SendRound(replies) = questionnaire_key(&mut app, 's') else {
            panic!("Only the revised question should require an explicit deferral");
        };
        assert_eq!(replies[0].answer.as_deref(), Some("Platform team"));
        assert!(
            replies[1..]
                .iter()
                .all(|r| r.answer.is_none() && !r.withdraw)
        );
        accept_round(&workspace, &store, &mut app, &replies).unwrap();
        let date = records::read(&workspace, &date.path).unwrap();
        assert_eq!(date.metadata["workflow_status"], "open");
        assert!(date.metadata["answer_path"].is_null());
    }

    fn interrupted_final_withdrawal() -> (tempfile::TempDir, Workspace, String, String) {
        use crate::{
            clarification::{
                self,
                withdrawal::{Batch, Kind},
            },
            records,
            session_contract::{config, fixture},
            workspace::{atomic_write, note},
        };
        let (dir, w) = fixture();
        let cfg = config(
            "http://127.0.0.1:9".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let mut session = Session::new(&cfg, "workflow").unwrap();
        let path = "07_Decisions/Q-UNFINISHED.md".to_owned();
        let question = "Who approves this release?";
        let metadata = clarification::ask_metadata(
            &w,
            &serde_json::json!({"question":question}),
            "Q-UNFINISHED",
            &session.id,
        )
        .unwrap();
        let text = note(metadata, "# Question").unwrap();
        atomic_write(&w.path(&path).unwrap(), text.as_bytes()).unwrap();
        session.questions.push(crate::runtime::Question {
            path: path.clone(),
            question: question.into(),
            answer: None,
            resolved: false,
            withdrawn: false,
        });
        session.clarification_round.push(path.clone());
        session.status = Status::WaitingClarification;
        let batch = Batch::reviewed(
            &w,
            &session.id,
            Kind::Round { deferred: vec![] },
            [records::read(&w, &path).unwrap()],
            None,
        )
        .unwrap();
        session.pending_withdrawal = Some(batch.clone());
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        store.save(&session.id, &session).unwrap();
        // Simulate the process stopping after the last note write and before finalizing the session.
        batch.apply(&w, &session.id).unwrap();
        (dir, w, session.id, path)
    }

    #[test]
    fn f12_finishes_an_edited_withdrawal_after_restart_without_rewriting_it() {
        use crate::workspace::{atomic_write, note, parse_note};
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent};

        let (_dir, w, id, path) = interrupted_final_withdrawal();
        let file = w.path(&path).unwrap();
        let published = w.read(&path).unwrap();
        let (mut unrelated, body) = parse_note(&published).unwrap();
        unrelated["withdrawal_operation_id"] = serde_json::json!(uuid::Uuid::new_v4().to_string());
        atomic_write(&file, note(unrelated, &body).unwrap().as_bytes()).unwrap();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        assert!(
            !RoundRecoveryReview::open(&w, &store, &id)
                .unwrap()
                .can_finish()
        );

        let edited = format!("{published}\nHuman annotation added in Obsidian.\n");
        atomic_write(&file, edited.as_bytes()).unwrap();
        let mut app = App::new(vec![]);
        let press = |app: &mut App, code| app.event(TerminalEvent::Key(KeyEvent::from(code)));
        press(&mut app, KeyCode::F(2));
        resume_session(&w, &mut app, &store, &id).unwrap();
        assert_eq!(press(&mut app, KeyCode::F(12)), Command::OpenRound);
        open_round(&w, &store, &mut app).unwrap();
        assert!(app.answer_form.is_none());
        app.replace_documents(Vec::<Document>::new());
        press(&mut app, KeyCode::Down);
        let Command::ConfirmRoundRecovery(review, RoundRecoveryAction::Finish) =
            press(&mut app, KeyCode::Enter)
        else {
            panic!("F12 should offer to finish recovery with an empty answer form");
        };

        let changed_again = format!("{edited}\nOne more edit after the confirmation opened.\n");
        atomic_write(&file, changed_again.as_bytes()).unwrap();
        assert!(
            confirm_round_recovery(&w, &store, &mut app, &review, RoundRecoveryAction::Finish)
                .is_err()
        );
        assert!(
            store
                .load::<Session>(&id)
                .unwrap()
                .pending_withdrawal
                .is_some()
        );
        assert_eq!(w.read(&path).unwrap(), changed_again);

        open_round(&w, &store, &mut app).unwrap();
        press(&mut app, KeyCode::Down);
        let Command::ConfirmRoundRecovery(review, RoundRecoveryAction::Finish) =
            press(&mut app, KeyCode::Enter)
        else {
            panic!("Expected a new recovery review after the edit");
        };
        confirm_round_recovery(&w, &store, &mut app, &review, RoundRecoveryAction::Finish).unwrap();
        let saved: Session = store.load(&id).unwrap();
        assert!(saved.pending_withdrawal.is_none() && saved.questions[0].withdrawn);
        assert_eq!(saved.status, Status::Ready);
        assert!(saved.require_withdrawal_recovery().is_ok());
        assert_eq!(w.read(&path).unwrap(), changed_again);
        assert!(app.output.contains("Use /continue to resume."));
    }

    #[test]
    fn monitored_same_path_question_edits_require_review_and_keep_other_drafts() {
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent};

        let (_dir, workspace, store, mut app) = questionnaire_fixture();
        app.replace_documents(crate::retrieval::refresh(&workspace, false).unwrap().0);
        let mut monitor = refresh::Monitor::new(&workspace, &app.docs);
        open_round(&workspace, &store, &mut app).unwrap();
        app.event(TerminalEvent::Paste("Operations team".into()));
        app.event(TerminalEvent::Key(KeyEvent::from(KeyCode::Tab)));
        assert_eq!(questionnaire_key(&mut app, 'u'), Command::None);
        app.event(TerminalEvent::Key(KeyEvent::from(KeyCode::Tab)));
        app.event(TerminalEvent::Paste("APAC first".into()));

        let paths = app.session.as_ref().unwrap().clarification_round.clone();
        let owner = crate::records::read(&workspace, &paths[0]).unwrap();
        let mut date = crate::records::read(&workspace, &paths[1]).unwrap();
        date.metadata["blocking_scope"] = serde_json::json!("records");
        date.metadata["affected_paths"] = serde_json::json!(["04_Requirements/PRD/PRD-ROLLOUT.md"]);
        for (doc, body) in [
            (&owner, "# Who owns the pilot?"),
            (&date, date.body.as_str()),
        ] {
            let updated = crate::workspace::note(doc.metadata.clone(), body).unwrap();
            crate::workspace::atomic_write(&workspace.path(&doc.path).unwrap(), updated.as_bytes())
                .unwrap();
        }
        let request = monitor.request(refresh::View::of(&app), false).unwrap();
        assert!(monitor.finish(&request, refresh::scan(&workspace, &request), &mut app));
        refresh_chat_questions(&workspace, &mut app);
        let form = app.answer_form.as_ref().unwrap();
        assert!(form.visible);
        assert!(
            form.documents()
                .next()
                .unwrap()
                .body
                .contains("Who owns the pilot?")
        );

        let screen = |app: &mut App| {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        assert!(screen(&mut app).contains("2 updated"));
        assert_eq!(questionnaire_key(&mut app, 's'), Command::None);
        let owner_screen = screen(&mut app);
        assert!(owner_screen.contains("2 to review · 1 staged"));
        assert!(owner_screen.contains("Question updated"));
        assert!(owner_screen.contains("Who owns the pilot?"));
        assert!(owner_screen.contains("Operations team"));
        assert_eq!(questionnaire_key(&mut app, 'k'), Command::None);

        assert_eq!(questionnaire_key(&mut app, 's'), Command::None);
        let date_screen = screen(&mut app);
        assert!(date_screen.contains("1 to review · 2 staged"));
        assert!(date_screen.contains("Question updated"));
        assert!(date_screen.contains("Scope · records"));
        assert!(date_screen.contains("04_Requirements/PRD/PRD-ROLLOUT.md"));
        assert!(date_screen.contains("Withdraw on submit"));
        assert_eq!(questionnaire_key(&mut app, 'k'), Command::None);

        let saved_question = workspace.read(&paths[0]).unwrap();
        crate::workspace::atomic_write(&workspace.path(&paths[0]).unwrap(), b"Invalid note")
            .unwrap();
        refresh_chat_questions(&workspace, &mut app);
        assert!(screen(&mut app).contains("Refresh unavailable"));
        assert_eq!(questionnaire_key(&mut app, 's'), Command::None);
        crate::workspace::atomic_write(
            &workspace.path(&paths[0]).unwrap(),
            saved_question.as_bytes(),
        )
        .unwrap();
        refresh_chat_questions(&workspace, &mut app);
        let Command::SendRound(replies) = questionnaire_key(&mut app, 's') else {
            panic!("A confirmed round should be ready to submit");
        };
        assert_eq!(replies[0].answer.as_deref(), Some("Operations team"));
        assert!(replies[1].withdraw);
        assert_eq!(replies[2].answer.as_deref(), Some("APAC first"));
        assert_eq!(
            replies[0].hash,
            crate::records::read(&workspace, &paths[0]).unwrap().hash
        );
        assert_eq!(
            replies[1].hash,
            crate::records::read(&workspace, &paths[1]).unwrap().hash
        );
        accept_round(&workspace, &store, &mut app, &replies).unwrap();
    }

    #[test]
    fn resumed_and_active_chat_clear_question_hint_after_the_vault_records_resolution() {
        let (_dir, workspace, store, mut app) = questionnaire_fixture();
        let session = app.session.as_mut().unwrap();
        session.questions.truncate(2);
        session.clarification_round.truncate(2);
        let id = session.id.clone();
        let paths = session.clarification_round.clone();
        store.save(&id, session).unwrap();

        resume_session(&workspace, &mut app, &store, &id).unwrap();
        assert!(app.status.contains("F12 opens the form"));
        open_round(&workspace, &store, &mut app).unwrap();
        assert!(app.answer_form.is_some());

        for (i, path) in paths.iter().enumerate() {
            let question = crate::records::read(&workspace, path).unwrap();
            crate::clarification::capture_answer(&workspace, &question, &id, "Verified answer")
                .unwrap();
            crate::clarification::resolve(
                &workspace,
                path,
                &id,
                "The missing information was supplied.",
            )
            .unwrap();
            refresh_chat_questions(&workspace, &mut app);
            if i == 0 {
                let form = app.answer_form.as_ref().unwrap();
                assert!(form.visible);
                assert_eq!(
                    form.documents().map(|doc| &doc.path).collect::<Vec<_>>(),
                    [&paths[1]]
                );
                assert!(app.status.contains("1 question(s)"));
            }
        }
        assert_eq!(app.session.as_ref().unwrap().status, Status::Ready);
        assert!(app.answer_form.is_none());
        assert!(app.status.contains("Clarification cleared"));
        assert!(app.progress.line(90, true).contains("Ready"));

        resume_session(&workspace, &mut app, &store, &id).unwrap();
        assert!(!app.status.contains("F12"));
        assert!(!app.output.contains("open question(s)"));
        open_round(&workspace, &store, &mut app).unwrap();
        assert!(app.answer_form.is_none());
        assert!(app.status.contains("/continue"));
    }

    #[test]
    fn f12_can_discard_an_interrupted_withdrawal_without_clearing_open_question_blocks() {
        use crate::{
            clarification,
            workspace::{atomic_write, note, parse_note},
        };
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent};

        for missing in [false, true] {
            let (_dir, w, id, path) = interrupted_final_withdrawal();
            let file = w.path(&path).unwrap();
            let (mut metadata, body) = parse_note(&w.read(&path).unwrap()).unwrap();
            metadata["workflow_status"] = serde_json::json!("open");
            let reopened = note(metadata, &body).unwrap();
            if missing {
                std::fs::remove_file(&file).unwrap();
            } else {
                atomic_write(&file, reopened.as_bytes()).unwrap();
            }
            let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
            let mut app = App::new(vec![]);
            let press = |app: &mut App, code| app.event(TerminalEvent::Key(KeyEvent::from(code)));
            press(&mut app, KeyCode::F(2));
            resume_session(&w, &mut app, &store, &id).unwrap();
            open_round(&w, &store, &mut app).unwrap();
            if !missing {
                press(&mut app, KeyCode::Down);
                press(&mut app, KeyCode::Down);
                assert_eq!(press(&mut app, KeyCode::Enter), Command::OpenRoundAnswers);
                open_round_answers(&w, &mut app).unwrap();
                assert!(app.answer_form.as_ref().unwrap().visible);
                assert!(
                    store
                        .load::<Session>(&id)
                        .unwrap()
                        .pending_withdrawal
                        .is_some()
                );
                press(&mut app, KeyCode::Esc);
                open_round(&w, &store, &mut app).unwrap();
            }
            press(&mut app, KeyCode::Down);
            let Command::ConfirmRoundRecovery(review, RoundRecoveryAction::Discard) =
                press(&mut app, KeyCode::Enter)
            else {
                panic!("An unverified withdrawal should offer discard instead of completion");
            };
            confirm_round_recovery(&w, &store, &mut app, &review, RoundRecoveryAction::Discard)
                .unwrap();
            let saved: Session = store.load(&id).unwrap();
            assert!(saved.pending_withdrawal.is_none());
            assert_eq!(saved.status, Status::WaitingClarification);
            if missing {
                assert!(!file.exists());
                assert!(saved.error.unwrap().contains("Review the question records"));
            } else {
                assert_eq!(w.read(&path).unwrap(), reopened);
                assert_eq!(
                    clarification::blockers(&w, "04_Requirements/PRD.md", None, &[]).unwrap()[0]
                        .path,
                    path
                );
                open_round(&w, &store, &mut app).unwrap();
                assert!(app.answer_form.as_ref().unwrap().visible);
            }
        }
    }

    #[test]
    fn force_withdraw_session_previews_exact_set_and_refuses_stale_or_replayed_confirmation() {
        use crate::clarification::force_withdrawal::SessionReview;
        use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent};

        let (_dir, w, store, mut app) = questionnaire_fixture();
        let lock = WorkspaceLock::acquire(&w).unwrap();
        let id = app.session.as_ref().unwrap().id.clone();
        let write_field = |path: &str, field: &str, value: &str| {
            let mut doc = crate::records::read(&w, path).unwrap();
            doc.metadata[field] = serde_json::json!(value);
            crate::clarification::write_version(
                &w,
                &doc,
                &crate::workspace::note(doc.metadata.clone(), &doc.body).unwrap(),
            )
            .unwrap();
        };
        let a = "07_Decisions/Q-OWNER.md";
        let b = "07_Decisions/Q-DATE.md";
        let c = "07_Decisions/Q-REGION.md";
        write_field(c, "session_id", "another-chat");
        let foreign = w.read(c).unwrap();
        let before = w.read(a).unwrap();
        let press = |app: &mut App, code| app.event(TermEvent::Key(KeyEvent::from(code)));
        press(&mut app, KeyCode::F(2));
        let (tx, _) = mpsc::unbounded_channel();
        let (done, _) = mpsc::unbounded_channel();
        let review = |app: &mut App| {
            dispatch(
                &w,
                &w.path("offline.toml").unwrap(),
                app,
                &store,
                "/force-withdraw-question --all".into(),
                &tx,
                &done,
            )
            .unwrap();
        };
        review(&mut app);
        assert_eq!(press(&mut app, KeyCode::Enter), Command::None);
        assert_eq!(w.read(a).unwrap(), before);
        review(&mut app);
        press(&mut app, KeyCode::Down);
        let Command::ForceWithdrawSession(old) = press(&mut app, KeyCode::Enter) else {
            panic!("Expected reviewed batch");
        };
        assert_eq!(old.questions.len(), 2);
        assert!(old.apply(&w, &store, &lock, "another-chat").is_err());
        write_field(b, "workflow_status", "resolved");
        let closed = w.read(b).unwrap();
        assert!(old.apply(&w, &store, &lock, &id).is_err());
        let current = SessionReview::open(&w, &store, &id).unwrap();
        assert_eq!(current.questions.len(), 1);
        assert_eq!(current.questions[0].0, "Q-OWNER");
        assert!(w.read(&current.questions[0].1.backup_path).is_err());
        current.apply(&w, &store, &lock, &id).unwrap();
        assert_eq!(w.read(&current.questions[0].1.backup_path).unwrap(), before);
        let empty = SessionReview::open(&w, &store, &id).unwrap();
        assert!(empty.questions.is_empty());
        assert!(empty.apply(&w, &store, &lock, &id).is_err());
        assert!(current.apply(&w, &store, &lock, &id).is_err());
        assert_eq!(w.read(b).unwrap(), closed);
        assert_eq!(w.read(c).unwrap(), foreign);
    }

    #[test]
    fn force_withdraw_session_partial_failure_requires_new_review_and_preserves_receipts() {
        use crate::clarification::force_withdrawal::SessionReview;
        let (_dir, w, store, app) = questionnaire_fixture();
        let lock = WorkspaceLock::acquire(&w).unwrap();
        let session = app.session.unwrap();
        let id = &session.id;
        let review = SessionReview::open(&w, &store, id).unwrap();
        assert_eq!(review.questions.len(), 3);
        let first = &review.questions[0].1;
        let second = &review.questions[1].1;
        let before = w.read(&first.path).unwrap();
        let second_before = w.read(&second.path).unwrap();
        let backup = w.path(&second.backup_path).unwrap();
        crate::workspace::atomic_write(&backup, b"conflicting archived bytes").unwrap();
        let error = review.apply(&w, &store, &lock, id).unwrap_err().to_string();
        assert!(error.contains("Withdrew 1 of 3"), "{error}");
        assert_eq!(w.read(&first.backup_path).unwrap(), before);
        assert_eq!(w.read(&second.path).unwrap(), second_before);
        assert!(review.apply(&w, &store, &lock, id).is_err());
        std::fs::remove_file(backup).unwrap(); // synthetic fault injection only
        let remainder = SessionReview::open(&w, &store, id).unwrap();
        assert_eq!(remainder.questions.len(), 2);
        let saved = remainder.apply(&w, &store, &lock, id).unwrap();
        assert!(saved.questions.iter().all(|q| q.withdrawn));
        assert_eq!(saved.status, Status::Ready);

        let (_dir, w, id, path) = interrupted_final_withdrawal();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let original: serde_json::Value = store.load(&id).unwrap();
        assert!(original["pending_withdrawal"].is_object());
        assert!(
            SessionReview::open(&w, &store, &id)
                .unwrap_err()
                .to_string()
                .contains("F12")
        );
        assert_eq!(store.load::<serde_json::Value>(&id).unwrap(), original);

        let mut pending = original;
        pending["pending_withdrawal"] = serde_json::Value::Null;
        pending["pending_round_answer"] = serde_json::json!({
            "path": path, "source":"01_Sources/Assets/USER-synthetic.md",
            "answer_hash":"fixture", "finish":[]
        });
        store.save(&id, &pending).unwrap();
        assert!(
            SessionReview::open(&w, &store, &id)
                .unwrap_err()
                .to_string()
                .contains("pending answer")
        );
        assert_eq!(store.load::<serde_json::Value>(&id).unwrap(), pending);
    }

    #[test]
    fn chat_force_withdrawal_requires_confirmation_and_f12_recovers_the_saved_round() {
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent};

        let (_dir, w, id, path) = interrupted_final_withdrawal();
        let lock = WorkspaceLock::acquire(&w).unwrap();
        let old = crate::records::read(&w, &path).unwrap();
        let mut meta = old.metadata;
        meta["workflow_status"] = serde_json::json!("damaged");
        let original = crate::workspace::note(meta, &old.body).unwrap();
        crate::workspace::atomic_write(&w.path(&path).unwrap(), original.as_bytes()).unwrap();
        let config = w.path(".pm-agent/missing-config.toml").unwrap();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut app = App::new(vec![]);
        let press = |app: &mut App, code| app.event(TerminalEvent::Key(KeyEvent::from(code)));
        press(&mut app, KeyCode::F(2));
        resume_session(&w, &mut app, &store, &id).unwrap();
        let (tx, mut events) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        let preview = |app: &mut App| {
            dispatch(
                &w,
                &config,
                app,
                &store,
                format!("/force-withdraw-question {path}"),
                &tx,
                &done,
            )
            .unwrap()
        };
        assert!(preview(&mut app).is_none());
        assert_eq!(press(&mut app, KeyCode::Enter), Command::None);
        assert_eq!(w.read(&path).unwrap(), original);
        assert!(preview(&mut app).is_none());
        app.replace_documents(vec![]);
        press(&mut app, KeyCode::Down);
        let Command::ForceWithdrawQuestion(review) = press(&mut app, KeyCode::Enter) else {
            panic!("Expected confirmation of the reviewed question");
        };
        review.apply(&w, &lock).unwrap();
        assert_eq!(w.read(&review.backup_path).unwrap(), original);
        open_round(&w, &store, &mut app).unwrap();
        press(&mut app, KeyCode::Down);
        let Command::ConfirmRoundRecovery(review, RoundRecoveryAction::Finish) =
            press(&mut app, KeyCode::Enter)
        else {
            panic!("The forced withdrawal should be visible in F12 recovery");
        };
        confirm_round_recovery(&w, &store, &mut app, &review, RoundRecoveryAction::Finish).unwrap();
        let saved = store.load::<Session>(&id).unwrap();
        assert!(saved.pending_withdrawal.is_none());
        assert!(saved.questions[0].withdrawn);
        assert_eq!(saved.status, Status::Ready);
        assert!(events.try_recv().is_err());
        assert!(outcomes.try_recv().is_err());
    }

    #[test]
    fn resume_and_f12_label_a_withdrawn_answer_in_reopened_chat() {
        use crate::{clarification, records, workspace};
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent};
        use serde_json::json;

        let label = "Historical answer recovered for a withdrawn question.";
        for withdrawn in [true, false] {
            let (_dir, w, store, mut app) = questionnaire_fixture();
            let mut session = app.session.take().unwrap();
            session.questions.truncate(1);
            session.clarification_round.truncate(1);
            let path = &session.questions[0].path;
            let id = &session.id;
            let source = "01_Sources/Assets/USER-f12-historical.md";
            let answer = "Operations supplied the original answer.";
            let original = records::read(&w, path).unwrap();
            let published =
                clarification::prepare_answer_note(&w, &original, id, source, answer).unwrap();
            let mut payload = serde_json::to_value(&session).unwrap();
            let answer_hash = workspace::hash(answer.as_bytes());
            payload["pending_round_answer"] = json!({
                "path": path, "source": source, "answer_hash": answer_hash,
                "published_hash": workspace::hash(published.as_bytes()), "finish": []
            });
            store.save(id, &payload).unwrap();
            workspace::atomic_write(&w.path(source).unwrap(), answer.as_bytes()).unwrap();
            clarification::write_version(&w, &original, &published).unwrap();
            if withdrawn {
                let lock = WorkspaceLock::acquire(&w).unwrap();
                clarification::force_withdrawal::Review::open(&w, path)
                    .unwrap()
                    .apply(&w, &lock)
                    .unwrap();
            }

            let press = |app: &mut App, code| app.event(TerminalEvent::Key(KeyEvent::from(code)));
            press(&mut app, KeyCode::F(2));
            resume_session(&w, &mut app, &store, id).unwrap();
            let resumed = app.session.as_ref().unwrap();
            assert!(resumed.has_pending_round_answer());
            assert_eq!(resumed.questions[0].withdrawn, withdrawn);
            assert_eq!(resumed.history.len(), usize::from(withdrawn));
            if withdrawn {
                assert!(
                    resumed.history[0]["content"]
                        .as_str()
                        .unwrap()
                        .contains("were withdrawn")
                );
            }

            assert_eq!(press(&mut app, KeyCode::F(12)), Command::OpenRound);
            open_round(&w, &store, &mut app).unwrap();
            resume_session(&w, &mut app, &store, id).unwrap();
            assert_eq!(press(&mut app, KeyCode::F(12)), Command::OpenRound);
            open_round(&w, &store, &mut app).unwrap();
            let saved: Session = store.load(id).unwrap();
            assert!(!saved.has_pending_round_answer());
            assert_eq!(saved.status, Status::Ready);
            assert_eq!(saved.questions[0].withdrawn, withdrawn);
            assert_eq!(saved.questions[0].answer.as_deref(), Some(answer));
            assert_eq!(saved.history.len(), 1 + usize::from(withdrawn));
            let saved_answer = saved.history.last().unwrap()["content"].as_str().unwrap();
            assert_eq!(saved_answer.contains(label), withdrawn);
            assert!(saved_answer.ends_with(&format!(
                "{answer}\n\n[Application source locator: {source}; SHA256: {answer_hash}; answer target: {path}]"
            )));
            assert_eq!(w.read(source).unwrap(), answer);

            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(105, 26)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let screen = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert_eq!(screen.contains(label), withdrawn);
            assert_eq!(screen.matches(answer).count(), 1);
        }
    }

    #[test]
    fn session_commands_work_locally_and_resume_restores_pending_approval() {
        use crate::session_contract::{config, fixture};
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent};

        let (_dir, workspace) = fixture();
        let config_path = workspace.path(".pm-agent/config.toml").unwrap();
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let config = config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let current = Session::new(&config, "workflow").unwrap();
        let mut saved = Session::new(&config, "prd").unwrap();
        saved.status = Status::WaitingApproval;
        saved.pending.push(Call {
            execution_id: None,
            id: "saved-call".into(),
            name: "mcp_fixture_tool".into(),
            arguments: "{}".into(),
        });
        store.save(&saved.id, &saved).unwrap();

        let (tx, mut events) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        let submit = |app: &mut App, input: &str| {
            dispatch(
                &workspace,
                &config_path,
                app,
                &store,
                input.into(),
                &tx,
                &done,
            )
        };
        let mut app = App::new(vec![]);
        app.event(TerminalEvent::Key(KeyEvent::from(KeyCode::F(2))));
        assert!(submit(&mut app, "/stage　prd").is_err());
        assert!(submit(&mut app, "/goal set x | goal").is_err());
        app.session = Some(current.clone());
        for command in ["/session", "/sessions"] {
            assert!(submit(&mut app, command).unwrap().is_none());
        }
        assert_eq!(app.output.matches(&saved.id).count(), 2);

        assert!(submit(&mut app, "/resume").unwrap().is_none());
        assert_eq!(app.session.as_ref().unwrap().id, current.id);
        let Command::ResumeSession(id) =
            app.event(TerminalEvent::Key(KeyEvent::from(KeyCode::Enter)))
        else {
            panic!("Expected the resume picker to return its selected id");
        };
        assert_eq!(id, saved.id);
        resume_session(&workspace, &mut app, &store, &id).unwrap();
        let picked = app.approval.as_ref().unwrap();
        assert_eq!(picked.session_id, saved.id);
        assert_eq!(picked.call.id, "saved-call");
        assert_eq!(app.stage, "prd");

        assert!(submit(&mut app, "/resume missing-session").is_err());
        assert_eq!(app.session.as_ref().unwrap().id, saved.id);
        assert_eq!(app.approval.as_ref().unwrap().call.id, "saved-call");
        let mut direct = App::new(vec![]);
        assert!(
            submit(&mut direct, &format!("/resume {}", saved.id))
                .unwrap()
                .is_none()
        );
        assert_eq!(direct.approval.as_ref().unwrap().session_id, saved.id);
        assert_eq!(direct.approval.as_ref().unwrap().call.id, "saved-call");
        let mut deletion = App::new(vec![]);
        assert!(submit(&mut deletion, "/delete-session").is_err());
        let delete = format!("/delete-session {}", saved.id);
        assert!(submit(&mut deletion, &delete).unwrap().is_none());
        assert_eq!(
            deletion.event(TerminalEvent::Key(KeyEvent::from(KeyCode::Enter))),
            Command::None
        );
        assert!(store.load::<Session>(&saved.id).is_ok());
        assert!(submit(&mut deletion, &delete).unwrap().is_none());
        deletion.event(TerminalEvent::Key(KeyEvent::from(KeyCode::Down)));
        let Command::DeleteSession(review) =
            deletion.event(TerminalEvent::Key(KeyEvent::from(KeyCode::Enter)))
        else {
            panic!("Expected the deletion review to require confirmation");
        };
        assert_eq!(review.id, saved.id);
        assert!(events.try_recv().is_err());
        assert!(outcomes.try_recv().is_err());
    }

    #[test]
    fn reconciling_a_discarded_queue_stays_local_after_reopening_chat() {
        use crate::session_contract::{fixture, seed_interrupted_with_queued_validation};

        let (_dir, w) = fixture();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let saved = seed_interrupted_with_queued_validation(&store, "synthetic profile");
        let unavailable_config = w.path(".pm-agent/config.toml").unwrap();
        let (tx, mut events) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        let submit = |app: &mut App, input: &str| {
            dispatch(
                &w,
                &unavailable_config,
                app,
                &store,
                input.into(),
                &tx,
                &done,
            )
        };
        let mut app = App::new(vec![]);
        resume_session(&w, &mut app, &store, &saved.id).unwrap();
        assert!(submit(&mut app, "/discard-pending").unwrap().is_none());
        let mut reopened = App::new(vec![]);
        resume_session(&w, &mut reopened, &store, &saved.id).unwrap();
        assert_eq!(
            reopened
                .session
                .as_ref()
                .unwrap()
                .discard_after_reconcile
                .as_deref(),
            Some("interrupted")
        );
        let before = serde_json::to_value(reopened.session.as_ref().unwrap()).unwrap();
        for input in ["/reconcile", "/reconcile   ", "/reconcile\t\u{3000}"] {
            assert_eq!(
                submit(&mut reopened, input).unwrap_err().to_string(),
                "Use /reconcile ACTUAL_OUTCOME"
            );
            assert_eq!(
                serde_json::to_value(store.load::<Session>(&saved.id).unwrap()).unwrap(),
                before
            );
            assert_eq!(
                serde_json::to_value(reopened.session.as_ref().unwrap()).unwrap(),
                before
            );
            assert!(events.try_recv().is_err());
            assert!(outcomes.try_recv().is_err());
        }
        assert_eq!(
            submit(&mut reopened, "/reconciled")
                .unwrap_err()
                .to_string(),
            "Unknown command; use /help"
        );
        assert!(
            submit(
                &mut reopened,
                "/reconcile\u{3000}Observed the original outcome."
            )
            .unwrap()
            .is_none()
        );

        let closed = reopened.session.as_ref().unwrap();
        assert_eq!(closed.status, Status::Cancelled);
        assert!(closed.pending.is_empty());
        assert!(closed.discard_after_reconcile.is_none());
        assert!(reopened.output.contains("Use /continue"));
        assert!(
            store
                .call_result(&closed.id, "queued-validation")
                .unwrap()
                .is_none()
        );
        assert!(events.try_recv().is_err());
        assert!(outcomes.try_recv().is_err());
    }

    #[tokio::test]
    async fn ordinary_chat_form_resumes_the_original_interaction() {
        use crate::{
            config::Protocol,
            session_contract::{config, fixture},
        };
        use axum::{Router, routing::post};
        use serde_json::json;
        let (_dir, w) = fixture();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = config(
            format!("http://{}/v1", listener.local_addr().unwrap()),
            Protocol::ChatCompletions,
        );
        let path = w.path(".pm-agent/config.toml").unwrap();
        crate::workspace::atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
        let ask = json!({"questions":[{"id":"print","header":"Reprint","question":"Require a number?","options":[{"label":"Yes","description":"Require number"},{"label":"No","description":"Allow missing"}]}]});
        let response = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"ask","function":{"name":"ask_clarification","arguments":ask.to_string()}}]},"finish_reason":"tool_calls"}]});
        let (sent, mut requests) = mpsc::unbounded_channel();
        let routes = Router::new().route(
            "/v1/chat/completions",
            post(move |axum::Json(request): axum::Json<serde_json::Value>| {
                let first = request["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|m| m["role"] != "tool");
                let messages = request["messages"].as_array().unwrap();
                let response = if first {
                    response.clone()
                } else if let Some(tool) = messages.last().filter(|m|m["tool_call_id"]=="ask") {
                    let result: serde_json::Value = serde_json::from_str(tool["content"].as_str().unwrap()).unwrap();
                    let captured = &result["answers"]["print"];
                    let proposal = json!({"title":"Print","decisions":[{"kind":"decision","scope":"Reprint","conclusion":captured["answer"],"answer_refs":[captured["answer_ref"]],"affected":[]}],"unresolved":[]});
                    json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"proposal","function":{"name":"propose_decision","arguments":proposal.to_string()}}]},"finish_reason":"tool_calls"}]})
                } else {
                    json!({"choices":[{"delta":{"content":"Recorded"},"finish_reason":"stop"}]})
                };
                sent.send(request).unwrap();
                async move {
                    (
                        [("content-type", "text/event-stream")],
                        format!("data: {response}\n\ndata: [DONE]\n\n"),
                    )
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let rt = Runtime::open_chat(w.clone(), cfg).await.unwrap();
        let mut app = App::new(vec![]);
        let (tx, _events) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        dispatch(
            &w,
            &path,
            &mut app,
            &rt.store,
            "Ask about reprint.".into(),
            &tx,
            &done,
        )
        .unwrap()
        .unwrap();
        let Outcome::Session(session) = outcomes.recv().await.unwrap() else {
            panic!("Missing interaction")
        };
        assert_eq!(
            session.status,
            Status::WaitingClarification,
            "{:?}",
            session.history
        );
        let mut reopened = App::new(vec![]);
        resume_session(&w, &mut reopened, &rt.store, &session.id).unwrap();
        assert!(
            rt.answer(reopened.session.as_mut().unwrap(), "print", "2")
                .is_err()
        );
        assert!(rt.store.calls(&session.id).unwrap().is_empty());
        open_round(&w, &rt.store, &mut reopened).unwrap();
        assert!(reopened.answer_form.as_ref().unwrap().visible);
        for name in [
            "/goal",
            "/stage",
            "/decision-draft",
            "/continue-independent",
            "/exclude-question",
            "/finish-grilling",
            "/work-scope",
            "/recover-questions",
            "/answer",
            "/questionnaire",
            "/approve",
            "/deny",
            "/discard-pending",
            "/reconcile",
            "/force-withdraw-question",
            "/cancel-answer",
            "/confirm-answer",
        ] {
            assert!(!view::help().contains(name), "{name}");
            assert!(
                dispatch(&w, &path, &mut reopened, &rt.store, name.into(), &tx, &done).is_err(),
                "{name}"
            );
        }
        assert!(
            reopened
                .status_details()
                .contains(&session.interaction().unwrap().id)
        );
        let form = reopened.answer_form.as_mut().unwrap();
        assert!(
            form.documents()
                .next()
                .unwrap()
                .body
                .contains("Require number")
        );
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent, KeyModifiers};
        let mut imported = App::new(vec![]);
        resume_session(&w, &mut imported, &rt.store, &session.id).unwrap();
        questionnaire_command(&w, &mut imported, "export round.md").unwrap();
        let file = w.path("round.md").unwrap();
        let form_text = std::fs::read_to_string(&file).unwrap().replacen(
            "### Answer\n",
            "### Answer\n\n3\n",
            1,
        );
        std::fs::write(file, form_text).unwrap();
        questionnaire_command(&w, &mut imported, "import round.md").unwrap();
        let Command::SendRound(staged) = questionnaire_key(&mut imported, 's') else {
            panic!("No imported answer")
        };
        assert_eq!(staged[0].answer.as_deref(), Some("3"));
        assert_eq!(staged[0].selection, None);
        imported.answer_form.as_mut().unwrap().manage("withdraw");
        let Command::SendRound(batch) = questionnaire_key(&mut imported, 's') else {
            panic!("No staged withdrawal")
        };
        assert!(batch.iter().all(|r| r.withdraw && r.answer.is_none()));
        assert!(rt.store.calls(&session.id).unwrap().is_empty());
        for text in ["1", "/defer", "/decline"] {
            let mut literal = App::new(vec![]);
            resume_session(&w, &mut literal, &rt.store, &session.id).unwrap();
            open_round(&w, &rt.store, &mut literal).unwrap();
            literal
                .answer_form
                .as_mut()
                .unwrap()
                .event(TerminalEvent::Paste(text.into()));
            let Command::SendRound(replies) = questionnaire_key(&mut literal, 's') else {
                panic!("Missing editor submission")
            };
            assert_eq!(replies[0].answer.as_deref(), Some(text));
            assert_eq!(replies[0].selection, None);
            assert!(!replies[0].withdraw);
        }
        form.event(TerminalEvent::Key(KeyEvent::new(
            KeyCode::F(8),
            KeyModifiers::NONE,
        )));
        let Command::SendRound(replies) = questionnaire_key(&mut reopened, 's') else {
            panic!("No replies")
        };
        accept_round(&w, &rt.store, &mut reopened, &replies).unwrap();
        let saved: Session = rt.store.load(&session.id).unwrap();
        assert_eq!(saved.status, Status::Ready);
        assert!(saved.pending.is_empty());
        let calls = rt.store.calls(&session.id).unwrap();
        assert_eq!(calls.len(), 1);
        let answer: serde_json::Value =
            serde_json::from_str(calls[0].result.as_deref().unwrap()).unwrap();
        assert_eq!(answer["answers"]["print"]["kind"], "selection");
        assert_eq!(answer["answers"]["print"]["answer"], "Yes — Require number");
        assert!(accept_round(&w, &rt.store, &mut reopened, &replies).is_err());
        // A denied proposal can quote the old answer. Correct it through
        // the real editor, then verify both historical exchanges on wire.
        let mut saved = saved;
        rt.run(&mut saved, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(saved.status, Status::WaitingApproval);
        let proposal = saved.pending[0].clone();
        crate::approval::deny(&w, &rt.store, &mut saved, &proposal).unwrap();
        let path = saved.questions[0].path.clone();
        reopened.answer_form = None;
        let key = |code| TerminalEvent::Key(KeyEvent::new(code, KeyModifiers::NONE));
        reopened.event(key(KeyCode::F(2)));
        assert_eq!(reopened.event(key(KeyCode::F(7))), Command::ManageChat);
        chat_actions::menu(&w, &mut reopened).unwrap();
        let Command::ChatAction(edit) = reopened.event(key(KeyCode::Enter)) else {
            panic!("Missing correction")
        };
        chat_actions::apply(&w, &rt.store, &mut reopened, edit).unwrap();
        reopened.event(TerminalEvent::Paste("Reprints require audit".into()));
        let Command::ChatAction(review) = questionnaire_key(&mut reopened, 's') else {
            panic!("No correction preview")
        };
        chat_actions::apply(&w, &rt.store, &mut reopened, review).unwrap();
        assert_eq!(
            rt.store.load::<Session>(&session.id).unwrap().history.len(),
            saved.history.len()
        );
        let Command::ChatAction(save) = questionnaire_key(&mut reopened, 's') else {
            panic!("No confirmation")
        };
        chat_actions::apply(&w, &rt.store, &mut reopened, save.clone()).unwrap();
        assert!(chat_actions::apply(&w, &rt.store, &mut reopened, save).is_err());
        let updated: Session = rt.store.load(&session.id).unwrap();
        let (new_key, value) = updated
            .private_answer(&crate::records::read(&w, &path).unwrap())
            .unwrap();
        assert_ne!(new_key, answer["answers"]["print"]["answer_ref"]);
        assert_eq!(value["answer"], "Reprints require audit");
        assert_eq!(value["replaces"], answer["answers"]["print"]["answer_ref"]);
        assert_eq!(rt.store.calls(&session.id).unwrap().len(), 1);
        assert_eq!(saved.history, updated.history);
        let mut resumed = updated.clone();
        rt.input(&mut resumed, "Check the correction").unwrap();
        rt.run(&mut resumed, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        let _ = requests.try_recv().unwrap();
        let _ = requests.try_recv().unwrap();
        let request = requests.try_recv().unwrap();
        let wire = request.to_string();
        assert!(!wire.contains("resolve_clarification"));
        assert_eq!(wire.matches("Reprints require audit").count(), 1);
        assert!(!wire.contains("Yes — Require number"));
        assert!(!wire.contains(answer["answers"]["print"]["answer_ref"].as_str().unwrap()));
        assert!(wire.contains("historical_proposal") && wire.contains("denied"));
        let context = request["messages"][0]["content"].as_str().unwrap();
        assert!(context.contains(new_key) && context.contains("supersedes"));
        crate::workspace::atomic_write(
            &w.path("04_Requirements/BRD-BAD.md").unwrap(),
            b"---\ntype: [broken\n---\n",
        )
        .unwrap();
        let mut invalid = App::new(vec![]);
        resume_session(&w, &mut invalid, &rt.store, &session.id).unwrap();
        let text = transcript_text(&invalid);
        assert!(
            text.contains("Clarification receipts unavailable")
                || text.contains("無法驗證釐清收據"),
            "{text}"
        );
        server.abort();
    }

    #[tokio::test]
    async fn decision_picker_dispatches_only_the_published_prd() {
        use crate::{
            config::Protocol,
            session_contract::{config, fixture},
            workspace::atomic_write,
        };
        use axum::{Json, Router, routing::post};
        use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent, KeyModifiers};
        use serde_json::{Value, json};
        let (_dir, w) = fixture();
        let target = "04_Requirements/PRD-PRINT.md";
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = config(
            format!("http://{}/v1", listener.local_addr().unwrap()),
            Protocol::ChatCompletions,
        );
        let path = w.path(".pm-agent/config.toml").unwrap();
        atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
        let (tx, _events) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        let (requests, mut received) = mpsc::unbounded_channel();
        let (replies, queue) = mpsc::unbounded_channel::<Value>();
        let tool = |name: &str, args: Value| json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"same","function":{"name":name,"arguments":args.to_string()}}]},"finish_reason":"tool_calls"}]});
        let text = json!({"choices":[{"delta":{"content":"Review the evidence."},"finish_reason":"stop"}]});
        let queue = std::sync::Arc::new(std::sync::Mutex::new(queue));
        let routes = Router::new().route(
            "/v1/chat/completions",
            post(move |Json(input): Json<Value>| {
                requests.send(input).unwrap();
                let response = queue.lock().unwrap().try_recv().unwrap();
                async move {
                    (
                        [("content-type", "text/event-stream")],
                        format!("data: {response}\n\ndata: [DONE]\n\n"),
                    )
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let rt = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
        let mut session = Session::new(&cfg, "workflow").unwrap();
        replies.send(tool("ask_clarification",json!({"question":"What should print?","body":"Receipt wording depends on this choice.","decision_impact":"decision","blocking_scope":"records","affected_paths":[target]}))).unwrap();
        rt.input(&mut session, "Draft the printing PRD.").unwrap();
        rt.run(&mut session, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        let q = session.questions[0].path.clone();
        rt.answer(&mut session, &q, "Print the booking number.")
            .unwrap();
        replies
            .send(tool(
                "resolve_clarification",
                json!({"path":q,"disposition":"decision","resolution":"Print the booking number."}),
            ))
            .unwrap();
        rt.run(&mut session, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        assert!(session.last_output.contains("/finish-grilling"));
        let mut app = App::new(vec![]);
        app.session = Some(rt.store.load(&session.id).unwrap());
        for _ in 0..2 {
            received.try_recv().unwrap();
        }
        dispatch(
            &w,
            &path,
            &mut app,
            &rt.store,
            "/finish-grilling".into(),
            &tx,
            &done,
        )
        .unwrap();
        let token = app.output.split_whitespace().last().unwrap().to_owned();
        assert_eq!(token.len(), 64);
        dispatch(
            &w,
            &path,
            &mut app,
            &rt.store,
            format!("/finish-grilling {token}"),
            &tx,
            &done,
        )
        .unwrap();
        dispatch(
            &w,
            &path,
            &mut app,
            &rt.store,
            "/decision-draft".into(),
            &tx,
            &done,
        )
        .unwrap();
        assert!(received.try_recv().is_err());
        let Command::DecisionDraft(choice) = app.event(TerminalEvent::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        ))) else {
            panic!("Missing picker selection")
        };
        assert_eq!(choice.target(), target);
        assert_eq!(choice.action(), "create");
        let label = choice.command();
        replies.send(text).unwrap();
        dispatch_inference(
            &w,
            cfg,
            &mut app,
            Action::SelectedDraft(choice),
            label,
            &tx,
            &done,
        )
        .unwrap()
        .unwrap();
        let Outcome::Session(session) = outcomes.recv().await.unwrap() else {
            panic!("Expected selected task")
        };
        let author = received.try_recv().unwrap();
        let system = author["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains(target) && system.contains("Operator-selected draft operation"));
        assert!(
            session
                .skill_history
                .last()
                .unwrap()
                .skills
                .iter()
                .any(|s| s.name == "pm-prd")
        );
        assert!(!w.path(target).unwrap().exists());
        assert!(received.try_recv().is_err());
        server.abort();
    }

    #[tokio::test]
    async fn decision_draft_requires_a_published_question_in_the_open_chat() {
        use crate::session_contract::{config, fixture};
        let (_dir, w) = fixture();
        let cfg = config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let path = w.path(".pm-agent/config.toml").unwrap();
        crate::workspace::atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut app = App::new(vec![]);
        let (tx, _) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        let command = "/decision-draft create Q-MISSING 04_Requirements/BRD-NEXT.md";
        assert!(dispatch(&w, &path, &mut app, &store, command.into(), &tx, &done).is_err());
        app.session = Some(Session::new(&cfg, "workflow").unwrap());
        assert!(
            dispatch(
                &w,
                &path,
                &mut app,
                &store,
                "/decision-draft".into(),
                &tx,
                &done
            )
            .unwrap()
            .is_none()
        );
        assert!(outcomes.try_recv().is_err());
        dispatch(&w, &path, &mut app, &store, command.into(), &tx, &done)
            .unwrap()
            .unwrap();
        let Some(Outcome::Error(message)) = outcomes.recv().await else {
            panic!("Expected local rejection")
        };
        assert!(message.contains("Q-MISSING"), "{message}");
        assert!(store.sessions().unwrap().is_empty());
        assert!(!w.path("04_Requirements/BRD-NEXT.md").unwrap().exists());
    }

    #[tokio::test]
    async fn resume_and_continue_recover_a_legacy_tool_call_without_replaying_it() {
        use crate::session_contract::{
            assert_awaiting_reconciliation, config, fixture, seed_interrupted,
        };

        let (_dir, w) = fixture();
        let cfg = config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let path = w.path(".pm-agent/config.toml").unwrap();
        crate::workspace::atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let saved = seed_interrupted(&store, &crate::runtime::fingerprint(&cfg).unwrap());
        let original_settings = w.read("00_Governance/Settings.md").unwrap();
        let mut app = App::new(vec![]);
        let (tx, mut events) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        assert!(
            dispatch(
                &w,
                &path,
                &mut app,
                &store,
                format!("/resume {}", saved.id),
                &tx,
                &done
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(app.session.as_ref().unwrap().status, Status::Running);
        dispatch(&w, &path, &mut app, &store, "/continue".into(), &tx, &done)
            .unwrap()
            .unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), outcomes.recv())
            .await
            .unwrap()
            .unwrap();
        let Outcome::Session(session) = result else {
            panic!("Expected a paused session")
        };
        assert_eq!(session.status, Status::NeedsReconciliation);
        while let Ok(event) = events.try_recv() {
            if let Event::Tool { state, .. } = event {
                assert_eq!(state, crate::execution::ToolState::Requested);
            }
        }
        finish_chat_outcome(&w, &store, &mut app, *session, false);
        dispatch(&w, &path, &mut app, &store, "/continue".into(), &tx, &done)
            .unwrap()
            .unwrap();
        let second = tokio::time::timeout(std::time::Duration::from_secs(5), outcomes.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(second, Outcome::Error(message) if message.contains("session is paused")));
        assert_eq!(
            w.read("00_Governance/Settings.md").unwrap(),
            original_settings
        );
        assert_awaiting_reconciliation(&w, &store);
    }

    #[test]
    fn rewind_explains_the_local_composer_and_saved_recovery_without_changing_either() {
        let mut app = App::new(vec![]);
        assert!(
            app.open_rewind()
                .unwrap_err()
                .to_string()
                .contains("/resume")
        );
        app.busy = true;
        assert!(
            app.open_rewind()
                .unwrap_err()
                .to_string()
                .contains("active")
        );
        app.busy = false;
        app.input.insert("unsent");
        assert!(
            app.open_rewind()
                .unwrap_err()
                .to_string()
                .contains("unsent")
        );
        assert_eq!(app.input.take(), "unsent");
        let (_dir, w, id, _) = interrupted_final_withdrawal();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let before: serde_json::Value = store.load(&id).unwrap();
        resume_session(&w, &mut app, &store, &id).unwrap();
        assert!(app.open_rewind().unwrap_err().to_string().contains("F12"));
        assert_eq!(store.load::<serde_json::Value>(&id).unwrap(), before);
    }

    #[tokio::test]
    async fn dispatch_keeps_explicit_skill_with_preview_control() {
        use crate::{
            config::Protocol,
            session_contract::{config, fixture},
        };
        use axum::{Json, Router, routing::post};
        use serde_json::{Value, json};

        for protocol in [Protocol::ChatCompletions, Protocol::Responses] {
            let (_dir, w) = fixture();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let (requests, mut received) = mpsc::unbounded_channel();
            let (route, reply) = match protocol {
                Protocol::ChatCompletions => (
                    "/v1/chat/completions",
                    json!({"choices":[{"delta":{"content":"Ready"},"finish_reason":"stop"}]}),
                ),
                Protocol::Responses => (
                    "/v1/responses",
                    json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"Ready"}]}]}}),
                ),
            };
            let routes = Router::new().route(
                route,
                post(move |Json(request): Json<Value>| {
                    requests.send(request).unwrap();
                    let mut body = format!("data: {reply}\n\n");
                    if reply.get("choices").is_some() {
                        body.push_str("data: [DONE]\n\n");
                    }
                    async move { ([("content-type", "text/event-stream")], body) }
                }),
            );
            let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
            let cfg = config(format!("http://{addr}/v1"), protocol);
            let path = w.path(".pm-agent/config.toml").unwrap();
            crate::workspace::atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes())
                .unwrap();
            let rt = Runtime::open_chat(w.clone(), cfg).await.unwrap();
            let mut app = App::new(vec![]);
            let (tx, _events) = mpsc::unbounded_channel();
            let (done, mut outcomes) = mpsc::unbounded_channel();
            dispatch(
                &w,
                &path,
                &mut app,
                &rt.store,
                "[preview-drafts] $pm-prd Prepare requirements.".into(),
                &tx,
                &done,
            )
            .unwrap()
            .unwrap();
            let Outcome::Session(session) = outcomes.recv().await.unwrap() else {
                panic!("Expected Chat session")
            };
            assert_eq!(session.status, Status::Completed, "{:?}", session.error);
            assert_eq!(session.selected_skills, ["pm-prd"]);
            assert_eq!(
                rt.store.load::<Value>(&session.id).unwrap()["preview_drafts"],
                true
            );
            let req = received.try_recv().unwrap();
            let prompt = req["instructions"]
                .as_str()
                .or_else(|| req["messages"][0]["content"].as_str())
                .unwrap();
            assert!(prompt.contains("Hand off a linked PRD"));
            assert!(prompt.contains("Model scenarios and target workflows"));
            assert!(req["tools"].to_string().contains("write_draft"));
            app.session = Some(*session);
            dispatch(
                &w,
                &path,
                &mut app,
                &rt.store,
                "/skills clear".into(),
                &tx,
                &done,
            )
            .unwrap();
            let mut cleared: Session = rt.store.load(&app.session.as_ref().unwrap().id).unwrap();
            assert!(cleared.active_skill_names().is_empty());
            rt.input(&mut cleared, "Follow up").unwrap();
            assert!(cleared.active_skill_names().is_empty());
            rt.input(&mut cleared, "$pm-brd Business goals").unwrap();
            let index = cleared.history.len();
            rt.input(&mut cleared, "$pm-prd Product needs").unwrap();
            let branch = cleared
                .fork_at(index, &Config::read(&path).unwrap())
                .unwrap();
            assert_eq!(branch.active_skill_names(), ["pm-workflow", "pm-brd"]);
            server.abort();
        }
    }

    #[tokio::test]
    async fn sending_a_rewind_edit_forks_the_saved_prefix_and_restores_images() {
        use crate::session_contract::{config, fixture};
        use axum::{Json, Router, routing::post};
        use serde_json::{Value, json};

        let (_dir, w) = fixture();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (requests, mut received) = mpsc::unbounded_channel();
        let routes = Router::new().route("/v1/chat/completions", post(move |Json(request): Json<Value>| {
            let requests = requests.clone();
            async move {
                requests.send(request).unwrap();
                ([("content-type", "text/event-stream")], "data: {\"choices\":[{\"delta\":{\"content\":\"Edited response\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
            }
        }));
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let cfg = config(
            format!("http://{addr}/v1"),
            crate::config::Protocol::ChatCompletions,
        );
        let path = w.path(".pm-agent/config.toml").unwrap();
        crate::workspace::atomic_write(&path, toml::to_string(&cfg).unwrap().as_bytes()).unwrap();
        let runtime = Runtime::open_chat(w.clone(), cfg.clone()).await.unwrap();
        let mut parent = Session::new(&cfg, "workflow").unwrap();
        runtime
            .input(&mut parent, "Input before checkpoint")
            .unwrap();
        parent
            .history
            .push(json!({"role":"assistant","content":"Earlier answer"}));
        let image = chat_images::Image::from_rgba(1, 1, &[255; 4]).unwrap();
        runtime
            .input_with_images(&mut parent, "Original draft", &[image])
            .unwrap();
        parent
            .history
            .push(json!({"role":"assistant","content":"Superseded answer"}));
        parent.selected_skills.push("later-only-skill".into());
        parent.status = Status::Completed;
        // A failed intake may already have published a source. Rewind forks
        // the conversation and must leave that output attributed to its parent.
        let original = b"Invalid synthetic PDF";
        crate::workspace::atomic_write(&w.path("01_Sources/Inbox/failed.pdf").unwrap(), original)
            .unwrap();
        let args = json!({"command":"intake","args":[]});
        let result = crate::tools::execute(&w, "pm", &args).await.unwrap();
        assert_eq!(result["failed"], 1);
        assert_eq!(result["imported"], 0);
        runtime
            .store
            .begin_call(&parent.id, "failed-intake", "pm", &args.to_string())
            .unwrap();
        runtime
            .store
            .finish_call(
                &parent.id,
                "failed-intake",
                "completed",
                &result.to_string(),
            )
            .unwrap();
        assert!(runtime.store.has_project_output(&parent.id).unwrap());
        runtime.save(&parent).unwrap();
        let store = &runtime.store;
        let mut app = App::new(vec![]);
        resume_session(&w, &mut app, store, &parent.id).unwrap();
        let (tx, mut events) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        assert!(
            dispatch(&w, &path, &mut app, store, "/rewind".into(), &tx, &done)
                .unwrap()
                .is_none()
        );
        edit_checkpoint(&w, &mut app, store, 2).unwrap();
        assert_eq!(app.input.text, "Original draft");
        assert_eq!(app.attachments[0].label(), "1×1 PNG");
        assert_eq!(store.sessions().unwrap().len(), 1);
        assert!(received.try_recv().is_err());
        app.input.clear();
        app.input.insert("/reconcile");
        let input = app.input.take();
        dispatch(&w, &path, &mut app, store, input, &tx, &done)
            .unwrap()
            .unwrap();
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), outcomes.recv())
            .await
            .unwrap()
            .unwrap();
        while let Ok(event) = events.try_recv() {
            app.provider_event(event);
        }
        let Outcome::Session(branch) = outcome else {
            panic!("Expected a completed branch")
        };
        assert_eq!(branch.status, Status::Completed, "{:?}", branch.error);
        assert!(branch.selected_skills.is_empty());
        assert_eq!(app.session.as_ref().unwrap().id, branch.id);
        assert!(store.has_project_output(&parent.id).unwrap());
        assert!(!store.has_project_output(&branch.id).unwrap());
        let asset = format!("01_Sources/Assets/{}.pdf", crate::workspace::hash(original));
        assert_eq!(std::fs::read(w.path(&asset).unwrap()).unwrap(), original);
        assert_ne!(branch.id, parent.id);
        assert_eq!(branch.rewound_from.as_ref().unwrap().session_id, parent.id);
        assert_eq!(&branch.history[..2], &parent.history[..2]);
        assert_eq!(
            store.load::<Session>(&parent.id).unwrap().history,
            parent.history
        );
        assert!(app.attachments.is_empty() && app.rewind_draft.is_none());
        assert_eq!(transcript_text(&app).matches("/reconcile").count(), 1);
        let request = received.try_recv().unwrap().to_string();
        assert!(request.contains("/reconcile") && request.contains("data:image/png;base64,"));
        assert!(!request.contains("Original draft") && !request.contains("Superseded answer"));
        server.abort();
    }

    fn transcript_text(app: &App) -> String {
        app.messages
            .render(100)
            .0
            .lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[tokio::test]
    async fn provider_confirmation_only_echoes_the_draft_once_after_an_accepted_retry() {
        use axum::{Json, Router, routing::post};
        use crossterm::event::{Event as InputEvent, KeyCode, KeyEvent};
        use serde_json::Value;

        let (_dir, w) = crate::session_contract::fixture();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (requests, mut received) = mpsc::unbounded_channel();
        let routes = Router::new().route("/v1/chat/completions", post(move |Json(request): Json<Value>| {
            let requests = requests.clone();
            async move {
                requests.send(request).unwrap();
                ([("content-type", "text/event-stream")], "data: {\"choices\":[{\"delta\":{\"content\":\"Accepted model reply\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
            }
        }));
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let config =
            |url| crate::session_contract::config(url, crate::config::Protocol::ChatCompletions);
        let old = config("http://127.0.0.1:9/v1".into());
        let new = config(format!("http://{addr}/v1"));
        let path = w.path(".pm-agent/config.toml").unwrap();
        crate::workspace::atomic_write(&path, toml::to_string(&new).unwrap().as_bytes()).unwrap();
        let runtime = Runtime::open_chat(w.clone(), old.clone()).await.unwrap();
        let mut session = Session::new(&old, "workflow").unwrap();
        runtime
            .input(&mut session, "Earlier accepted input")
            .unwrap();
        session.status = Status::Completed;
        runtime.save(&session).unwrap();
        let store = &runtime.store;
        let mut app = App::new(vec![]);
        let key = |app: &mut App, code| app.event(InputEvent::Key(KeyEvent::from(code)));
        key(&mut app, KeyCode::F(2));
        resume_session(&w, &mut app, store, &session.id).unwrap();
        let text = "$pm-language Draft awaiting destination confirmation";
        let image = chat_images::Image::from_rgba(1, 1, &[255; 4]).unwrap();
        app.input.insert(text);
        app.attachments.push(image.clone());
        let (tx, mut events) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        let press_enter = |app: &mut App| {
            let Command::Submit(input) = key(app, KeyCode::Enter) else {
                panic!("Expected to submit the composer")
            };
            submit(&w, &path, app, store, input, &tx, &done)
        };

        assert!(press_enter(&mut app).is_none());
        assert_eq!(key(&mut app, KeyCode::Enter), Command::None); // Keep saved context local.
        assert_eq!(app.input.text, text);
        assert_eq!(app.attachments[0].id, image.id);
        assert!(!transcript_text(&app).contains(text));
        assert!(received.try_recv().is_err());
        assert_eq!(
            store.load::<Session>(&session.id).unwrap().history,
            session.history
        );

        assert!(press_enter(&mut app).is_none());
        for _ in 0..20 {
            key(&mut app, KeyCode::Down);
        }
        assert_eq!(key(&mut app, KeyCode::Enter), Command::None); // Confirm this destination.
        assert!(!transcript_text(&app).contains(text));
        assert!(received.try_recv().is_err());
        assert!(press_enter(&mut app).is_some());
        assert!(!transcript_text(&app).contains(text));

        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), outcomes.recv())
            .await
            .unwrap()
            .unwrap();
        let Outcome::Session(saved) = outcome else {
            panic!("Expected the submitted session")
        };
        assert_eq!(saved.status, Status::Completed, "{:?}", saved.error);
        let mut acceptances = 0;
        while let Ok(event) = events.try_recv() {
            if matches!(event, Event::InputAccepted { .. }) {
                acceptances += 1;
            }
            if matches!(event, Event::Text(_)) {
                assert_eq!(transcript_text(&app).matches(text).count(), 1);
            }
            app.provider_event(event);
        }
        assert_eq!(acceptances, 1);
        assert!(app.attachments.is_empty());
        let shown = transcript_text(&app);
        assert_eq!(shown.matches(text).count(), 1);
        assert_eq!(shown.matches("[Image 1 · 1×1 PNG]").count(), 1);
        assert!(shown.find(text).unwrap() < shown.find("Accepted model reply").unwrap());
        assert_eq!(saved.history[1]["role"], "user");
        let request = received.try_recv().unwrap();
        let method = w.read("90_Agent/Playbooks/03-Language.md").unwrap();
        assert!(
            request["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains(&method)
        );
        let request = request.to_string();
        assert!(request.contains(text) && request.contains("data:image/png;base64,"));
        assert!(received.try_recv().is_err());
        app.busy = false;
        finish_chat_outcome(&w, store, &mut app, *saved, false);
        let label = "Reply received · no draft save verified this turn";
        assert!(
            transcript_text(&app).contains(label),
            "{}",
            transcript_text(&app)
        );
        resume_session(&w, &mut app, store, &session.id).unwrap();
        assert!(transcript_text(&app).contains(label));
        let text_only = "Text-only follow-up";
        app.input.insert(text_only);
        assert!(press_enter(&mut app).is_some());
        assert!(!transcript_text(&app).contains(text_only));
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), outcomes.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(outcome, Outcome::Session(s) if s.status == Status::Completed));
        let mut accepted_text_only = false;
        while let Ok(event) = events.try_recv() {
            accepted_text_only |= matches!(&event, Event::InputAccepted { text: Some(text), images } if text == text_only && images.is_empty());
            app.provider_event(event);
        }
        assert!(accepted_text_only);
        let request = received.try_recv().unwrap();
        assert!(
            !request["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains(&method)
        );
        assert_eq!(transcript_text(&app).matches(text_only).count(), 1);
        server.abort();
    }

    #[test]
    fn legacy_rewind_offers_only_available_explicit_skills_before_the_checkpoint() {
        use crossterm::event::{Event as InputEvent, KeyCode, KeyEvent};
        let (_dir, w) = crate::session_contract::fixture();
        let cfg = crate::session_contract::config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let captured = |text: &str| {
            serde_json::json!({
                "role":"user","content":format!("{text}\n\n[Application source locator: 01_Sources/Assets/USER-test.txt; SHA256: digest; answer target: none]")
            })
        };
        let payload = serde_json::json!({
            "id":"legacy-skills","provider_fingerprint":crate::runtime::fingerprint(&cfg).unwrap(),
            "status":"completed","pending":[],"questions":[],"last_output":"","error":null,
            "stage":"workflow","selected_skills":["pm-prd"],"history":[
                captured("$pm-review $pm-missing Review this"),
                serde_json::json!({"role":"assistant","content":"$pm-backlog"}),
                captured("$pm-prd Original draft"),
                captured("$pm-estimate Later request")
            ]
        });
        store.save("legacy-skills", &payload).unwrap();
        let mut app = App::new(vec![]);
        app.event(InputEvent::Key(KeyEvent::from(KeyCode::F(2))));
        resume_session(&w, &mut app, &store, "legacy-skills").unwrap();
        edit_checkpoint(&w, &mut app, &store, 2).unwrap();
        assert_eq!(app.input.text, "$pm-prd Original draft");
        assert!(app.rewind_skills.is_empty());
        assert!(app.output.contains("Unavailable Skills: pm-missing"));
        for _ in 0..3 {
            app.event(InputEvent::Key(KeyEvent::from(KeyCode::Down)));
        }
        app.event(InputEvent::Key(KeyEvent::from(KeyCode::Enter)));
        assert_eq!(app.rewind_skills, ["pm-review"]);
        assert_eq!(
            store
                .load::<Session>("legacy-skills")
                .unwrap()
                .selected_skills,
            ["pm-prd"]
        );
    }

    #[test]
    fn provider_review_keeps_the_draft_and_invalidates_a_confirmation_on_config_change() {
        use crossterm::event::{Event as InputEvent, KeyCode, KeyEvent};
        let config = |port| {
            crate::session_contract::config(
                format!("http://127.0.0.1:{port}/v1"),
                crate::config::Protocol::ChatCompletions,
            )
        };
        let mut session = Session::new(&config(1000), "workflow").unwrap();
        session
            .history
            .push(serde_json::json!({"role":"user","content":"Saved context"}));
        let mut app = App::new(vec![]);
        app.event(InputEvent::Key(KeyEvent::from(KeyCode::F(2))));
        app.input.insert("Unsent draft");
        let destination = config(1001);
        let error = confirm_destination(&mut app, &destination, &mut session, false).unwrap_err();
        app.review_provider_transfer(error.downcast::<TransferChoice>().unwrap());
        app.event(InputEvent::Key(KeyEvent::from(KeyCode::Enter)));
        assert!(app.confirmed_transfer.is_none());
        let error = confirm_destination(&mut app, &destination, &mut session, false).unwrap_err();
        app.review_provider_transfer(error.downcast::<TransferChoice>().unwrap());
        for _ in 0..20 {
            app.event(InputEvent::Key(KeyEvent::from(KeyCode::Down)));
        }
        app.event(InputEvent::Key(KeyEvent::from(KeyCode::Enter)));
        assert!(app.confirmed_transfer.is_some());
        assert_eq!(app.input.text, "Unsent draft");
        let error = confirm_destination(&mut app, &config(1002), &mut session, false).unwrap_err();
        assert_eq!(
            error
                .downcast::<TransferChoice>()
                .unwrap()
                .transfer
                .destination,
            "http://127.0.0.1:1002/v1"
        );
        assert!(app.confirmed_transfer.is_none());
    }
    #[test]
    fn approval_snapshot_rejects_changed_calls_and_denial_needs_no_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::at(dir.path().to_owned());
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut session:Session=serde_json::from_value(serde_json::json!({"id":"fixture","status":"waiting_approval","provider_fingerprint":"fixture","history":[],"pending":[{"id":"tool","name":"mcp_missing_tool","arguments":"{}"}],"questions":[],"last_output":"","error":null,"stage":"workflow"})).unwrap();
        let mut app = App::new(vec![]);
        app.input.insert("Preserved draft");
        let selection = approval_prompt::Selection {
            interaction_id: None,
            session_id: session.id.clone(),
            call: session.pending[0].clone(),
            decision: crate::approval::Decision::Deny,
            preview_id: None,
        };
        session.pending[0].arguments = "{\"changed\":true}".into();
        store.save(&session.id, &session).unwrap();
        app.finish_session(session.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        assert!(
            decide_tool(
                &w,
                &dir.path().join("missing.toml"),
                &mut app,
                &store,
                &selection,
                &tx,
                &done
            )
            .unwrap_err()
            .to_string()
            .contains("Pending tool changed")
        );
        let current = approval_prompt::Selection {
            call: session.pending[0].clone(),
            ..selection
        };
        assert!(
            decide_tool(
                &w,
                &dir.path().join("missing.toml"),
                &mut app,
                &store,
                &current,
                &tx,
                &done
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(app.session.as_ref().unwrap().status, Status::Cancelled);
        assert!(app.approval.is_none());
        assert_eq!(app.input.text, "Preserved draft");
        assert!(rx.try_recv().is_err() && outcomes.try_recv().is_err());
        session.id = "cancellation-race".into();
        store.save(&session.id, &session).unwrap();
        finish_chat_outcome(&w, &store, &mut app, session.clone(), true);
        assert_eq!(app.session.as_ref().unwrap().status, Status::Cancelled);
        let saved: Session = store.load(&session.id).unwrap();
        assert!(saved.pending.is_empty());
        assert!(app.approval.is_none());
    }
    #[tokio::test]
    async fn worker_startup_failure_retains_mcp_program_and_underlying_cause_without_arguments() {
        let dir = tempfile::tempdir().unwrap();
        crate::workspace::atomic_write(&dir.path().join("00_Governance/Project.md"),crate::workspace::note(serde_json::json!({"type":"project","id":"PROJECT-TEST","language":"en","title":"Synthetic"}),"# Synthetic").unwrap().as_bytes()).unwrap();
        let w = Workspace::open(dir.path()).unwrap();
        let path = w.path(".pm-agent/config.toml").unwrap();
        let program = dir.path().join("missing-mcp-fixture");
        let config = format!(
            r#"
provider = "fixture"
[providers.fixture]
protocol = "chat_completions"
base_url = "http://127.0.0.1:9/v1"
model = "fixture"
[mcp.fixture]
transport = "stdio"
command = {}
args = ["SYNTHETIC_SECRET_DO_NOT_DISPLAY"]
"#,
            serde_json::to_string(program.to_str().unwrap()).unwrap()
        );
        crate::workspace::atomic_write(&path, config.as_bytes()).unwrap();
        let mut app = App::new(vec![]);
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let (tx, _) = mpsc::unbounded_channel();
        let (done, mut finished) = mpsc::unbounded_channel();
        dispatch(
            &w,
            &path,
            &mut app,
            &store,
            "Synthetic startup fixture".into(),
            &tx,
            &done,
        )
        .unwrap()
        .unwrap();
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), finished.recv())
            .await
            .unwrap()
            .unwrap();
        let Outcome::RejectedInput { error, .. } = outcome else {
            panic!("Expected startup error")
        };
        assert!(
            error.contains(program.to_str().unwrap()),
            "Program is missing from diagnostic: {error}"
        );
        assert!(
            error.contains("os error 2"),
            "Underlying cause is missing: {error}"
        );
        assert!(!error.contains("SYNTHETIC_SECRET_DO_NOT_DISPLAY"));
    }
    #[tokio::test]
    async fn rejected_image_input_and_local_commands_preserve_pending_attachments() {
        let dir = tempfile::tempdir().unwrap();
        crate::workspace::atomic_write(&dir.path().join("00_Governance/Project.md"),crate::workspace::note(serde_json::json!({"type":"project","id":"PROJECT-TEST","language":"en","title":"Synthetic"}),"# Synthetic").unwrap().as_bytes()).unwrap();
        let w = Workspace::open(dir.path()).unwrap();
        let path = w.path(".pm-agent/config.toml").unwrap();
        crate::workspace::atomic_write(
            &path,
            br#"
provider = "fixture"
[providers.fixture]
protocol = "chat_completions"
base_url = "http://127.0.0.1:9/v1"
model = "fixture"
"#,
        )
        .unwrap();
        let config = Config::load(&path).unwrap();
        let mut app = App::new(vec![]);
        let mut session = Session::new(&config, "workflow").unwrap();
        session.status = Status::WaitingApproval;
        app.session = Some(session);
        app.attachments
            .push(crate::chat_images::Image::from_rgba(1, 1, &[255; 4]).unwrap());
        let id = app.attachments[0].id.clone();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (done, mut finished) = mpsc::unbounded_channel();
        assert!(
            dispatch(&w, &path, &mut app, &store, "/status".into(), &tx, &done)
                .unwrap()
                .is_none()
        );
        assert_eq!(app.attachments[0].id, id);
        dispatch(
            &w,
            &path,
            &mut app,
            &store,
            "Image draft".into(),
            &tx,
            &done,
        )
        .unwrap()
        .unwrap();
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), finished.recv())
            .await
            .unwrap()
            .unwrap();
        let Outcome::RejectedInput { text, error } = outcome else {
            panic!("Expected rejected input")
        };
        assert_eq!(text, "Image draft");
        assert!(error.contains("pending tool"));
        assert_eq!(app.attachments[0].id, id);
        assert!(
            !std::iter::from_fn(|| rx.try_recv().ok())
                .any(|e| matches!(e, Event::InputAccepted { .. }))
        );
        assert!(!w.root.join("01_Sources/Assets").exists());
    }
    #[test]
    fn goal_commands_persist_operator_scope_and_work_without_starting_mcp() {
        let dir = tempfile::tempdir().unwrap();
        crate::workspace::atomic_write(
            &dir.path().join("00_Governance/Project.md"),
            b"---\ntype: project\ntitle: Synthetic\n---\n# Synthetic\n",
        )
        .unwrap();
        let workspace = Workspace::open(dir.path()).unwrap();
        let config = workspace.path(".pm-agent/config.toml").unwrap();
        crate::workspace::atomic_write(
            &config,
            br#"
provider = "fixture"
[providers.fixture]
protocol = "chat_completions"
base_url = "http://127.0.0.1:9/v1"
model = "fixture"
[mcp.invalid]
transport = "stdio"
command = "this-command-must-not-run"
"#,
        )
        .unwrap();
        let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut app = App::new(vec![]);
        app.session = Some(Session::new(&Config::read(&config).unwrap(), "prd").unwrap());
        app.input.insert("Preserved composer text");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (done, mut finished) = mpsc::unbounded_channel();
        assert!(
            dispatch(
                &workspace,
                &config,
                &mut app,
                &store,
                "/goal set 04_Requirements/My Draft.md --validate | Draft the supplied behavior"
                    .into(),
                &tx,
                &done
            )
            .unwrap()
            .is_none()
        );
        let id = app.session.as_ref().unwrap().id.clone();
        let saved: Session = store.load(&id).unwrap();
        assert_eq!(saved.stage, "prd");
        let saved_goal = saved.goal.unwrap();
        let report = saved_goal.report(&workspace);
        assert_eq!(report.criteria.drafts, ["04_Requirements/My Draft.md"]);
        assert!(report.criteria.require_validation);
        std::fs::remove_file(&config).unwrap();
        assert!(
            dispatch(
                &workspace,
                &config,
                &mut app,
                &store,
                "/goal".into(),
                &tx,
                &done
            )
            .unwrap()
            .is_none()
        );
        assert!(app.output.contains("Draft the supplied behavior"));
        assert!(app.output.contains(&format!("Task {} · Active", report.id)));
        assert_eq!(app.input.text, "Preserved composer text");
        assert!(
            dispatch(
                &workspace,
                &config,
                &mut app,
                &store,
                "/goal clear".into(),
                &tx,
                &done
            )
            .unwrap()
            .is_none()
        );
        assert!(store.load::<Session>(&id).unwrap().goal.is_none());
        assert!(rx.try_recv().is_err() && finished.try_recv().is_err());
    }

    #[test]
    fn budget_query_is_local_and_preserves_chat_input_context_and_session() {
        let dir = tempfile::tempdir().unwrap();
        crate::workspace::atomic_write(&dir.path().join("00_Governance/Project.md"),crate::workspace::note(serde_json::json!({"type":"project","id":"PROJECT-TEST","language":"en","title":"Synthetic"}),"# Synthetic").unwrap().as_bytes()).unwrap();
        let w = Workspace::open(dir.path()).unwrap();
        let path = w.path(".pm-agent/config.toml").unwrap();
        crate::workspace::atomic_write(
            &path,
            br#"
provider = "fixture"
[session_limits]
max_requests = 0
[providers.fixture]
protocol = "chat_completions"
base_url = "http://127.0.0.1:9/v1"
model = ""
[mcp.invalid]
transport = "stdio"
command = "this-command-must-not-run"
"#,
        )
        .unwrap();
        let config = Config::read(&path).unwrap();
        let mut app = App::new(vec![]);
        app.session = Some(Session::new(&config, "prd").unwrap());
        app.input.insert("保留中文草稿");
        app.usage = Some(crate::provider::Usage {
            input_tokens: Some(77),
            output_tokens: None,
            total_tokens: None,
        });
        let session = serde_json::to_value(&app.session).unwrap();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (done, mut finished) = mpsc::unbounded_channel();
        assert!(
            dispatch(&w, &path, &mut app, &store, "/budget ".into(), &tx, &done)
                .unwrap()
                .is_none()
        );
        assert!(app.output.contains("Request limit: not set"));
        assert!(!app.output.contains("limit reached"));
        assert_eq!(app.input.text, "保留中文草稿");
        assert_eq!(app.usage.unwrap().input_tokens, Some(77));
        assert_eq!(serde_json::to_value(&app.session).unwrap(), session);
        assert!(store.sessions().unwrap().is_empty());
        assert!(rx.try_recv().is_err());
        assert!(finished.try_recv().is_err());
    }
    #[tokio::test]
    async fn probe_cancel_and_local_replay_preserve_session_model_and_usage() {
        let dir = tempfile::tempdir().unwrap();
        crate::workspace::atomic_write(&dir.path().join("00_Governance/Project.md"),crate::workspace::note(serde_json::json!({"type":"project","id":"PROJECT-TEST","language":"en","title":"Synthetic"}),"# Synthetic").unwrap().as_bytes()).unwrap();
        let w = Workspace::open(dir.path()).unwrap();
        let config = Config {
            provider: "fixture".into(),
            response_language: None,
            max_steps: 32,
            session_limits: Default::default(),
            providers: std::collections::BTreeMap::from([(
                "fixture".into(),
                crate::config::ProviderConfig {
                    protocol: crate::config::Protocol::ChatCompletions,
                    base_url: "http://127.0.0.1:9/v1".into(),
                    model: "fixture-model".into(),
                    reasoning_effort: None,
                    api_key_env: None,
                    tools: true,
                    request_usage: true,
                    strict_grounding_review: true,
                    require_review_tool: true,
                    timeout_seconds: 1,
                },
            )]),
            mcp: Default::default(),
        };
        let path = w.path(".pm-agent/config.toml").unwrap();
        crate::workspace::atomic_write(&path, toml::to_string(&config).unwrap().as_bytes())
            .unwrap();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut app = App::new(vec![]);
        app.session = Some(Session::new(&config, "prd").unwrap());
        app.model = "current-session-model".into();
        app.usage = Some(crate::provider::Usage {
            input_tokens: Some(123),
            output_tokens: None,
            total_tokens: None,
        });
        app.input.insert("Unsent 中文");
        let before = serde_json::to_value(&app.session).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (done, mut finished) = mpsc::unbounded_channel();
        let cancel = dispatch(&w, &path, &mut app, &store, "/probe".into(), &tx, &done)
            .unwrap()
            .unwrap();
        cancel.cancel();
        let Outcome::Probe(o) = finished.recv().await.unwrap() else {
            panic!("Expected isolated probe observation");
        };
        assert!(o.report.cancelled());
        assert_eq!(o.configuration_matches, Some(true));
        assert!(std::iter::from_fn(|| rx.try_recv().ok()).all(|e| matches!(e, Event::Notice(_))));
        assert!(
            dispatch(
                &w,
                &path,
                &mut app,
                &store,
                "/probe last".into(),
                &tx,
                &done
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(serde_json::to_value(&app.session).unwrap(), before);
        assert_eq!(app.model, "current-session-model");
        assert_eq!(app.usage.unwrap().input_tokens, Some(123));
        assert_eq!(app.input.text, "Unsent 中文");
        assert!(store.sessions().unwrap().is_empty());
    }
    #[test]
    fn project_views_follow_types_and_exclude_templates() {
        let doc = |path: &str, kind: &str| Document {
            path: path.into(),
            title: path.into(),
            kind: kind.into(),
            id: None,
            hash: String::new(),
            metadata: serde_json::json!({"type": kind}),
            body: String::new(),
        };
        let mut app = App::new(vec![
            doc("04_Requirements/discovery/Business.md", "brd"),
            doc("04_Requirements/discovery/Product.md", "prd"),
            doc("04_Requirements/REQ-LOOKUP.md", "requirement"),
            doc("07_Decisions/QUESTION-1.md", "question"),
            doc("80_Templates/Question.md", "question"),
            doc("80_Templates/Requirement.md", "requirement"),
        ]);
        assert_eq!(app.visible().len(), 6);
        app.tab = 1;
        assert_eq!(app.visible()[0].kind, "brd");
        assert_eq!(app.visible().len(), 1);
        app.tab = 2;
        assert_eq!(app.visible().len(), 2);
        assert!(
            app.visible()
                .iter()
                .any(|d| d.path.ends_with("REQ-LOOKUP.md"))
        );
        app.tab = 5;
        assert_eq!(app.visible().len(), 1);
        assert_eq!(app.visible()[0].path, "07_Decisions/QUESTION-1.md");
    }

    #[test]
    fn renders_empty_and_small_terminals_without_panicking() {
        for (width, height) in [(140, 40), (80, 24), (30, 8)] {
            let backend = ratatui::backend::TestBackend::new(width, height);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            let mut app = App::new(vec![]);
            for tab in 0..view::TABS.len() {
                app.tab = tab;
                terminal.draw(|f| app.draw(f)).unwrap();
            }
        }
    }
    #[test]
    fn language_selection_is_local_and_requires_a_new_session() {
        let dir = tempfile::tempdir().unwrap();
        crate::workspace::atomic_write(&dir.path().join("00_Governance/Project.md"), crate::workspace::note(serde_json::json!({"type":"project","id":"PROJECT-TEST","language":"en","title":"Synthetic"}), "# Synthetic").unwrap().as_bytes()).unwrap();
        let w = Workspace::open(dir.path()).unwrap();
        let path = w.path(".pm-agent/config.toml").unwrap();
        crate::workspace::atomic_write(
            &path,
            br#"provider = "fixture"
response_language = "ja-JP"
[providers.fixture]
protocol = "chat_completions"
base_url = "http://127.0.0.1:9/v1"
model = "fixture"
"#,
        )
        .unwrap();
        let config = Config::load(&path).unwrap();
        let mut app = App::new(vec![]);
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let (tx, mut events) = mpsc::unbounded_channel();
        let (done, mut outcomes) = mpsc::unbounded_channel();
        dispatch(
            &w,
            &path,
            &mut app,
            &store,
            "/language zh-TW".into(),
            &tx,
            &done,
        )
        .unwrap();
        assert_eq!(app.response_language, Some(Some("zh-TW".into())));
        assert!(
            dispatch(
                &w,
                &path,
                &mut app,
                &store,
                "/language en bad".into(),
                &tx,
                &done
            )
            .is_err()
        );
        assert_eq!(app.response_language, Some(Some("zh-TW".into())));
        app.session = Some(Session::new(&config, "workflow").unwrap());
        assert!(
            dispatch(
                &w,
                &path,
                &mut app,
                &store,
                "/language en".into(),
                &tx,
                &done
            )
            .is_err()
        );
        assert_eq!(
            app.session.as_ref().unwrap().response_language.as_deref(),
            Some("ja-JP")
        );
        dispatch(&w, &path, &mut app, &store, "/new".into(), &tx, &done).unwrap();
        assert_eq!(app.response_language, Some(Some("zh-TW".into())));
        dispatch(
            &w,
            &path,
            &mut app,
            &store,
            "/language auto".into(),
            &tx,
            &done,
        )
        .unwrap();
        assert_eq!(app.response_language, Some(None));
        assert_eq!(
            Config::read(&path).unwrap().response_language.as_deref(),
            Some("ja-JP")
        );
        assert!(events.try_recv().is_err());
        assert!(outcomes.try_recv().is_err());
    }
}
