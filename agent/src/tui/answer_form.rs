//! A session-local draft for the current clarification round.
use super::selection::Selection;
use super::{editor::Editor, markdown, questionnaire, view::Command};
use crate::{
    records,
    runtime::{RoundReply, Session},
    workspace::{Document, Workspace},
};
use anyhow::{Result, ensure};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use std::time::{Duration, Instant};

fn label(chinese: bool, english: &'static str, traditional: &'static str) -> &'static str {
    if chinese { traditional } else { english }
}

struct Item {
    doc: Document,
    editor: Editor,
    disposition: Disposition,
    choices: Vec<String>,
    imported: Option<ImportedReply>,
    version_changed: bool,
}

struct ImportedReply {
    reason: &'static str,
    edited_prompt: Option<String>,
    answer: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Disposition {
    Answer,
    Selection(usize),
    Defer,
    Withdraw,
}

impl Item {
    fn needs_review(&self) -> bool {
        self.version_changed || self.imported.is_some()
    }

    fn toggle(&mut self, disposition: Disposition) {
        self.disposition = if self.disposition == disposition {
            Disposition::Answer
        } else {
            disposition
        };
    }

    fn set_answer(&mut self, answer: String) {
        self.editor = Editor {
            cursor: answer.len(),
            text: answer,
        };
        self.disposition = Disposition::Answer;
    }

    fn defer_if_unanswered(&mut self) {
        if self.imported.is_none()
            && self.disposition == Disposition::Answer
            && self.editor.text.trim().is_empty()
        {
            self.disposition = Disposition::Defer;
        }
    }
}

#[derive(Default)]
struct BodyView {
    area: Rect,
    rendered: markdown::Rendered,
    drag_started: bool,
    selection: Option<Selection>,
    last_click: Option<(Position, Instant)>,
    copied: Option<String>,
}

impl BodyView {
    fn word_at(&self, row: usize, column: usize) -> Option<String> {
        let line = Editor {
            text: self.rendered.lines.get(row)?.to_string(),
            cursor: 0,
        };
        let cell = line.cell(usize::from(self.area.width), 0, column);
        if cell.glyph.is_empty() {
            return None;
        }
        let mut first = row;
        while first > 0 && self.rendered.separator_after(first - 1) != "\n" {
            first -= 1;
        }
        let mut text = String::new();
        for at in first..row {
            text.push_str(&self.rendered.lines[at].to_string());
            text.push_str(self.rendered.separator_after(at));
        }
        let offset = text.len() + cell.glyph.start;
        text.push_str(&line.text);
        let mut at = row;
        while at + 1 < self.rendered.lines.len() && self.rendered.separator_after(at) != "\n" {
            text.push_str(self.rendered.separator_after(at));
            at += 1;
            text.push_str(&self.rendered.lines[at].to_string());
        }
        let editor = Editor { text, cursor: 0 };
        let range = editor.unit_at(offset)?;
        Some(editor.text[range].to_owned())
    }

    fn mouse(&mut self, m: crossterm::event::MouseEvent, scroll: usize, source: &str) -> Command {
        let point = Position::new(m.column, m.row);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) if self.area.contains(point) => {
                self.selection = Some(Selection::new(self.area, point));
                self.copied = None;
                self.drag_started = false;
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(s) = &mut self.selection {
                    self.drag_started = true;
                    s.update(point);
                    self.last_click = None;
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let Some(mut selection) = self.selection.take() else {
                    return Command::None;
                };
                selection.update(point);
                if let Some(text) = selection.text(&self.rendered, scroll) {
                    self.copied = Some(text.clone());
                    return Command::CopyText(text);
                }
                if self.drag_started {
                    return Command::None;
                }
                let Some(row) = selection.clicked_row() else {
                    return Command::None;
                };
                let row = row + scroll;
                let col = usize::from(point.x - self.area.x);
                let double = self
                    .last_click
                    .is_some_and(|(p, t)| p == point && t.elapsed() < Duration::from_millis(450));
                self.last_click = Some((point, Instant::now()));
                if double && let Some(text) = self.word_at(row, col) {
                    self.copied = Some(text.clone());
                    return Command::CopyText(text);
                }
                if let Some(target) = self.rendered.link_at(row, col) {
                    return Command::OpenProjectLink {
                        target: target.to_owned(),
                        source: Some(source.to_owned()),
                    };
                }
            }
            _ => {}
        }
        Command::None
    }
}

pub(super) struct AnswerForm {
    body_view: BodyView,
    answer_area: Rect,
    answer_offset: usize,
    pub interaction_id: Option<String>,
    session: String,
    items: Vec<Item>,
    index: usize,
    pub visible: bool,
    scroll: u16,
    pub message: String,
    pub chinese: bool,
    pub work_scope: Option<(String, bool)>,
    file_prompt: Option<(&'static str, Editor)>,
    refresh_error: Option<String>,
}
impl AnswerForm {
    pub fn load(w: &Workspace, session: &Session, old: &mut Option<Self>) -> Result<Self> {
        let docs = Self::read_round(w, session)?;
        let chinese = questionnaire::uses_chinese(w, session.response_language.as_deref())?;
        let mut form = old
            .take()
            .filter(|f| {
                f.session == session.id && f.interaction_id == session.interaction().map(|i| i.id)
            })
            .unwrap_or_else(|| Self {
                body_view: BodyView::default(),
                answer_area: Rect::default(),
                answer_offset: 0,
                interaction_id: session.interaction().map(|i| i.id),
                session: session.id.clone(),
                items: vec![],
                index: 0,
                visible: true,
                scroll: 0,
                message: String::new(),
                chinese,
                work_scope: None,
                file_prompt: None,
                refresh_error: None,
            });
        form.chinese = chinese;
        form.update_documents(docs, session);
        form.refresh_error = None;
        form.visible = true;
        Ok(form)
    }

    fn read_round(w: &Workspace, session: &Session) -> Result<Vec<Document>> {
        let docs = session
            .round_questions()
            .map(|q| records::read(w, &q.path))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            !docs.is_empty(),
            msg!(answer_form.no_current_questions_to_answer)
        );
        Ok(docs)
    }

    pub fn refresh(&mut self, w: &Workspace, session: &Session) -> Result<()> {
        ensure!(
            self.session == session.id,
            msg!(answer_form.this_form_belongs_to_another_session)
        );
        self.update_documents(Self::read_round(w, session)?, session);
        self.refresh_error = None;
        Ok(())
    }

    pub fn set_refresh_error(&mut self, message: &str) {
        self.refresh_error = Some(message.into());
    }

    pub fn refresh_unavailable(&self) -> bool {
        self.refresh_error.is_some()
    }

    fn update_documents(&mut self, docs: Vec<Document>, session: &Session) {
        fn version(doc: &Document) -> (&str, &str) {
            (&doc.path, &doc.hash)
        }
        if self.documents().map(version).eq(docs.iter().map(version)) {
            return;
        }
        let selected = self.items.get(self.index).map(|item| &item.doc);
        let index = selected
            .and_then(|selected| docs.iter().position(|doc| doc.path == selected.path))
            .unwrap_or(0);
        if selected.is_none_or(|doc| version(doc) != version(&docs[index])) {
            self.scroll = 0;
            self.body_view = BodyView::default();
        }
        let mut previous = std::mem::take(&mut self.items);
        self.items = docs
            .into_iter()
            .map(|doc| {
                if let Some(i) = previous.iter().position(|item| item.doc.path == doc.path) {
                    let mut item = previous.remove(i);
                    item.version_changed |= item.doc.hash != doc.hash;
                    item.doc = doc;
                    return item;
                }
                Item {
                    choices: session.answer_choices(&doc.path),
                    doc,
                    editor: Editor::default(),
                    disposition: Disposition::Answer,
                    imported: None,
                    version_changed: false,
                }
            })
            .collect();
        self.index = index;
        self.message.clear();
    }

    pub fn documents(&self) -> impl Iterator<Item = &Document> {
        self.items.iter().map(|item| &item.doc)
    }

    pub fn import_questionnaire(&mut self, mut file: questionnaire::Questionnaire) -> Result<()> {
        let keys = self.documents().map(questionnaire::key).collect::<Vec<_>>();
        ensure!(
            keys.iter().collect::<std::collections::BTreeSet<_>>().len() == keys.len(),
            msg!(answer_form.the_current_round_has_duplicate_question)
        );
        ensure!(
            keys.iter().any(|key| file.replies.contains_key(key)),
            msg!(answer_form.the_questionnaire_has_no_questions_from)
        );

        let mut staged = 0;
        for (item, key) in self.items.iter_mut().zip(keys) {
            let Some(reply) = file.replies.remove(&key) else {
                item.defer_if_unanswered();
                continue;
            };

            let prompt_changed = reply.prompt != questionnaire::prompt(&item.doc).trim();
            let answer = (!reply.answer.trim().is_empty()).then_some(reply.answer);
            let reason = if prompt_changed || reply.version != item.doc.hash {
                Some(label(
                    self.chinese,
                    msg!(answer_form.question_changed),
                    msg!(zh_tw.answer_form.question_changed),
                ))
            } else if answer.is_some() && item.disposition == Disposition::Withdraw {
                Some(label(
                    self.chinese,
                    msg!(answer_form.marked_for_withdrawal),
                    msg!(zh_tw.answer_form.marked_for_withdrawal),
                ))
            } else if answer.as_ref().is_some_and(|imported| {
                !item.editor.text.trim().is_empty() && &item.editor.text != imported
            }) {
                Some(label(
                    self.chinese,
                    msg!(answer_form.unsent_answer),
                    msg!(zh_tw.answer_form.unsent_answer),
                ))
            } else {
                None
            };
            if let Some(reason) = reason {
                item.imported = Some(ImportedReply {
                    reason,
                    edited_prompt: prompt_changed.then_some(reply.prompt),
                    answer,
                });
            } else if let Some(answer) = answer {
                item.imported = None;
                item.set_answer(answer);
                staged += usize::from(!item.needs_review());
            } else {
                item.defer_if_unanswered();
            }
        }

        let review = self.items.iter().filter(|item| item.needs_review()).count();
        self.index = self.items.iter().position(Item::needs_review).unwrap_or(0);
        self.scroll = 0;
        let outside = file.replies.len();
        self.message = if self.chinese {
            format!(
                msg!(fmt zh_tw.answer_form.staged),
                staged = staged,
                review = review,
                outside = outside
            )
        } else {
            format!(
                msg!(fmt answer_form.staged),
                staged = staged,
                review = review,
                outside = outside
            )
        };
        Ok(())
    }

    pub(super) fn manage(&mut self, action: &'static str) {
        self.visible = true;
        match action {
            "export" | "import" => self.file_prompt = Some((action, Editor::default())),
            "withdraw" => {
                for item in &mut self.items {
                    item.disposition = Disposition::Withdraw;
                }
            }
            _ => {}
        }
    }
    pub fn event(&mut self, event: Event) -> Command {
        if matches!(event, Event::Key(_) | Event::Paste(_)) {
            self.message.clear();
        }
        if let Some((_, eligible)) = &self.work_scope {
            if let Event::Key(k) = event
                && k.kind == KeyEventKind::Press
            {
                match k.code {
                    KeyCode::Enter if *eligible => {
                        self.work_scope = None;
                        self.visible = false;
                        return Command::Submit("/continue-independent".into());
                    }
                    KeyCode::Esc => self.work_scope = None,
                    KeyCode::PageDown => self.scroll = self.scroll.saturating_add(5),
                    KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(5),
                    _ => {}
                }
            }
            return Command::None;
        }
        if let Some((action, path)) = &mut self.file_prompt {
            match event {
                Event::Key(k) if k.kind != KeyEventKind::Release => match k.code {
                    KeyCode::Esc => self.file_prompt = None,
                    KeyCode::Enter if !path.text.trim().is_empty() => {
                        let command = Command::Questionnaire(action, path.take());
                        self.file_prompt = None;
                        return command;
                    }
                    KeyCode::Enter => {}
                    _ => path.key(k),
                },
                Event::Paste(text) => path.insert(text.trim()),
                _ => {}
            }
            return Command::None;
        }
        if let Event::Mouse(m) = event {
            if matches!(
                m.kind,
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
            ) {
                if self.body_view.area.contains(Position::new(m.column, m.row)) {
                    self.body_view.selection = None;
                    self.scroll = if m.kind == MouseEventKind::ScrollDown {
                        self.scroll.saturating_add(3)
                    } else {
                        self.scroll.saturating_sub(3)
                    };
                }
                return Command::None;
            }
            let area = self.answer_area;
            if m.kind == MouseEventKind::Down(MouseButton::Left)
                && area.contains(Position::new(m.column, m.row))
            {
                self.body_view.copied = None;
                self.body_view.last_click = None;
                self.body_view.selection = None;
                let item = &mut self.items[self.index];
                if item.disposition == Disposition::Answer {
                    item.editor.click(
                        area.width as usize,
                        self.answer_offset + usize::from(m.row - area.y),
                        usize::from(m.column - area.x),
                    );
                }
                return Command::None;
            }
            return self
                .body_view
                .mouse(m, self.scroll as usize, &self.items[self.index].doc.path);
        }
        if matches!(event, Event::Key(k) if k.code == KeyCode::Char('c') && k.modifiers == KeyModifiers::CONTROL)
            && let Some(text) = &self.body_view.copied
        {
            return Command::CopyText(text.clone());
        }
        self.body_view.selection = None;
        self.body_view.last_click = None;
        self.body_view.copied = None;
        let count = self.items.len();
        let item = &mut self.items[self.index];
        match event {
            Event::Paste(text) => {
                item.disposition = Disposition::Answer;
                item.editor.insert(&text);
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                match (k.code, k.modifiers.contains(KeyModifiers::CONTROL)) {
                    (KeyCode::F(8), _)
                        if !item.choices.is_empty() && k.kind == KeyEventKind::Press =>
                    {
                        item.disposition = match item.disposition {
                            Disposition::Selection(i) if i + 1 < item.choices.len() => {
                                Disposition::Selection(i + 1)
                            }
                            Disposition::Selection(_) => Disposition::Answer,
                            _ => Disposition::Selection(0),
                        };
                    }
                    (KeyCode::F(7), _) if self.interaction_id.is_some() => {
                        self.visible = false;
                        return Command::ManageChat;
                    }
                    (KeyCode::F(7), _) => {
                        self.scroll = 0;
                        return Command::Submit("/work-scope".into());
                    }
                    (KeyCode::F(n @ (5 | 6)), _) if k.kind == KeyEventKind::Press => {
                        self.file_prompt =
                            Some((if n == 5 { "export" } else { "import" }, Editor::default()));
                    }
                    (KeyCode::Esc, _) => self.visible = false,
                    (KeyCode::Tab, _) => {
                        self.index = (self.index + 1) % count;
                        self.scroll = 0;
                    }
                    (KeyCode::BackTab, _) => {
                        self.index = (self.index + count - 1) % count;
                        self.scroll = 0;
                    }
                    (KeyCode::PageDown, _) => self.scroll = self.scroll.saturating_add(3),
                    (KeyCode::PageUp, _) => self.scroll = self.scroll.saturating_sub(3),
                    (KeyCode::Char('d'), true) if k.kind == KeyEventKind::Press => {
                        let had_import = item.imported.take().is_some();
                        if std::mem::take(&mut item.version_changed) || had_import {
                            item.disposition = Disposition::Defer;
                        } else {
                            item.toggle(Disposition::Defer);
                        }
                    }
                    (KeyCode::Char('y'), true) if k.kind == KeyEventKind::Press => {
                        if let Some(imported) = item.imported.as_mut()
                            && let Some(answer) = imported.answer.take()
                        {
                            item.imported = None;
                            item.version_changed = false;
                            item.set_answer(answer);
                        }
                    }
                    (KeyCode::Char('k'), true) if k.kind == KeyEventKind::Press => {
                        item.version_changed = false;
                        if item.imported.take().is_some() {
                            item.defer_if_unanswered();
                        }
                    }
                    (KeyCode::Char('u'), true) if k.kind == KeyEventKind::Press => {
                        item.toggle(Disposition::Withdraw)
                    }
                    (KeyCode::Char('r'), true) => {
                        if let Some(s) = item.doc.metadata["suggestion"].as_str() {
                            item.disposition = Disposition::Answer;
                            item.editor.clear();
                            item.editor.insert(s);
                        }
                    }
                    (KeyCode::Char('s'), true) => {
                        if self.refresh_error.is_some() {
                            return Command::None;
                        }
                        if let Some(i) = self.items.iter().position(Item::needs_review) {
                            self.index = i;
                            self.scroll = 0;
                            self.message = if self.items[i].version_changed {
                                label(
                                    self.chinese,
                                    msg!(answer_form.review_update_required),
                                    msg!(zh_tw.answer_form.review_update_required),
                                )
                            } else {
                                label(
                                    self.chinese,
                                    msg!(answer_form.review_import_required),
                                    msg!(zh_tw.answer_form.review_import_required),
                                )
                            }
                            .into();
                        } else if let Some(i) = self.items.iter().position(|x| {
                            x.disposition == Disposition::Answer && x.editor.text.trim().is_empty()
                        }) {
                            self.index = i;
                            self.scroll = 0;
                            self.message = label(
                                self.chinese,
                                msg!(answer_form.choose_disposition),
                                msg!(zh_tw.answer_form.choose_disposition),
                            )
                            .into();
                        } else {
                            return Command::SendRound(
                                self.items
                                    .iter()
                                    .map(|x| RoundReply {
                                        path: x.doc.path.clone(),
                                        hash: x.doc.hash.clone(),
                                        answer: match x.disposition {
                                            Disposition::Selection(index) => {
                                                Some(x.choices[index].clone())
                                            }
                                            Disposition::Answer => Some(x.editor.text.clone()),
                                            _ => None,
                                        },
                                        selection: if let Disposition::Selection(index) =
                                            x.disposition
                                        {
                                            Some(index)
                                        } else {
                                            None
                                        },
                                        withdraw: x.disposition == Disposition::Withdraw,
                                    })
                                    .collect(),
                            );
                        }
                    }
                    _ => {
                        if item.disposition == Disposition::Answer {
                            item.editor.key(k);
                        }
                    }
                }
            }
            _ => {}
        }
        Command::None
    }
    pub fn draw(&mut self, f: &mut ratatui::Frame, pane: Rect, focused: bool) {
        if let Some((text, eligible)) = &self.work_scope {
            let title = if *eligible {
                msg!(answer_form.enter_continue_only_unaffected_work_esc)
            } else {
                msg!(answer_form.work_scope_esc_return_pgup_pgdn)
            };
            let block = Block::default().borders(Borders::ALL).title(title);
            let area = block.inner(pane);
            let body = Paragraph::new(text.as_str()).wrap(Wrap { trim: false });
            self.scroll = self.scroll.min(
                body.line_count(area.width)
                    .saturating_sub(area.height as usize) as u16,
            );
            f.render_widget(block, pane);
            f.render_widget(body.scroll((self.scroll, 0)), area);
            return;
        }
        if let Some((action, path)) = &self.file_prompt {
            let title = match (*action, self.chinese) {
                ("export", true) => msg!(zh_tw.answer_form.export_path),
                ("import", true) => msg!(zh_tw.answer_form.import_path),
                ("export", _) => msg!(answer_form.export_path),
                _ => msg!(answer_form.import_path),
            };
            let block = Block::default().borders(Borders::ALL).title(title);
            let area = block.inner(pane);
            f.render_widget(block, pane);
            let (rows, (y, x)) = path.rows(area.width.max(1) as usize);
            let hint = if self.chinese {
                msg!(zh_tw.answer_form.path_hint)
            } else {
                msg!(answer_form.path_hint)
            };
            f.render_widget(Paragraph::new(format!("{hint}\n{}", rows.join("\n"))), area);
            if focused && x < area.width as usize && y + 1 < area.height as usize {
                f.set_cursor_position((area.x + x as u16, area.y + y as u16 + 1));
            }
            return;
        }
        let item = &self.items[self.index];
        let changed = self
            .items
            .iter()
            .filter(|item| item.version_changed)
            .count();
        let review = if self.refresh_error.is_some() {
            msg!(answer_form.refresh_unavailable).into()
        } else if changed > 0 {
            format!(msg!(fmt answer_form.updated), changed = changed)
        } else {
            String::new()
        };
        let block = Block::default().borders(Borders::ALL).title(format!(
            msg!(fmt answer_form.clarification),
            self.index + 1,
            self.items.len(),
            review = review
        ));
        let block = if pane.width < f.area().width {
            block.title_bottom(label(
                self.chinese,
                msg!(answer_form.f3_switch_pane),
                msg!(zh_tw.answer_form.switch_pane),
            ))
        } else {
            block
        };
        let inner = block.inner(pane);
        f.render_widget(block, pane);
        let keys = match (&item.imported, item.version_changed) {
            (Some(review), _) if review.answer.is_some() => {
                msg!(answer_form.switch_pane)
            }
            (Some(_), _) => {
                msg!(answer_form.accept_import)
            }
            (None, true) => {
                msg!(answer_form.keep_choice)
            }
            (None, false) => {
                msg!(answer_form.confirm_choice)
            }
        };
        let (mut review_count, mut staged, mut blank) = (0, 0, 0);
        for item in &self.items {
            if item.needs_review() {
                review_count += 1;
                continue;
            }
            match item.disposition {
                Disposition::Selection(_) => staged += 1,
                Disposition::Answer if !item.editor.text.trim().is_empty() => staged += 1,
                Disposition::Answer | Disposition::Defer => blank += 1,
                Disposition::Withdraw => {}
            }
        }
        let keys = if self.chinese {
            let choices = match (&item.imported, item.version_changed) {
                (Some(review), _) if review.answer.is_some() => {
                    msg!(zh_tw.answer_form.accept_import)
                }
                (Some(_), _) | (_, true) => msg!(zh_tw.answer_form.confirm_choice),
                _ => {
                    msg!(zh_tw.answer_form.defer)
                }
            };
            format!(
                msg!(fmt zh_tw.answer_form.controls),
                choices = choices,
                review_count = review_count,
                staged = staged,
                blank = blank
            )
        } else {
            format!(
                msg!(fmt answer_form.defer),
                keys = keys,
                review_count = review_count,
                staged = staged,
                blank = blank
            )
        };
        let keys = if item.choices.is_empty() {
            keys
        } else {
            format!(
                "{} · {keys}",
                label(
                    self.chinese,
                    msg!(answer_form.choose_option),
                    msg!(zh_tw.answer_form.choose_option)
                )
            )
        };
        let key_rows = Paragraph::new(keys).wrap(Wrap { trim: true });
        let feedback_text = self.refresh_error.as_deref().unwrap_or(&self.message);
        let [context, answer, feedback, keys] = Layout::vertical([
            Constraint::Fill(2),
            Constraint::Fill(1),
            Constraint::Length(u16::from(!feedback_text.is_empty())),
            Constraint::Length(key_rows.line_count(inner.width) as u16),
        ])
        .areas(inner);
        let mut body = String::new();
        if let Some(imported) = &item.imported {
            body.push_str(&format!(
                "## {}\n\n{}\n\n{}\n\n",
                label(
                    self.chinese,
                    msg!(answer_form.controls),
                    msg!(zh_tw.answer_form.import_review)
                ),
                imported.reason,
                imported.answer.as_deref().unwrap_or(label(
                    self.chinese,
                    msg!(answer_form.import_review),
                    msg!(zh_tw.answer_form.import_blank)
                ))
            ));
            if let Some(prompt) = &imported.edited_prompt {
                body.push_str(&format!(
                    "## {}\n\n{prompt}\n\n",
                    label(
                        self.chinese,
                        msg!(answer_form.import_blank),
                        msg!(zh_tw.answer_form.import_question)
                    )
                ));
            }
            body.push_str(label(
                self.chinese,
                msg!(answer_form.import_question),
                msg!(zh_tw.answer_form.current_question),
            ));
        } else if item.version_changed {
            body.push_str(label(
                self.chinese,
                msg!(answer_form.updated_question),
                msg!(zh_tw.answer_form.updated_question),
            ));
        }
        if item.version_changed {
            let scope = item.doc.metadata["blocking_scope"]
                .as_str()
                .unwrap_or("unrecorded");
            body.push_str(&format!(msg!(fmt answer_form.scope), scope = scope));
            for (key, label) in [
                ("affected_ids", msg!(answer_form.records)),
                ("affected_paths", msg!(answer_form.paths)),
            ] {
                let values = item.doc.metadata[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>();
                if !values.is_empty() {
                    body.push_str(&format!("{label} · {}\n\n", values.join(", ")));
                }
            }
        }
        body.push_str(item.doc.body.trim());
        if let Some(s) = item.doc.metadata["suggestion"].as_str() {
            body.push_str(&format!(
                "\n\n{}\n{s}",
                label(
                    self.chinese,
                    msg!(answer_form.suggestion),
                    msg!(zh_tw.answer_form.suggestion)
                )
            ));
        }
        if self.body_view.area != context {
            self.body_view.selection = None;
        }
        self.body_view.area = context;
        self.body_view.rendered = markdown::render(&body, usize::from(context.width.max(1)));
        let lines = &self.body_view.rendered.lines;
        self.scroll = self.scroll.min(
            lines
                .len()
                .saturating_sub(context.height as usize)
                .min(u16::MAX as usize) as u16,
        );
        f.render_widget(
            Paragraph::new(lines.clone()).scroll((self.scroll, 0)),
            context,
        );
        if let Some(s) = &self.body_view.selection {
            s.paint(
                &self.body_view.rendered,
                self.scroll as usize,
                f.buffer_mut(),
            );
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .title(match item.disposition {
                Disposition::Selection(_) => label(
                    self.chinese,
                    msg!(answer_form.selected_option),
                    msg!(zh_tw.answer_form.selected_option),
                ),
                Disposition::Answer => label(
                    self.chinese,
                    msg!(answer_form.your_answer),
                    msg!(zh_tw.answer_form.your_answer),
                ),
                Disposition::Defer => {
                    label(self.chinese, msg!(tui.pending), msg!(zh_tw.tui.pending))
                }
                Disposition::Withdraw => label(
                    self.chinese,
                    msg!(answer_form.withdraw),
                    msg!(zh_tw.answer_form.withdraw),
                ),
            });
        let area = block.inner(answer);
        self.answer_area = area;
        f.render_widget(block, answer);
        if let Disposition::Selection(index) = item.disposition {
            f.render_widget(
                Paragraph::new(item.choices[index].as_str()).wrap(Wrap { trim: false }),
                area,
            );
        } else if item.disposition == Disposition::Answer && !area.is_empty() {
            let (rows, (y, x)) = item.editor.rows(area.width as usize);
            let offset = (y + 1).saturating_sub(area.height as usize);
            self.answer_offset = offset;
            f.render_widget(Paragraph::new(rows[offset..].join("\n")), area);
            if focused {
                f.set_cursor_position((area.x + x as u16, area.y + (y - offset) as u16));
            }
        }
        f.render_widget(Paragraph::new(feedback_text), feedback);
        f.render_widget(key_rows, keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::Protocol,
        runtime::Question,
        session_contract::{config, fixture},
        workspace::{atomic_write, note},
    };
    use crossterm::event::KeyEvent;
    use serde_json::json;

    #[test]
    fn body_selection_uses_rendered_wrapping_and_word_copy() {
        use crossterm::event::MouseEvent;
        let mut view = BodyView {
            area: Rect::new(3, 5, 10, 3),
            rendered: markdown::render("Intro\n\nBooking 中\npolicy detail", 10),
            ..Default::default()
        };
        let scroll = view
            .rendered
            .lines
            .iter()
            .position(|line| line.to_string().starts_with("Booking"))
            .unwrap();
        let mut mouse = |kind, x, y| {
            view.mouse(
                MouseEvent {
                    kind,
                    column: x,
                    row: y,
                    modifiers: KeyModifiers::NONE,
                },
                scroll,
                "Q.md",
            )
        };
        let down = MouseEventKind::Down(MouseButton::Left);
        let up = MouseEventKind::Up(MouseButton::Left);
        mouse(down, 3, 5);
        mouse(MouseEventKind::Drag(MouseButton::Left), 8, 6);
        assert_eq!(
            mouse(up, 8, 6),
            Command::CopyText("Booking 中 policy".into())
        );
        mouse(down, 4, 5);
        mouse(up, 4, 5);
        mouse(down, 4, 5);
        assert_eq!(mouse(up, 4, 5), Command::CopyText("Booking".into()));
    }

    #[test]
    fn reopening_refreshes_external_resolutions_and_keeps_only_current_drafts() {
        use crate::{
            clarification,
            runtime::Status,
            store::Store,
            tui::{App, open_round},
        };
        let (_dir, w) = fixture();
        let store = Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        let mut s = Session::new(
            &config("http://localhost".into(), Protocol::ChatCompletions),
            "workflow",
        )
        .unwrap();
        s.status = Status::WaitingClarification;
        for id in ["Q1", "Q2"] {
            let path = format!("07_Decisions/{id}.md");
            let meta = clarification::ask_metadata(&w, &json!({"question":id}), id, &s.id).unwrap();
            atomic_write(
                &w.path(&path).unwrap(),
                note(meta, "Missing detail").unwrap().as_bytes(),
            )
            .unwrap();
            s.questions.push(Question {
                path,
                question: id.into(),
                answer: None,
                resolved: false,
                withdrawn: false,
            });
        }
        s.clarification_round = s.questions.iter().map(|q| q.path.clone()).collect();
        // An older open question is available through /answer, outside this round.
        let older = "07_Decisions/QUESTION-EARLIER.md";
        atomic_write(
            &w.path(older).unwrap(),
            note(
                json!({"type":"question","id":"QUESTION-EARLIER","title":"Earlier question"}),
                "# Earlier question",
            )
            .unwrap()
            .as_bytes(),
        )
        .unwrap();
        s.questions.push(Question {
            path: older.into(),
            question: "Earlier question".into(),
            answer: None,
            resolved: false,
            withdrawn: false,
        });
        let resolve = |idx: usize| {
            let source = format!("01_Sources/Assets/USER-{idx}.md");
            atomic_write(&w.path(&source).unwrap(), b"Confirmed").unwrap();
            let path = &s.questions[idx].path;
            clarification::record_answer(&w, path, &s.id, &source).unwrap();
            clarification::resolve(&w, path, &s.id, "Confirmed by the user").unwrap();
        };
        let mut app = App::new(vec![]);
        app.session = Some(s.clone());
        open_round(&w, &store, &mut app).unwrap();
        let f = app.answer_form.as_mut().unwrap();
        f.event(Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)));
        f.event(Event::Paste("Unsent second answer".into()));
        f.event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        resolve(0);
        open_round(&w, &store, &mut app).unwrap();
        let f = app.answer_form.as_ref().unwrap();
        assert_eq!(f.items.len(), 1);
        assert_eq!(f.items[0].doc.path, s.questions[1].path);
        assert_eq!(f.items[0].editor.text, "Unsent second answer");
        resolve(1);
        open_round(&w, &store, &mut app).unwrap();
        assert!(app.answer_form.is_none());
    }

    #[test]
    fn switch_close_and_reopen_preserves_drafts_and_requires_explicit_choices() {
        let (_dir, w) = fixture();
        let cfg = config("http://127.0.0.1:9".into(), Protocol::ChatCompletions);
        let mut session = Session::new(&cfg, "workflow").unwrap();
        for id in ["Q1", "Q2"] {
            let path = format!("07_Decisions/{id}.md");
            let text = note(
                json!({"id":id,"type":"question","title":id,"suggestion":"Suggested"}),
                "# Which owner?\n\nThe brief omits the owner.",
            )
            .unwrap();
            atomic_write(&w.path(&path).unwrap(), text.as_bytes()).unwrap();
            session.questions.push(Question {
                path,
                question: id.into(),
                answer: None,
                resolved: false,
                withdrawn: false,
            });
        }
        let key = |c| Event::Key(KeyEvent::new(c, KeyModifiers::NONE));
        let ctrl = |c| Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
        let mut f = AnswerForm::load(&w, &session, &mut None).unwrap();
        assert_eq!(f.event(ctrl('s')), Command::None);
        f.event(ctrl('r'));
        f.event(Event::Paste(" and edited".into()));
        f.event(key(KeyCode::Tab));
        f.event(ctrl('d'));
        f.event(key(KeyCode::Esc));
        assert!(!f.visible);
        let mut f = AnswerForm::load(&w, &session, &mut Some(f)).unwrap();
        assert_eq!(f.index, 1);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| f.draw(frame, frame.area(), true))
            .unwrap();
        let screen = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(
            screen.contains("2 / 2")
                && screen.contains("Pending confirmation")
                && screen.contains("brief omits")
        );
        let Command::SendRound(replies) = f.event(ctrl('s')) else {
            panic!("expected submission")
        };
        assert_eq!(replies[0].answer.as_deref(), Some("Suggested and edited"));
        assert_eq!(replies[1].answer, None);
        assert!(!replies[1].withdraw);

        f.event(ctrl('u'));
        let Command::SendRound(replies) = f.event(ctrl('s')) else {
            panic!("expected mixed answer and withdrawal")
        };
        assert!(!replies[0].withdraw);
        assert!(replies[1].withdraw && replies[1].answer.is_none());
    }
}
