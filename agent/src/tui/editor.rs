use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default, Debug)]
pub struct Editor {
    pub text: String,
    pub cursor: usize,
}
pub(super) struct Cell {
    pub caret: usize,
    pub glyph: Range<usize>,
}
impl Cell {
    fn at_line_end(offset: usize) -> Self {
        Self {
            caret: offset,
            glyph: offset..offset,
        }
    }
}
impl Editor {
    pub fn insert(&mut self, value: &str) {
        let value = value
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', "    ");
        let value: String = value
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .collect();
        self.text.insert_str(self.cursor, &value);
        self.cursor += value.len();
    }
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }
    pub fn click(&mut self, width: usize, row: usize, column: usize) {
        self.cursor = self.cell(width, row, column).caret;
    }
    pub(super) fn cell(&self, width: usize, row: usize, column: usize) -> Cell {
        let (rows, _) = self.layout(width);
        let Some(range) = rows.get(row) else {
            return Cell::at_line_end(self.text.len());
        };
        let mut x = 0;
        for (offset, g) in self.text[range.clone()].grapheme_indices(true) {
            let first_column = x;
            x += g.width();
            if column < x {
                let start = range.start + offset;
                let end = start + g.len();
                return Cell {
                    caret: if column == first_column { start } else { end },
                    glyph: start..end,
                };
            }
        }
        Cell::at_line_end(range.end)
    }
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }
    fn left(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }
    fn right(&self) -> usize {
        self.text[self.cursor..]
            .graphemes(true)
            .next()
            .map(|g| self.cursor + g.len())
            .unwrap_or(self.cursor)
    }

    fn sentence_end(c: char) -> bool {
        matches!(c, '。' | '！' | '？' | '\n')
    }

    fn han(c: char) -> bool {
        matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}')
    }

    pub fn unit_at(&self, offset: usize) -> Option<Range<usize>> {
        let c = self.text.get(offset..)?.chars().next()?;
        if Self::han(c) || Self::sentence_end(c) && c != '\n' {
            let start = self.text[..offset]
                .rfind(Self::sentence_end)
                .map_or(0, |at| {
                    at + self.text[at..].chars().next().unwrap().len_utf8()
                });
            let tail = &self.text[offset..];
            let end = tail.find(Self::sentence_end).map_or(self.text.len(), |at| {
                let mark = tail[at..].chars().next().unwrap();
                offset + at + if mark == '\n' { 0 } else { mark.len_utf8() }
            });
            let sentence = &self.text[start..end];
            if sentence.chars().any(Self::han) {
                return Some(
                    start + sentence.len() - sentence.trim_start().len()
                        ..start + sentence.trim_end().len(),
                );
            }
        }
        self.text.unicode_word_indices().find_map(|(start, word)| {
            let end = start + word.len();
            (start <= offset && offset < end).then_some(start..end)
        })
    }

    fn jump(&self, forward: bool) -> usize {
        let bounds = if forward {
            self.cursor..self.text.len()
        } else {
            0..self.cursor
        };
        let start = bounds.start;
        let mut graphemes = self.text[bounds].grapheme_indices(true);
        let found = if forward {
            graphemes.find(|(_, g)| !g.chars().all(char::is_whitespace))
        } else {
            graphemes.rfind(|(_, g)| !g.chars().all(char::is_whitespace))
        };
        let Some((offset, glyph)) = found else {
            return if forward { self.text.len() } else { 0 };
        };
        let offset = start + offset;
        let range = self.unit_at(offset).unwrap_or(offset..offset + glyph.len());
        if forward { range.end } else { range.start }
    }
    fn home(&self) -> usize {
        self.text[..self.cursor]
            .rfind('\n')
            .map(|p| p + 1)
            .unwrap_or(0)
    }
    fn end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map(|p| self.cursor + p)
            .unwrap_or(self.text.len())
    }
    fn vertical(&mut self, down: bool) {
        let start = self.home();
        let col = self.text[start..self.cursor].graphemes(true).count();
        let target = if down {
            let end = self.end();
            if end == self.text.len() {
                return;
            }
            end + 1
        } else {
            if start == 0 {
                return;
            }
            self.text[..start - 1]
                .rfind('\n')
                .map(|p| p + 1)
                .unwrap_or(0)
        };
        let line = self.text[target..].split('\n').next().unwrap_or("");
        self.cursor = target + line.graphemes(true).take(col).map(str::len).sum::<usize>();
    }
    /// Shell-style backward word deletion: trailing whitespace, then one non-whitespace run.
    /// Grapheme boundaries keep combining characters and emoji sequences intact.
    fn delete_word(&mut self) {
        let mut start = self.cursor;
        let mut in_word = false;
        for (offset, grapheme) in self.text[..self.cursor].grapheme_indices(true).rev() {
            let whitespace = grapheme.chars().all(char::is_whitespace);
            if in_word && whitespace {
                break;
            }
            in_word |= !whitespace;
            start = offset;
        }
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
    }
    pub fn key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('w') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.delete_word()
            }
            KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.insert("\n")
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert(&c.to_string())
            }
            KeyCode::Enter => self.insert("\n"),
            KeyCode::Left | KeyCode::Char('b') if key.modifiers == KeyModifiers::ALT => {
                self.cursor = self.jump(false)
            }
            KeyCode::Right | KeyCode::Char('f') if key.modifiers == KeyModifiers::ALT => {
                self.cursor = self.jump(true)
            }
            KeyCode::Left => self.cursor = self.left(),
            KeyCode::Right => self.cursor = self.right(),
            KeyCode::Up => self.vertical(false),
            KeyCode::Down => self.vertical(true),
            KeyCode::Home => self.cursor = self.home(),
            KeyCode::End => self.cursor = self.end(),
            KeyCode::Backspace => {
                let start = self.left();
                self.text.replace_range(start..self.cursor, "");
                self.cursor = start;
            }
            KeyCode::Delete => {
                self.text.replace_range(self.cursor..self.right(), "");
            }
            KeyCode::Tab => self.insert("    "),
            _ => {}
        }
    }
    /// Display rows and caret use the same grapheme/cell layout.
    pub fn rows(&self, width: usize) -> (Vec<String>, (usize, usize)) {
        let (rows, caret) = self.layout(width);
        (
            rows.into_iter()
                .map(|range| self.text[range].to_owned())
                .collect(),
            caret,
        )
    }

    pub fn layout(&self, width: usize) -> (Vec<Range<usize>>, (usize, usize)) {
        let width = width.max(1);
        let mut lines = Vec::new();
        let mut start = 0;
        let mut col = 0;
        let mut caret = (0, 0);
        for (offset, g) in self.text.grapheme_indices(true) {
            let cells = g.width();
            if g != "\n" && col > 0 && col + cells > width {
                lines.push(start..offset);
                start = offset;
                col = 0;
            }
            if offset == self.cursor {
                caret = (lines.len(), col);
            }
            if g == "\n" {
                lines.push(start..offset);
                start = offset + g.len();
                col = 0;
            } else {
                col += cells;
            }
        }
        lines.push(start..self.text.len());
        if self.cursor == self.text.len() {
            if col >= width {
                lines.push(self.text.len()..self.text.len());
                col = 0;
            }
            caret = (lines.len() - 1, col);
        }
        (lines, caret)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backward_word_deletion_handles_cursor_whitespace_unicode_and_start() {
        let mut e = Editor::default();
        let erase = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        e.key(erase);
        assert_eq!(e.cursor, 0);
        e.insert("first second   suffix");
        e.cursor = "first second   ".len();
        e.key(erase);
        assert_eq!(e.text, "first suffix");
        assert_eq!(e.cursor, 6);
        e.clear();
        e.insert("前段\n中文👩‍💻e\u{301}  ");
        e.key(erase);
        assert_eq!(e.text, "前段\n");
        e.key(erase);
        assert!(e.text.is_empty());
        e.insert("one two-three");
        e.key(erase);
        assert_eq!(e.text, "one ");
    }
    #[test]
    fn edits_graphemes_and_multiline_paste_without_submission() {
        let mut e = Editor::default();
        e.insert("中文👩‍💻\r\nsecond");
        e.key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        e.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        e.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(e.text, "中文second");
        e.insert("\n");
        e.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        e.insert("A");
        assert_eq!(e.text, "A中文\nsecond");
    }
    #[test]
    fn caret_wraps_by_terminal_cells() {
        let mut e = Editor::default();
        e.insert("中a");
        assert_eq!(e.rows(3).1, (1, 0));
        e.insert("e\u{301}");
        assert_eq!(e.rows(3).1, (1, 1));
    }
}
