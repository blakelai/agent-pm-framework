use super::markdown::Rendered;
use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    style::{Color, Style},
    text::Line,
};
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

type Cell = (u16, u16); // Row and column relative to the transcript viewport.

pub(super) struct Selection {
    area: Rect,
    anchor: Cell,
    end: Cell,
    dragged: bool,
}

impl Selection {
    pub fn new(area: Rect, point: Position) -> Self {
        let anchor = (point.y - area.y, point.x - area.x);
        Self {
            area,
            anchor,
            end: anchor,
            dragged: false,
        }
    }

    pub fn update(&mut self, point: Position) {
        let last_row = self.area.height - 1;
        let last_column = self.area.width - 1;
        self.end = if point.y < self.area.y {
            (0, 0)
        } else if point.y >= self.area.bottom() {
            (last_row, last_column)
        } else {
            (
                point.y - self.area.y,
                point.x.saturating_sub(self.area.x).min(last_column),
            )
        };
        self.dragged |= self.end != self.anchor || !self.area.contains(point);
    }

    pub fn clicked_row(&self) -> Option<usize> {
        (!self.dragged).then_some(self.anchor.0 as usize)
    }

    fn rows(&self) -> impl Iterator<Item = (u16, Range<usize>)> {
        let (first, last) = if self.anchor <= self.end {
            (self.anchor, self.end)
        } else {
            (self.end, self.anchor)
        };
        (first.0..=last.0).map(move |row| {
            let start = if row == first.0 { first.1 as usize } else { 0 };
            let end = if row == last.0 {
                last.1 as usize + 1
            } else {
                self.area.width as usize
            };
            (row, start..end)
        })
    }

    pub fn text(&self, transcript: &Rendered, scroll: usize) -> Option<String> {
        if !self.dragged || self.anchor == self.end {
            return None;
        }
        let mut text = String::new();
        let mut previous = None;
        let mut has_text = false;
        for (row, columns) in self.rows() {
            let index = scroll + row as usize;
            let Some(line) = transcript.lines.get(index) else {
                break;
            };
            if let Some(row) = previous {
                text.push_str(transcript.separator_after(row));
            }
            previous = Some(index);
            for (_, symbol) in selected_cells(line, self.area.width as usize, columns) {
                text.push_str(symbol);
                has_text = true;
            }
        }
        has_text.then_some(text)
    }

    pub fn paint(&self, transcript: &Rendered, scroll: usize, buffer: &mut Buffer) {
        if !self.dragged || self.anchor == self.end {
            return;
        }
        let style = Style::default().fg(Color::Black).bg(Color::Cyan);
        for (row, columns) in self.rows() {
            let Some(line) = transcript.lines.get(scroll + row as usize) else {
                break;
            };
            for (cells, _) in selected_cells(line, self.area.width as usize, columns) {
                // The terminal applies the leading cell's style to the whole glyph.
                buffer[(self.area.x + cells.start as u16, self.area.y + row)].set_style(style);
            }
        }
    }
}

pub(super) struct BlockSelection {
    rows: Range<usize>,
    width: usize,
}

impl BlockSelection {
    pub fn at(transcript: &Rendered, row: usize, column: usize, width: usize) -> Option<Self> {
        let line = transcript.lines.get(row)?;
        selected_cells(line, width, column..column + 1).next()?;
        Some(Self {
            rows: transcript.block_at(row)?,
            width,
        })
    }

    pub fn text(&self, transcript: &Rendered) -> String {
        let mut text = String::new();
        for row in self.rows.clone() {
            if row > self.rows.start {
                text.push_str(transcript.separator_after(row - 1));
            }
            text.extend(
                selected_cells(&transcript.lines[row], self.width, 0..self.width)
                    .map(|(_, symbol)| symbol),
            );
        }
        text
    }

    pub fn paint(&self, transcript: &Rendered, area: Rect, scroll: usize, buffer: &mut Buffer) {
        let start = self.rows.start.max(scroll);
        let end = self.rows.end.min(scroll + area.height as usize);
        let style = Style::default().fg(Color::Black).bg(Color::Cyan);
        for row in start..end {
            for (cells, _) in selected_cells(&transcript.lines[row], self.width, 0..self.width) {
                buffer[(area.x + cells.start as u16, area.y + (row - scroll) as u16)]
                    .set_style(style);
            }
        }
    }
}

fn selected_cells<'a>(
    line: &'a Line<'_>,
    width: usize,
    columns: Range<usize>,
) -> impl Iterator<Item = (Range<usize>, &'a str)> {
    // Match the left-aligned Paragraph's clipping and use the same cells for copy and paint.
    line.styled_graphemes(Style::default())
        .map(|grapheme| (grapheme.symbol, grapheme.symbol.width()))
        .filter(move |&(_, cells)| cells > 0 && cells <= width)
        .scan(0, move |column, (symbol, cells)| {
            let end = *column + cells;
            if end > width {
                return None;
            }
            let columns = *column..end;
            *column = end;
            Some((columns, symbol))
        })
        .filter(move |(cells, _)| cells.start < columns.end && columns.start < cells.end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::markdown;

    #[test]
    fn block_selection_joins_wraps_but_keeps_code_and_list_boundaries() {
        let paragraph = "中文 double-click text wraps here";
        let code = "let x = 1;\n\nprintln!(\"中\");";
        let markdown = format!(
            "{paragraph}\n\n- first item\n\n  more of first\n\n- second item\n\n```rust\n{code}\n```"
        );
        let width = 17;
        let rendered = markdown::render(&markdown, width);
        let text_at = |needle: &str| {
            let row = rendered
                .lines
                .iter()
                .position(|line| line.to_string().contains(needle))
                .unwrap();
            BlockSelection::at(&rendered, row, 0, width)
                .unwrap()
                .text(&rendered)
        };
        assert_eq!(text_at("中文"), paragraph);
        let item = text_at("more of first");
        assert!(item.contains("first item") && !item.contains("second item"));
        assert_eq!(text_at("println"), code);
    }

    #[test]
    fn copy_restores_spaces_at_wraps_and_preserves_code_line_breaks() {
        let transcript = markdown::render("```\nabcde fg\n0123456789\n\n  ok\n```", 5);
        let area = Rect::new(2, 1, 5, transcript.lines.len() as u16);
        let last = transcript
            .lines
            .iter()
            .position(|line| line.to_string() == "  ok")
            .unwrap();
        let mut selection = Selection::new(area, Position::new(2, 1));
        selection.update(Position::new(5, 1 + last as u16));
        assert_eq!(
            selection.text(&transcript, 0).as_deref(),
            Some("abcde fg\n0123456789\n\n  ok")
        );
    }

    #[test]
    fn copy_joins_a_wrapped_session_id_without_selecting_its_timestamp() {
        let id = "01234567-89ab-cdef-0123-456789abcdef";
        let transcript = markdown::layout(vec![Line::raw(format!("{id}  ·  date"))], 20);
        let first = transcript.lines[0].width();
        let last_column = (id.len() - first - 1) as u16;
        let mut selection = Selection::new(Rect::new(0, 0, 20, 3), Position::new(last_column, 1));
        selection.update(Position::new(0, 0));
        assert_eq!(selection.text(&transcript, 0).as_deref(), Some(id));
    }
}
