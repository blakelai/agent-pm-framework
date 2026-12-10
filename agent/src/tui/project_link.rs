use super::{App, markdown, open_document, transcript::ellipsize};
use crate::{records, vault_paths, workspace::Workspace};
use anyhow::{Context, Result, ensure};
use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Paragraph},
};
use std::path::Path;

fn resolve(workspace: &Workspace, app: &App, target: &str) -> Result<String> {
    let wiki = target.starts_with("wiki:");
    let path = target.strip_prefix("wiki:").unwrap_or(target);
    let path = path.split(['#', '?']).next().unwrap_or_default();
    let decoded = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .context("Invalid link encoding")?;
    ensure!(
        !decoded.chars().any(char::is_control) && !decoded.contains([':', '\\']),
        "Expected a local Vault path"
    );
    let candidate = Path::new(decoded.as_ref());
    let relative = candidate
        .strip_prefix(&workspace.root)
        .unwrap_or_else(|_| Path::new(decoded.trim_start_matches('/')));
    let relative = relative.strip_prefix(".").unwrap_or(relative);
    let relative = relative.to_str().context("Invalid link path")?;
    let path = records::resolve_file(
        workspace,
        relative,
        target,
        app.docs
            .iter()
            .filter(|_| wiki)
            .map(|doc| doc.path.as_str()),
    )?;
    ensure!(
        vault_paths::readable_knowledge(&path),
        "Link is outside project knowledge scope"
    );
    Ok(path)
}

pub(super) fn open(workspace: &Workspace, app: &mut App, target: &str) -> Result<()> {
    let path = resolve(workspace, app, target)?;
    let extension = Path::new(&path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        extension.as_str(),
        "pdf" | "docx" | "pptx" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff"
    ) {
        return open_document(workspace.path(&path)?);
    }
    let source = workspace.read(&path)?;
    let markdown = extension == "md";
    let text = if markdown {
        crate::workspace::parse_note(&source).map_or(source, |(_, body)| body)
    } else {
        markdown::clean(&source)
    };
    app.show_project_file(Preview {
        path,
        text,
        markdown,
        scroll: 0,
        page: 0,
        max_scroll: 0,
        rendered: None,
    });
    Ok(())
}

pub(super) struct Preview {
    path: String,
    text: String,
    markdown: bool,
    scroll: usize,
    page: usize,
    max_scroll: usize,
    rendered: Option<(u16, Vec<Line<'static>>)>,
}

impl Preview {
    fn scroll_by(&mut self, delta: isize) {
        self.scroll = self
            .scroll
            .saturating_add_signed(delta)
            .min(self.max_scroll);
    }

    fn draw(&mut self, frame: &mut ratatui::Frame, body: Rect) {
        if self
            .rendered
            .as_ref()
            .is_none_or(|(width, _)| *width != body.width)
        {
            let width = body.width as usize;
            let lines = if self.markdown {
                markdown::render(&self.text, width).lines
            } else {
                markdown::wrap(
                    self.text
                        .lines()
                        .map(|line| Line::raw(line.to_owned()))
                        .collect(),
                    width,
                )
            };
            self.rendered = Some((body.width, lines));
        }
        let lines = &self.rendered.as_ref().unwrap().1;
        self.page = body.height as usize;
        self.max_scroll = lines.len().saturating_sub(self.page);
        self.scroll = self.scroll.min(self.max_scroll);
        frame.render_widget(
            Paragraph::new(lines[self.scroll..(self.scroll + self.page).min(lines.len())].to_vec()),
            body,
        );
    }
}

#[derive(Default)]
pub(super) struct Files {
    tabs: Vec<Preview>,
    active: usize,
    first: usize,
    visible: bool,
    pub area: Rect,
    tab_hits: Vec<(Rect, usize)>,
    previous: Rect,
    next: Rect,
    close: Rect,
}

impl Files {
    const MIN_WIDTH: u16 = 44;

    pub fn open(&mut self, preview: Preview) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == preview.path) {
            let tab = &mut self.tabs[index];
            if tab.text != preview.text {
                let scroll = tab.scroll;
                *tab = Preview { scroll, ..preview };
            }
            self.active = index;
        } else {
            self.active = self.tabs.len();
            self.tabs.push(preview);
        }
        self.visible = true;
    }

    pub fn has_tabs(&self) -> bool {
        !self.tabs.is_empty()
    }

    pub fn toggle_label(&self) -> &str {
        if !self.visible {
            " F3 Show files "
        } else if self.area.is_empty() {
            " Widen to view files "
        } else {
            " F3 Hide files "
        }
    }

    pub fn toggle(&mut self) -> bool {
        if self.visible {
            self.hide();
        } else if self.has_tabs() {
            self.visible = true;
        }
        self.visible
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.area = Rect::default();
    }

    pub fn layout(&mut self, area: Rect) -> (Rect, Rect) {
        self.area = Rect::default();
        if !self.visible || area.width < Self::MIN_WIDTH || area.height < 5 {
            return (area, Rect::default());
        }
        let width = (area.width / 3).clamp(20, area.width - 24);
        let [chat, files] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(width)]).areas(area);
        self.area = files;
        (chat, files)
    }

    pub fn cycle(&mut self, forward: bool) {
        let count = self.tabs.len();
        self.active = if forward {
            (self.active + 1) % count
        } else {
            (self.active + count - 1) % count
        };
    }

    pub fn close_active(&mut self) {
        self.tabs.remove(self.active);
        self.tab_hits.clear();
        if self.tabs.is_empty() {
            self.hide();
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
        }
    }

    pub fn scroll_key(&mut self, key: KeyCode) -> bool {
        let tab = &mut self.tabs[self.active];
        match key {
            KeyCode::Up => tab.scroll_by(-1),
            KeyCode::Down => tab.scroll_by(1),
            KeyCode::PageUp => tab.scroll_by(-(tab.page as isize)),
            KeyCode::PageDown => tab.scroll_by(tab.page as isize),
            KeyCode::Home => tab.scroll = 0,
            KeyCode::End => tab.scroll = tab.max_scroll,
            _ => return false,
        }
        true
    }

    pub fn mouse(&mut self, mouse: MouseEvent) {
        let point = (mouse.column, mouse.row).into();
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if self.close.contains(point) => {
                self.close_active();
            }
            MouseEventKind::Down(MouseButton::Left) if self.previous.contains(point) => {
                self.cycle(false);
            }
            MouseEventKind::Down(MouseButton::Left) if self.next.contains(point) => {
                self.cycle(true);
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((_, index)) =
                    self.tab_hits.iter().find(|(rect, _)| rect.contains(point))
                {
                    self.active = *index;
                }
            }
            MouseEventKind::ScrollUp => self.tabs[self.active].scroll_by(-3),
            MouseEventKind::ScrollDown => self.tabs[self.active].scroll_by(3),
            _ => {}
        }
    }

    pub fn draw(&mut self, frame: &mut ratatui::Frame, focused: bool) {
        let border = if focused {
            Color::Cyan
        } else {
            Color::DarkGray
        };
        let block = Block::bordered()
            .title(" Files · F3 ")
            .border_style(Style::default().fg(border));
        let [tab_row, path, body] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(block.inner(self.area));
        frame.render_widget(block, self.area);
        self.draw_tabs(frame, tab_row);
        let tab = &mut self.tabs[self.active];
        frame.render_widget(
            Paragraph::new(ellipsize(&tab.path, path.width as usize))
                .style(Style::default().fg(Color::Gray)),
            path,
        );
        tab.draw(frame, body);
    }

    fn draw_tabs(&mut self, frame: &mut ratatui::Frame, row: Rect) {
        let arrows = u16::from(self.tabs.len() > 1) * 2;
        let [previous, strip, next, close] = Layout::horizontal([
            Constraint::Length(arrows),
            Constraint::Fill(1),
            Constraint::Length(arrows),
            Constraint::Length(2),
        ])
        .areas(row);
        self.previous = previous;
        self.next = next;
        self.close = close;
        for (area, label) in [(previous, "‹"), (next, "›"), (close, "×")] {
            frame.render_widget(
                Paragraph::new(label).style(Style::default().fg(Color::Cyan)),
                area,
            );
        }

        let visible_count = (strip.width as usize / 8).max(1).min(self.tabs.len());
        self.first = self.first.clamp(
            (self.active + 1).saturating_sub(visible_count),
            self.active.min(self.tabs.len() - visible_count),
        );
        let width = strip.width / visible_count as u16;
        self.tab_hits.clear();
        for (column, index) in (self.first..self.first + visible_count).enumerate() {
            let area = Rect::new(
                strip.x + width * column as u16,
                strip.y,
                width,
                strip.height,
            );
            self.tab_hits.push((area, index));
            let title = self.tab_label(index, width.saturating_sub(2) as usize);
            let style = if index == self.active {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            frame.render_widget(Paragraph::new(format!(" {title}")).style(style), area);
        }
    }

    fn tab_label(&self, index: usize, width: usize) -> String {
        let path = &self.tabs[index].path;
        let parts = path.rsplit('/').collect::<Vec<_>>();
        let shared_suffix = self
            .tabs
            .iter()
            .filter(|tab| tab.path != *path)
            .map(|tab| {
                parts
                    .iter()
                    .copied()
                    .zip(tab.path.rsplit('/'))
                    .take_while(|(left, right)| left == right)
                    .count()
            })
            .max()
            .unwrap_or(0);
        let label = parts[..(shared_suffix + 1).min(parts.len())]
            .iter()
            .rev()
            .copied()
            .collect::<Vec<_>>()
            .join("/");
        ellipsize(&label, width)
    }
}
