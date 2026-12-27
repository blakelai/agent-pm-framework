use super::{App, markdown, open_document, transcript::ellipsize};
use crate::{records, vault_paths, workspace::Workspace};
use anyhow::{Context, Result, ensure};
use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Paragraph},
};
use std::path::Path;

fn resolve(workspace: &Workspace, app: &App, target: &str, source: Option<&str>) -> Result<String> {
    let wiki = target.starts_with("wiki:");
    let path = target.strip_prefix("wiki:").unwrap_or(target);
    let path = if path.starts_with('#') {
        source.context(msg!(project_link.a_heading_link_needs_a_source))?
    } else {
        path.split(['#', '?']).next().unwrap_or_default()
    };
    let decoded = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .context(msg!(project_link.invalid_link_encoding))?;
    ensure!(
        !decoded.is_empty()
            && !decoded.chars().any(char::is_control)
            && !decoded.contains([':', '\\']),
        msg!(project_link.expected_a_local_vault_path)
    );
    let candidate = Path::new(decoded.as_ref());
    let source_relative = source.filter(|_| {
        !target.trim_start_matches("wiki:").starts_with('#')
            && (!wiki || decoded.starts_with("./") || decoded.starts_with("../"))
    });
    let relative = if candidate.is_absolute() {
        candidate
            .strip_prefix(&workspace.root)
            .unwrap_or_else(|_| Path::new(decoded.trim_start_matches('/')))
            .to_owned()
    } else if let Some(source) = source_relative {
        let directory = Path::new(source)
            .parent()
            .context(msg!(project_link.invalid_source_file_path))?;
        let local = crate::okf::normalized(&directory.join(candidate))?;
        // Authored questions can cite the same Vault-relative paths used in Chat.
        // Honor a local match first. Explicit ./ and ../ never change their base.
        let local_path = local
            .to_str()
            .context(msg!(project_link.invalid_source_relative_path))?;
        if !wiki
            && decoded.contains('/')
            && vault_paths::readable_knowledge(&decoded)
            && !workspace.path(local_path)?.is_file()
            && !workspace.path(&format!("{local_path}.md"))?.is_file()
        {
            candidate.to_owned()
        } else {
            local
        }
    } else {
        candidate.strip_prefix(".").unwrap_or(candidate).to_owned()
    };
    let relative = relative
        .to_str()
        .context(msg!(project_link.invalid_link_path))?;
    let path = records::resolve_file(
        workspace,
        relative,
        target,
        app.docs
            .iter()
            .filter(|_| wiki && source_relative.is_none())
            .map(|doc| doc.path.as_str()),
    )?;
    ensure!(
        vault_paths::readable_knowledge(&path),
        msg!(project_link.link_is_outside_project_knowledge_scope)
    );
    Ok(path)
}

pub(super) fn open(
    workspace: &Workspace,
    app: &mut App,
    target: &str,
    source: Option<&str>,
) -> Result<()> {
    let path = resolve(workspace, app, target, source)?;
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
        fragment: target
            .split_once('#')
            .map(|(_, raw)| {
                percent_encoding::percent_decode_str(raw)
                    .decode_utf8_lossy()
                    .into_owned()
            })
            .filter(|s| !s.is_empty()),
        missing_heading: None,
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
    rendered: Option<(u16, markdown::Rendered)>,
    fragment: Option<String>,
    missing_heading: Option<String>,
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
            let rendered = if self.markdown {
                markdown::render(&self.text, width)
            } else {
                markdown::layout(
                    self.text
                        .lines()
                        .map(|line| Line::raw(line.to_owned()))
                        .collect(),
                    width,
                )
            };
            self.rendered = Some((body.width, rendered));
        }
        let lines = &self.rendered.as_ref().unwrap().1.lines;
        self.page = body.height as usize;
        self.max_scroll = lines.len().saturating_sub(self.page);
        if let Some(fragment) = self.fragment.take() {
            match self
                .rendered
                .as_ref()
                .unwrap()
                .1
                .headings
                .get(&crate::okf::heading_slug(&fragment))
            {
                Some(row) => {
                    self.scroll = *row;
                    self.missing_heading = None;
                }
                None => {
                    self.missing_heading = Some(fragment);
                }
            }
        }
        self.scroll = self.scroll.min(self.max_scroll);
        frame.render_widget(
            Paragraph::new(lines[self.scroll..(self.scroll + self.page).min(lines.len())].to_vec()),
            body,
        );
    }
}

pub(super) enum MouseAction {
    Resize,
    Pane,
    OpenLink { source: String, target: String },
}

#[derive(Default)]
pub(super) struct Files {
    tabs: Vec<Preview>,
    active: usize,
    first: usize,
    visible: bool,
    pub area: Rect,
    body: Rect,
    preferred_width: Option<u16>,
    max_width: u16,
    resize_start: Option<(u16, Option<u16>)>,
    link_press: Option<Position>,
    tab_hits: Vec<(Rect, usize)>,
    previous: Rect,
    next: Rect,
    close: Rect,
}

impl Files {
    const MIN_CHAT_WIDTH: u16 = 24;
    const MIN_FILES_WIDTH: u16 = 20;

    pub fn open(&mut self, preview: Preview) {
        self.cancel_pointer();
        self.body = Rect::default();
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == preview.path) {
            let tab = &mut self.tabs[index];
            if tab.text != preview.text {
                let scroll = tab.scroll;
                *tab = Preview { scroll, ..preview };
            } else {
                tab.fragment = preview.fragment;
                tab.missing_heading = None;
            }
            self.active = index;
        } else {
            self.active = self.tabs.len();
            self.tabs.push(preview);
        }
        self.visible = true;
    }

    pub fn active_path(&self) -> Option<&str> {
        self.tabs.get(self.active).map(|tab| tab.path.as_str())
    }
    pub fn active_links(&self) -> &[String] {
        self.tabs
            .get(self.active)
            .and_then(|tab| tab.rendered.as_ref())
            .map_or(&[], |(_, rendered)| rendered.links.as_slice())
    }
    pub fn full_width(&self) -> bool {
        self.max_width == 0 && !self.area.is_empty()
    }

    pub fn has_tabs(&self) -> bool {
        !self.tabs.is_empty()
    }

    pub fn toggle_label(&self) -> &str {
        if !self.visible {
            msg!(project_link.f3_show_files)
        } else if self.area.is_empty() {
            msg!(project_link.widen_to_view_files)
        } else {
            msg!(project_link.f3_hide_files)
        }
    }

    pub fn show(&mut self) {
        self.visible = self.has_tabs();
    }

    pub fn toggle(&mut self) -> bool {
        if self.visible {
            self.hide();
        } else {
            self.show();
        }
        self.visible
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.area = Rect::default();
        self.body = Rect::default();
        self.cancel_pointer();
    }

    pub fn layout(&mut self, area: Rect, return_to_question: bool) -> (Rect, Rect) {
        if return_to_question
            && self.visible
            && area.width < Self::MIN_CHAT_WIDTH + Self::MIN_FILES_WIDTH
        {
            if self.area != area || self.max_width != 0 {
                self.cancel_pointer();
            }
            self.max_width = 0;
            self.area = area;
            return (Rect::default(), area);
        }
        if !self.visible
            || area.width < Self::MIN_CHAT_WIDTH + Self::MIN_FILES_WIDTH
            || area.height < 5
        {
            self.area = Rect::default();
            self.body = Rect::default();
            self.cancel_pointer();
            return (area, Rect::default());
        }
        self.max_width = area.width - Self::MIN_CHAT_WIDTH;
        let width = self
            .preferred_width
            .unwrap_or(area.width / 3)
            .clamp(Self::MIN_FILES_WIDTH, self.max_width);
        let [chat, files] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(width)]).areas(area);
        if self.area != files {
            self.link_press = None;
        }
        self.area = files;
        (chat, files)
    }

    pub fn cycle(&mut self, forward: bool) {
        self.body = Rect::default();
        self.link_press = None;
        let count = self.tabs.len();
        if count == 0 {
            return;
        }
        self.active = if forward {
            (self.active + 1) % count
        } else {
            (self.active + count - 1) % count
        };
    }

    pub fn close_active(&mut self) {
        self.body = Rect::default();
        self.link_press = None;
        if !self.has_tabs() {
            return;
        }
        self.tabs.remove(self.active);
        self.tab_hits.clear();
        if self.tabs.is_empty() {
            self.hide();
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
        }
    }

    pub fn scroll_key(&mut self, key: KeyCode) -> bool {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        match key {
            KeyCode::Up => tab.scroll_by(-1),
            KeyCode::Down => tab.scroll_by(1),
            KeyCode::PageUp => tab.scroll_by(-(tab.page as isize)),
            KeyCode::PageDown => tab.scroll_by(tab.page as isize),
            KeyCode::Home => tab.scroll = 0,
            KeyCode::End => tab.scroll = tab.max_scroll,
            _ => return false,
        }
        self.body = Rect::default();
        self.link_press = None;
        true
    }

    pub fn cancel_pointer(&mut self) {
        self.resize_start = None;
        self.link_press = None;
    }

    fn divider(&self) -> Rect {
        if self.max_width == 0 {
            return Rect::default();
        }
        Rect::new(
            self.area.x,
            self.area.y,
            self.area.width.min(1),
            self.area.height,
        )
    }

    fn link_at(&self, point: Position) -> Option<&str> {
        if !self.body.contains(point) {
            return None;
        }
        let preview = &self.tabs[self.active];
        preview.rendered.as_ref()?.1.link_at(
            preview.scroll + usize::from(point.y - self.body.y),
            usize::from(point.x - self.body.x),
        )
    }

    pub fn mouse(&mut self, mouse: MouseEvent) -> Option<MouseAction> {
        let point = Position::new(mouse.column, mouse.row);
        if let Some((start_column, start_width)) = self.resize_start
            && matches!(
                mouse.kind,
                MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
            )
        {
            self.preferred_width = if point.x == start_column {
                start_width
            } else {
                Some(
                    self.area
                        .right()
                        .saturating_sub(point.x)
                        .clamp(Self::MIN_FILES_WIDTH, self.max_width),
                )
            };
            if mouse.kind == MouseEventKind::Up(MouseButton::Left) {
                self.resize_start = None;
            }
            return Some(MouseAction::Resize);
        }

        if !self.area.contains(point) || matches!(mouse.kind, MouseEventKind::Down(_)) {
            self.cancel_pointer();
        }
        if !self.area.contains(point) {
            return None;
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if self.divider().contains(point) => {
                self.resize_start = Some((point.x, self.preferred_width));
                return Some(MouseAction::Resize);
            }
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
                    self.body = Rect::default();
                } else if self.link_at(point).is_some() {
                    self.link_press = Some(point);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if self.link_press.take() == Some(point)
                    && let Some(target) = self.link_at(point)
                {
                    return Some(MouseAction::OpenLink {
                        source: self.tabs[self.active].path.clone(),
                        target: target.to_owned(),
                    });
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let delta = if mouse.kind == MouseEventKind::ScrollUp {
                    -3
                } else {
                    3
                };
                self.tabs[self.active].scroll_by(delta);
                self.body = Rect::default();
                self.link_press = None;
            }
            MouseEventKind::Drag(MouseButton::Left) => self.link_press = None,
            _ => {}
        }
        Some(MouseAction::Pane)
    }

    pub fn draw(&mut self, frame: &mut ratatui::Frame, focused: bool) {
        let border = if focused {
            Color::Cyan
        } else {
            Color::DarkGray
        };
        let block = Block::bordered()
            .title(msg!(project_link.files))
            .border_style(Style::default().fg(border));
        let [tab_row, path, body] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(block.inner(self.area));
        frame.render_widget(block, self.area);
        let divider = self.divider();
        if !divider.is_empty() {
            frame.render_widget(
                Paragraph::new("↔").style(Style::default().fg(Color::Cyan)),
                Rect::new(divider.x, divider.y + divider.height / 2, 1, 1),
            );
        }
        self.draw_tabs(frame, tab_row);
        let tab = &mut self.tabs[self.active];
        tab.draw(frame, body);
        let label = tab
            .missing_heading
            .as_ref()
            .map(|s| format!(msg!(fmt project_link.heading_missing), tab.path, s = s));
        frame.render_widget(
            Paragraph::new(ellipsize(
                label.as_deref().unwrap_or(&tab.path),
                path.width as usize,
            ))
            .style(Style::default().fg(Color::Gray)),
            path,
        );
        self.body = body;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{atomic_write, note};
    use serde_json::json;

    #[test]
    fn narrow_redraw_keeps_link_press_but_geometry_change_cancels_it() {
        let mut files = Files {
            visible: true,
            ..Files::default()
        };
        let narrow = Rect::new(0, 1, 42, 30);
        files.layout(narrow, true);
        let point = Position::new(12, 8);
        files.link_press = Some(point);
        files.layout(narrow, true);
        assert_eq!(files.link_press, Some(point));
        files.layout(Rect::new(0, 1, 41, 30), true);
        assert_eq!(files.link_press, None);
    }

    #[test]
    fn empty_file_pane_ignores_tab_and_scroll_commands() {
        let mut files = Files::default();
        files.close_active();
        files.cycle(false);
        assert!(!files.scroll_key(KeyCode::Down));
        assert!(!files.has_tabs());
    }

    #[test]
    fn question_links_use_exact_local_or_vault_targets_and_keep_access_checks() {
        let (_dir, w) = crate::session_contract::fixture();
        let app = App::new(vec![]);
        let source = "07_Decisions/QUESTION-test.md";
        let target = "04_Requirements/政策 課程.md";
        for path in [source, target] {
            atomic_write(&w.path(path).unwrap(), b"# test").unwrap();
        }
        for reference in [
            "04_Requirements/政策%20課程.md#Details",
            "wiki:../04_Requirements/政策 課程#Details",
        ] {
            assert_eq!(resolve(&w, &app, reference, Some(source)).unwrap(), target);
        }
        for reference in ["#Heading", "wiki:#Heading"] {
            assert_eq!(resolve(&w, &app, reference, Some(source)).unwrap(), source);
        }
        for reference in [
            "./04_Requirements/政策 課程.md",
            "../../etc/passwd",
            "https://example.invalid",
            "../.pm-agent/config.toml",
        ] {
            assert!(resolve(&w, &app, reference, Some(source)).is_err());
        }
        let nested = format!("07_Decisions/{target}");
        atomic_write(&w.path(&nested).unwrap(), b"# local").unwrap();
        assert_eq!(resolve(&w, &app, target, Some(source)).unwrap(), nested);
    }

    #[test]
    fn explicit_relative_wiki_links_do_not_open_suffix_matches() {
        let (_dir, w) = crate::session_contract::fixture();
        let source = Some("04_Requirements/Nested/Start.md");
        let parent = "04_Requirements/Target.md";
        let sibling = "04_Requirements/Nested/Local.md";
        let decoy = "03_Systems/Analysis/04_Requirements/Target.md";
        let sibling_decoy = "03_Systems/Analysis/04_Requirements/Nested/Local.md";
        let body = note(
            json!({"type":"note","title":"Link fixture"}),
            "# Linked file",
        )
        .unwrap();
        for path in [decoy, sibling_decoy] {
            atomic_write(&w.path(path).unwrap(), body.as_bytes()).unwrap();
        }
        let app = App::new(vec![
            records::read(&w, decoy).unwrap(),
            records::read(&w, sibling_decoy).unwrap(),
        ]);

        for link in ["wiki:../Target", "wiki:./Local", "wiki:%2e%2e/Target"] {
            assert!(resolve(&w, &app, link, source).is_err(), "{link}");
        }
        assert_eq!(resolve(&w, &app, "wiki:Target", source).unwrap(), decoy);

        for path in [parent, sibling] {
            atomic_write(&w.path(path).unwrap(), body.as_bytes()).unwrap();
        }
        assert_eq!(resolve(&w, &app, "wiki:../Target", source).unwrap(), parent);
        assert_eq!(
            resolve(&w, &app, "wiki:./Local.md", source).unwrap(),
            sibling
        );
    }
}
