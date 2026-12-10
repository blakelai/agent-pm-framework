//! A session-local draft for the current clarification round.
use super::{editor::Editor, markdown, questionnaire, view::Command};
use crate::{
    records,
    runtime::{RoundReply, Session},
    workspace::{Document, Workspace},
};
use anyhow::{Result, ensure};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout},
    widgets::{Block, Borders, Paragraph, Wrap},
};

struct Item {
    doc: Document,
    editor: Editor,
    disposition: Disposition,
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
    Defer,
    Withdraw,
}

impl Item {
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

pub(super) struct AnswerForm {
    session: String,
    items: Vec<Item>,
    index: usize,
    pub visible: bool,
    scroll: u16,
    message: String,
    refresh_error: Option<String>,
}
impl AnswerForm {
    pub fn load(w: &Workspace, session: &Session, old: &mut Option<Self>) -> Result<Self> {
        let docs = Self::read_round(w, session)?;
        let mut form = old
            .take()
            .filter(|f| f.session == session.id)
            .unwrap_or_else(|| Self {
                session: session.id.clone(),
                items: vec![],
                index: 0,
                visible: true,
                scroll: 0,
                message: String::new(),
                refresh_error: None,
            });
        form.update_documents(docs);
        form.refresh_error = None;
        form.visible = true;
        Ok(form)
    }

    fn read_round(w: &Workspace, session: &Session) -> Result<Vec<Document>> {
        let docs = session
            .round_questions()
            .map(|q| records::read(w, &q.path))
            .collect::<Result<Vec<_>>>()?;
        ensure!(!docs.is_empty(), "No current questions to answer");
        Ok(docs)
    }

    pub fn refresh(&mut self, w: &Workspace, session: &Session) -> Result<()> {
        ensure!(
            self.session == session.id,
            "This form belongs to another session"
        );
        self.update_documents(Self::read_round(w, session)?);
        self.refresh_error = None;
        Ok(())
    }

    pub fn set_refresh_error(&mut self, message: &str) {
        self.refresh_error = Some(message.into());
    }

    pub fn refresh_unavailable(&self) -> bool {
        self.refresh_error.is_some()
    }

    fn update_documents(&mut self, docs: Vec<Document>) {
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
            "The current round has duplicate question identities"
        );
        ensure!(
            keys.iter().any(|key| file.replies.contains_key(key)),
            "The questionnaire has no questions from the current round"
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
                Some("The question or context differs from the current record.")
            } else if answer.is_some() && item.disposition == Disposition::Withdraw {
                Some("This question is already marked for withdrawal.")
            } else if answer.as_ref().is_some_and(|imported| {
                !item.editor.text.trim().is_empty() && &item.editor.text != imported
            }) {
                Some("This question already has a different unsent answer.")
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
                staged += 1;
            } else {
                item.defer_if_unanswered();
            }
        }

        let review = self
            .items
            .iter()
            .filter(|item| item.imported.is_some())
            .count();
        self.index = self
            .items
            .iter()
            .position(|item| item.imported.is_some())
            .unwrap_or(0);
        self.scroll = 0;
        self.message = format!(
            "{staged} answer(s) loaded · {review} to review · {} outside this round",
            file.replies.len()
        );
        Ok(())
    }

    pub fn event(&mut self, event: Event) -> Command {
        if matches!(event, Event::Key(_) | Event::Paste(_)) {
            self.message.clear();
        }
        let count = self.items.len();
        let item = &mut self.items[self.index];
        match event {
            Event::Paste(text) => {
                item.disposition = Disposition::Answer;
                item.editor.insert(&text);
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                match (k.code, k.modifiers.contains(KeyModifiers::CONTROL)) {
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
                        if let Some(i) = self
                            .items
                            .iter()
                            .position(|item| item.version_changed || item.imported.is_some())
                        {
                            self.index = i;
                            self.scroll = 0;
                            self.message = if self.items[i].version_changed {
                                "Review the updated question before submitting."
                            } else {
                                "Review the questionnaire entry before submitting."
                            }
                            .into();
                        } else if let Some(i) = self.items.iter().position(|x| {
                            x.disposition == Disposition::Answer && x.editor.text.trim().is_empty()
                        }) {
                            self.index = i;
                            self.scroll = 0;
                            self.message = "Enter an answer, mark pending, or withdraw.".into();
                        } else {
                            return Command::SendRound(
                                self.items
                                    .iter()
                                    .map(|x| RoundReply {
                                        path: x.doc.path.clone(),
                                        hash: x.doc.hash.clone(),
                                        answer: (x.disposition == Disposition::Answer)
                                            .then(|| x.editor.text.clone()),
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
    pub fn draw(&mut self, f: &mut ratatui::Frame) {
        let item = &self.items[self.index];
        let changed = self
            .items
            .iter()
            .filter(|item| item.version_changed)
            .count();
        let review = if self.refresh_error.is_some() {
            " · Refresh unavailable".into()
        } else if changed > 0 {
            format!(" · {changed} updated")
        } else {
            String::new()
        };
        let block = Block::default().borders(Borders::ALL).title(format!(
            " Clarification · {} / {}{review} ",
            self.index + 1,
            self.items.len()
        ));
        let inner = block.inner(f.area());
        f.render_widget(block, f.area());
        let keys = match (&item.imported, item.version_changed) {
            (Some(review), _) if review.answer.is_some() => {
                "Tab / Shift+Tab  Switch question   PgUp/PgDn  Read context\nCtrl+Y  Use imported answer   Ctrl+K  Keep current choice\nCtrl+D  Defer   Ctrl+S  Submit round   Esc  Return to Chat"
            }
            (Some(_), _) => {
                "Tab / Shift+Tab  Switch question   PgUp/PgDn  Read context\nCtrl+K  Keep current choice   Ctrl+D  Defer\nCtrl+S  Submit round   Esc  Return to Chat"
            }
            (None, true) => {
                "Tab / Shift+Tab  Switch question   PgUp/PgDn  Read context\nCtrl+K  Confirm current choice   Ctrl+D  Defer\nCtrl+S  Submit round   Esc  Return to Chat"
            }
            (None, false) => {
                "Tab / Shift+Tab  Switch question   PgUp/PgDn  Read context\nCtrl+D  Toggle pending   Ctrl+U  Toggle withdrawal\nCtrl+S  Submit round   Esc  Return to Chat for /questionnaire"
            }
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
                "## Questionnaire entry needs review\n\n{}\n\n{}\n\n",
                imported.reason,
                imported
                    .answer
                    .as_deref()
                    .unwrap_or("The questionnaire leaves this answer blank.")
            ));
            if let Some(prompt) = &imported.edited_prompt {
                body.push_str(&format!("## Question in the questionnaire\n\n{prompt}\n\n"));
            }
            body.push_str("## Current question\n\n");
        } else if item.version_changed {
            body.push_str("## Question updated\n\n");
        }
        if item.version_changed {
            let scope = item.doc.metadata["blocking_scope"]
                .as_str()
                .unwrap_or("unrecorded");
            body.push_str(&format!("Scope · {scope}\n\n"));
            for (key, label) in [("affected_ids", "Records"), ("affected_paths", "Paths")] {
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
            body.push_str(&format!("\n\nSuggested answer (Ctrl+R to use)\n{s}"));
        }
        let lines = markdown::render(&body, usize::from(context.width.max(1))).lines;
        self.scroll = self.scroll.min(
            lines
                .len()
                .saturating_sub(context.height as usize)
                .min(u16::MAX as usize) as u16,
        );
        f.render_widget(Paragraph::new(lines).scroll((self.scroll, 0)), context);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(match item.disposition {
                Disposition::Answer => "Your answer",
                Disposition::Defer => "Pending confirmation",
                Disposition::Withdraw => "Withdraw on submit",
            });
        let area = block.inner(answer);
        f.render_widget(block, answer);
        if item.disposition == Disposition::Answer && !area.is_empty() {
            let (rows, (y, x)) = item.editor.rows(area.width as usize);
            let offset = (y + 1).saturating_sub(area.height as usize);
            f.render_widget(Paragraph::new(rows[offset..].join("\n")), area);
            f.set_cursor_position((area.x + x as u16, area.y + (y - offset) as u16));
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
        terminal.draw(|frame| f.draw(frame)).unwrap();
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
