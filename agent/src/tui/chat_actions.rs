//! Local interactions never pass through the slash composer.
use super::{App, Command, Session, Status, Store, Workspace, editor::Editor};
use crate::{
    clarification::{correction, force_withdrawal},
    runtime::{Action as Reply, InteractionKind, Response},
};
use anyhow::{Context, Result, ensure};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout},
    widgets::{Block, Borders, Paragraph, Wrap},
};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Round(&'static str),
    Withdraw(Option<String>),
    Edit(String),
    Review(String, String),
    Save(String),
    Recover(String),
    Record(String, String),
    Discard(String),
}
pub fn menu(w: &Workspace, app: &mut App) -> Result<()> {
    ensure!(!app.busy, "Wait for Chat");
    let s = app
        .session
        .as_ref()
        .filter(|s| s.is_chat())
        .context("Resume Chat")?;
    let mut rows = vec![];
    if let Some(i) = s.interaction() {
        match i.kind {
            InteractionKind::RequestInput => rows.extend([
                (msg!(view.open_form).into(), Action::Round("answer")),
                (
                    msg!(answer_form.export_path).into(),
                    Action::Round("export"),
                ),
                (
                    msg!(answer_form.import_path).into(),
                    Action::Round("import"),
                ),
                (
                    msg!(view.stage_withdrawal).into(),
                    Action::Round("withdraw"),
                ),
            ]),
            InteractionKind::Recovery => rows.push((
                if s.status == Status::NeedsReconciliation {
                    msg!(view.inspect_operation)
                } else {
                    msg!(view.discard_queue)
                }
                .into(),
                Action::Recover(i.id),
            )),
            InteractionKind::RequestConfirmation => return Ok(()),
        }
    } else if s.pending.is_empty() {
        for q in &s.questions {
            if let Ok(d) = crate::records::read(w, &q.path)
                && d.metadata["workflow_status"] == "open"
                && d.metadata["session_id"] == s.id
            {
                if s.private_answer(&d).is_some() {
                    rows.push((
                        format!("{} · {}", msg!(view.change_capture), q.question),
                        Action::Edit(q.path.clone()),
                    ));
                }
                rows.push((
                    format!("{} · {}", msg!(view.withdraw_one), q.question),
                    Action::Withdraw(Some(q.path.clone())),
                ));
            }
        }
        rows.push((msg!(view.withdraw_session).into(), Action::Withdraw(None)));
    }
    if !rows.is_empty() {
        app.chat_menu(rows);
    }
    Ok(())
}
pub fn restore(app: &mut App) {
    if let Some(s) = app.session.as_ref()
        && let Some(i) = s.interaction()
        && i.kind == InteractionKind::Recovery
    {
        let observe = s.status == Status::NeedsReconciliation;
        let title = if observe {
            msg!(view.inspect_operation)
        } else {
            msg!(view.discard_review)
        };
        let action = if observe {
            Action::Record(i.id, String::new())
        } else {
            Action::Discard(i.id)
        };
        app.chat_editor = Some(Prompt::new(
            format!(
                "{title}\n{}\n{}",
                i.operation_id,
                serde_json::to_string_pretty(&s.pending).unwrap_or_default()
            ),
            action,
        ));
    }
}
pub fn apply(
    w: &Workspace,
    store: &Store,
    app: &mut App,
    action: Action,
) -> Result<Option<super::Action>> {
    ensure!(!app.busy, "Wait for Chat");
    let current = app
        .session
        .as_ref()
        .filter(|s| s.is_chat())
        .context("Resume Chat")?;
    let mut s: Session = store.load(&current.id)?;
    s.inspect_interruption(store)?;
    match action {
        Action::Round(kind) => {
            super::open_round(w, store, app)?;
            app.answer_form.as_mut().context("Open F12")?.manage(kind);
        }
        Action::Withdraw(Some(path)) => {
            app.confirm_force_withdrawal(force_withdrawal::Review::open(w, &path)?)
        }
        Action::Withdraw(None) => app.confirm_force_withdraw_session(
            force_withdrawal::SessionReview::open(w, store, &s.id)?,
        ),
        Action::Edit(path) => {
            let doc = crate::records::read(w, &path)?;
            let (_, a) = s.private_answer(&doc).context("No current answer")?;
            app.chat_editor = Some(Prompt::new(
                format!("{}\n{}\n{}", path, doc.body, a["answer"]),
                Action::Review(path, String::new()),
            ));
        }
        Action::Review(path, text) => {
            let review = correction::Review::open(w, &s, &path, &text)?;
            let preview = format!(
                "{}\n{}\n{}\n{}\n{}\n{}\n{}",
                path,
                crate::records::read(w, &path)?.body,
                msg!(view.private_reply),
                review.previous,
                review.replacement,
                msg!(view.impacted_drafts),
                review
                    .impacted
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            app.chat_editor = Some(Prompt::new(preview, Action::Save(review.token()?)));
            app.answer_correction = Some(review);
        }
        Action::Save(token) => {
            app.answer_correction
                .take()
                .context("Review the answer first")?
                .apply(w, &mut s, store, &token)?;
            app.finish_session(s);
            app.notice(msg!(tui.corrected_the_selected_answer_the_question));
        }
        Action::Recover(id) => {
            s.verify_interaction(&id, InteractionKind::Recovery)?;
            restore(app);
        }
        Action::Record(id, outcome) => {
            s.check_response(Response {
                id,
                response: Reply::Reconcile {
                    outcome: outcome.clone(),
                },
            })?;
            if s.discard_after_reconcile.is_some() {
                crate::approval::reconcile_before_discard(w, store, &mut s, &outcome)?;
                app.finish_session(s);
            } else {
                app.session = Some(s);
                return Ok(Some(super::Action::Reconcile(outcome)));
            }
        }
        Action::Discard(id) => {
            s.check_response(Response {
                id,
                response: Reply::Discard {},
            })?;
            app.finish_session(crate::approval::discard_idle_session(w, store, &s.id)?);
            restore(app);
        }
    }
    Ok(None)
}

pub struct Prompt {
    body: String,
    action: Action,
    input: Editor,
    scroll: u16,
    pub closed: bool,
}
impl Prompt {
    fn new(body: String, action: Action) -> Self {
        Self {
            body,
            action,
            input: Editor::default(),
            scroll: 0,
            closed: false,
        }
    }
    fn editable(&self) -> bool {
        matches!(self.action, Action::Review(..) | Action::Record(..))
    }
    pub fn event(&mut self, event: Event) -> Command {
        match event {
            Event::Paste(s) if self.editable() => self.input.insert(&s),
            Event::Key(k) if k.kind == KeyEventKind::Press => match k.code {
                KeyCode::Esc => self.closed = true,
                KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(5),
                KeyCode::PageDown => self.scroll = self.scroll.saturating_add(5),
                KeyCode::Char('s') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    if let Action::Review(_, text) | Action::Record(_, text) = &mut self.action {
                        if self.input.text.trim().is_empty() {
                            return Command::None;
                        }
                        text.clone_from(&self.input.text);
                    }
                    self.closed = true;
                    return Command::ChatAction(self.action.clone());
                }
                _ if self.editable() => self.input.key(k),
                _ => {}
            },
            _ => {}
        }
        Command::None
    }
    pub fn draw(&self, f: &mut ratatui::Frame) {
        let [body, input] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(if self.editable() { 5 } else { 2 }),
        ])
        .areas(f.area());
        f.render_widget(
            Paragraph::new(self.body.as_str())
                .wrap(Wrap { trim: false })
                .scroll((self.scroll, 0)),
            body,
        );
        let block = Block::default().borders(Borders::ALL).title(
            if matches!(self.action, Action::Review(..)) {
                msg!(view.editor_keys)
            } else {
                msg!(view.editor_confirm)
            },
        );
        let area = block.inner(input);
        let (rows, (y, x)) = self.input.rows(area.width.max(1) as usize);
        let offset = (y + 1).saturating_sub(area.height as usize);
        f.render_widget(
            Paragraph::new(rows.join("\n"))
                .block(block)
                .scroll((offset as u16, 0)),
            input,
        );
        if self.editable() && !area.is_empty() {
            f.set_cursor_position((area.x + x as u16, area.y + (y - offset) as u16));
        }
    }
}
