//! A decision composer. The normal text/image draft is left untouched.
use super::{markdown, tool_display, transcript};
use crate::{
    approval::{self, Decision},
    provider::Call,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};
use serde_json::Value;

const OPTIONS: [(Decision, &str); 4] = [
    (Decision::Once, msg!(approval_prompt.allow_once)),
    (
        Decision::Conversation,
        msg!(approval_prompt.allow_for_this_conversation),
    ),
    (
        Decision::Always,
        msg!(approval_prompt.always_allow_global_settings),
    ),
    (Decision::Deny, msg!(approval_prompt.deny_and_stop)),
];
const DRAFT_OPTIONS: [(Decision, &str); 2] = [
    (Decision::Once, msg!(approval_prompt.apply_reviewed_draft)),
    (Decision::Deny, msg!(approval_prompt.discard_and_stop)),
];
#[derive(Debug, PartialEq)]
pub struct Selection {
    pub interaction_id: Option<String>,
    pub session_id: String,
    pub call: Call,
    pub decision: Decision,
    pub preview_id: Option<String>,
}
pub(super) struct Prompt {
    pub interaction_id: Option<String>,
    pub session_id: String,
    pub call: Call,
    pub preview_id: Option<String>,
    pub area: Rect,
    pub once_only: bool,
    selected: usize,
    offset: usize,
    choices: Rect,
}
impl Prompt {
    pub fn new(session_id: String, call: Call, preview_id: Option<String>) -> Self {
        Self {
            interaction_id: None,
            session_id,
            call,
            preview_id,
            area: Rect::default(),
            once_only: false,
            selected: 0,
            offset: 0,
            choices: Rect::default(),
        }
    }
    fn options(&self) -> &'static [(Decision, &'static str)] {
        if self.preview_id.is_some() {
            &DRAFT_OPTIONS
        } else if self.once_only {
            &[OPTIONS[0], OPTIONS[3]]
        } else {
            &OPTIONS
        }
    }
    pub fn owns_key(&self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Esc {
            return true;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match key.code {
            KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::BackTab | KeyCode::Enter => true,
            KeyCode::Char(c @ '1'..='4') => (c as usize - '1' as usize) < self.options().len(),
            _ => false,
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Option<Decision> {
        if !self.owns_key(key) {
            return None;
        }
        if key.code == KeyCode::Esc {
            return Some(Decision::Deny);
        }
        let options = self.options();
        match key.code {
            KeyCode::Up | KeyCode::BackTab => {
                self.selected = (self.selected + options.len() - 1) % options.len()
            }
            KeyCode::Down | KeyCode::Tab => self.selected = (self.selected + 1) % options.len(),
            KeyCode::Char(c @ '1'..='4') => self.selected = c as usize - '1' as usize,
            KeyCode::Enter => return Some(options[self.selected].0),
            _ => {}
        }
        None
    }
    pub fn mouse(&mut self, mouse: MouseEvent) -> Option<Decision> {
        let options = self.options();
        match mouse.kind {
            MouseEventKind::ScrollUp => self.selected = self.selected.saturating_sub(1),
            MouseEventKind::ScrollDown => {
                self.selected = (self.selected + 1).min(options.len() - 1)
            }
            MouseEventKind::Down(MouseButton::Left)
                if self.choices.contains((mouse.column, mouse.row).into()) =>
            {
                let index = self.offset + mouse.row.saturating_sub(self.choices.y) as usize;
                if index < options.len() {
                    self.selected = index;
                    return Some(options[index].0);
                }
            }
            _ => {}
        }
        None
    }
    pub fn height(&self, width: u16) -> u16 {
        self.description(width.saturating_sub(2) as usize).len() as u16
            + self.options().len() as u16
            + 3
    }
    fn description(&self, width: usize) -> Vec<Line<'static>> {
        if self.preview_id.is_some() {
            return markdown::wrap(
                vec![Line::raw(msg!(
                    approval_prompt.review_the_diff_and_citations_above
                ))],
                width,
            );
        }
        let args: Value = serde_json::from_str(&self.call.arguments).unwrap_or_default();
        let content = if self.once_only {
            args.to_string()
        } else if self.call.name == "pm" {
            let args = args["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            format!("{} {args}", approval::scope(&self.call))
        } else {
            tool_display::describe(&args)
        };
        let mut description = vec![Line::raw(transcript::ellipsize(
            &tool_display::action(&self.call),
            width,
        ))];
        for (prefix, text, limit) in [
            (
                msg!(approval_prompt.why),
                approval::reason(&self.call).to_owned(),
                2,
            ),
            (msg!(approval_prompt.content), content, 2),
            (
                msg!(approval_prompt.future_use),
                format!(
                    msg!(fmt approval_prompt.any_future_arguments_for_options),
                    approval::scope(&self.call)
                ),
                2,
            ),
        ] {
            if self.once_only && prefix == msg!(approval_prompt.future_use) {
                continue;
            }
            let clean = transcript::one_line(&text.replace('\n', " · "), 2000);
            let mut lines = markdown::wrap(vec![Line::raw(format!("{prefix}: {clean}"))], width);
            if lines.len() > limit {
                lines.truncate(limit);
                if let Some(last) = lines.last_mut() {
                    *last = Line::raw(format!(
                        "{}…",
                        transcript::one_line(&last.to_string(), width.saturating_sub(1))
                    ));
                }
            }
            description.extend(lines);
        }
        description
    }
    pub fn draw(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        self.area = area;
        let style = Style::default().bg(Color::DarkGray).fg(Color::White);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(if self.preview_id.is_some() {
                msg!(approval_prompt.draft_review)
            } else {
                msg!(approval_prompt.tool_approval)
            })
            .style(style);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let width = inner.width as usize;
        let description = self.description(width);
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(
                    (description.len() as u16)
                        .min(inner.height.saturating_sub(self.options().len() as u16 + 1)),
                ),
                Constraint::Min(0),
                Constraint::Length(inner.height.min(1)),
            ])
            .split(inner);
        frame.render_widget(Paragraph::new(description).style(style), rows[0]);
        let mut state = ListState::default().with_selected(Some(self.selected));
        *state.offset_mut() = self.offset;
        frame.render_stateful_widget(
            List::new(self.options().iter().map(|(_, label)| {
                ListItem::new(transcript::ellipsize(label, width.saturating_sub(2)))
            }))
            .style(style)
            .highlight_style(style.fg(Color::Cyan).add_modifier(Modifier::BOLD))
            .highlight_symbol("› "),
            rows[1],
            &mut state,
        );
        self.offset = state.offset();
        self.choices = rows[1];
        frame.render_widget(
            Paragraph::new(transcript::ellipsize(
                if self.preview_id.is_some() {
                    msg!(approval_prompt.select_enter_confirm_esc_discard)
                } else {
                    msg!(approval_prompt.select_enter_confirm_esc_deny)
                },
                width,
            ))
            .style(style),
            rows[2],
        );
    }
}
