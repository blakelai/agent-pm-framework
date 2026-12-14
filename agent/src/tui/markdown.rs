use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default, Clone)]
pub struct Rendered {
    pub lines: Vec<Line<'static>>,
    pub links: Vec<String>,
    pub headings: std::collections::BTreeMap<String, usize>,
    link_hits: Vec<(usize, Range<usize>, usize)>,
    // The separator to restore after a terminal wrap, indexed by the preceding row.
    soft_wraps: Vec<(usize, &'static str)>,
    blocks: Vec<Range<usize>>,
}
impl Rendered {
    pub fn extend(&mut self, other: Self) {
        let offset = self.lines.len();
        self.headings.extend(
            other
                .headings
                .into_iter()
                .map(|(key, row)| (key, row + offset)),
        );
        self.soft_wraps.extend(
            other
                .soft_wraps
                .into_iter()
                .map(|(row, separator)| (offset + row, separator)),
        );
        self.blocks.extend(
            other
                .blocks
                .into_iter()
                .map(|r| r.start + offset..r.end + offset),
        );
        let link_offset = self.links.len();
        self.link_hits.extend(
            other
                .link_hits
                .into_iter()
                .map(|(row, cells, link)| (row + offset, cells, link + link_offset)),
        );
        self.lines.extend(other.lines);
        self.links.extend(other.links);
    }

    pub fn link_at(&self, row: usize, column: usize) -> Option<&str> {
        let start = self.link_hits.partition_point(|(r, _, _)| *r < row);
        self.link_hits[start..]
            .iter()
            .take_while(|(r, _, _)| *r == row)
            .find(|(_, cells, _)| cells.contains(&column))
            .map(|(_, _, link)| self.links[*link].as_str())
    }

    pub fn clear_link_hits(&mut self) {
        self.link_hits.clear();
    }

    pub fn block_at(&self, row: usize) -> Option<Range<usize>> {
        self.blocks
            .iter()
            .find(|block| block.contains(&row))
            .cloned()
    }

    pub fn mark_block(&mut self, rows: Range<usize>) {
        self.blocks.push(rows);
    }

    pub fn separator_after(&self, row: usize) -> &'static str {
        self.soft_wraps
            .binary_search_by_key(&row, |(row, _)| *row)
            .map_or("\n", |index| self.soft_wraps[index].1)
    }

    pub fn push_line(&mut self, row: Line<'static>, separator: &'static str) {
        if separator != "\n" {
            self.soft_wraps.push((self.lines.len(), separator));
        }
        self.lines.push(row);
    }
}
pub(super) fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect::<String>()
        .replace('\t', "    ")
}
pub fn wrap(lines: Vec<Line<'static>>, width: usize) -> Vec<Line<'static>> {
    layout(lines, width).lines
}

pub fn layout(lines: Vec<Line<'static>>, width: usize) -> Rendered {
    layout_blocks(
        lines.into_iter().map(SourceLine::from).collect(),
        width,
        vec![],
        vec![],
    )
}

#[derive(Default)]
struct SourceLine(Vec<(Span<'static>, Option<usize>)>);

impl From<Line<'static>> for SourceLine {
    fn from(line: Line<'static>) -> Self {
        Self(line.spans.into_iter().map(|span| (span, None)).collect())
    }
}

impl SourceLine {
    fn push(&mut self, span: Span<'static>, link: Option<usize>) {
        self.0.push((span, link));
    }

    fn width(&self) -> usize {
        self.0.iter().map(|(span, _)| span.width()).sum()
    }
}

fn layout_blocks(
    lines: Vec<SourceLine>,
    width: usize,
    groups: Vec<Range<usize>>,
    headings: Vec<(usize, String)>,
) -> Rendered {
    let width = width.max(1);
    let mut out = Rendered::default();
    let mut starts = Vec::with_capacity(lines.len() + 1);
    for line in lines {
        let start = out.lines.len();
        starts.push(start);
        let has_content = line.width() > 0;
        let mut row = Line::default();
        let mut col = 0;
        for (span, link) in line.0 {
            for word in span.content.split_word_bounds() {
                if !word.chars().any(char::is_whitespace)
                    && word.width() <= width
                    && col > 0
                    && col + word.width() > width
                {
                    out.push_line(std::mem::take(&mut row), "");
                    col = 0;
                }
                for g in word.graphemes(true) {
                    if g == "\n" {
                        out.lines.push(std::mem::take(&mut row));
                        col = 0;
                        continue;
                    }
                    let cells = g.width();
                    if col + cells > width && col > 0 {
                        let separator = if g == " " { " " } else { "" };
                        out.push_line(std::mem::take(&mut row), separator);
                        col = 0;
                        if g == " " {
                            continue;
                        }
                    }
                    if let Some(link) = link.filter(|_| cells > 0 && col + cells <= width) {
                        let row = out.lines.len();
                        if let Some((r, range, id)) = out.link_hits.last_mut()
                            && *r == row
                            && *id == link
                            && range.end == col
                        {
                            range.end += cells;
                        } else {
                            out.link_hits.push((row, col..col + cells, link));
                        }
                    }
                    row.spans.push(Span::styled(g.to_owned(), span.style));
                    col += cells;
                }
            }
        }
        out.lines.push(row);
        if has_content
            && let Some(last) = out.lines[start..].iter().rposition(|line| line.width() > 0)
        {
            out.mark_block(start..start + last + 1);
        }
    }
    starts.push(out.lines.len());
    for (line, title) in headings {
        let base = crate::okf::heading_slug(&title);
        if base.is_empty() {
            continue;
        }
        let mut key = base.clone();
        let mut duplicate = 0;
        while out.headings.contains_key(&key) {
            duplicate += 1;
            key = format!("{base}-{duplicate}");
        }
        out.headings.insert(key, starts[line]);
    }
    let groups = groups
        .into_iter()
        .filter_map(|group| {
            let start = starts[group.start];
            let end = starts[group.end];
            let last = out.lines[start..end]
                .iter()
                .rposition(|line| line.width() > 0)?;
            Some(start..start + last + 1)
        })
        .collect::<Vec<_>>();
    out.blocks.splice(..0, groups);
    if out.lines.is_empty() {
        out.lines.push(Line::default());
    }
    out
}
pub fn render(source: &str, width: usize) -> Rendered {
    let code_ranges = Parser::new(source)
        .into_offset_iter()
        .filter_map(|(e, range)| {
            matches!(e, Event::Code(_) | Event::Start(Tag::CodeBlock(_))).then_some(range)
        })
        .collect::<Vec<_>>();
    let wiki = regex::Regex::new(r"\[\[([^\]\n]+)\]\]").unwrap();
    let source = wiki.replace_all(source, |cap: &regex::Captures| {
        if code_ranges
            .iter()
            .any(|r| r.contains(&cap.get(0).unwrap().start()))
        {
            return cap[0].to_string();
        }
        let (target, label) = crate::records::split_wiki_alias(&cap[1]);
        let label = label.unwrap_or(target);
        format!("[{label}](<wiki:{target}>)")
    });
    let mut lines = vec![];
    let mut current = SourceLine::default();
    let mut style = Style::default();
    let mut stack = vec![];
    let mut list: Vec<Option<u64>> = vec![];
    let mut item_starts = vec![];
    let mut list_items = vec![];
    let mut code_start = None;
    let mut code_blocks = vec![];
    let mut headings = vec![];
    let mut heading_title = None;
    let mut links = vec![];
    let mut link_stack = vec![];
    let mut quote = 0;
    let mut table = false;
    let mut rows: Vec<Vec<SourceLine>> = vec![];
    let mut row = vec![];
    let flush = |current: &mut SourceLine, lines: &mut Vec<SourceLine>| {
        if !current.0.is_empty() {
            lines.push(std::mem::take(current));
        }
    };
    for event in Parser::new_ext(
        &source,
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH,
    ) {
        if let Some(title) = &mut heading_title {
            crate::markdown::append_heading_text(title, &event);
        }
        match event {
            Event::Start(tag) => {
                stack.push(style);
                match tag {
                    Tag::Heading { .. } => {
                        heading_title = Some(String::new());
                        flush(&mut current, &mut lines);
                        style = style.fg(Color::Cyan).add_modifier(Modifier::BOLD);
                    }
                    Tag::Strong => style = style.add_modifier(Modifier::BOLD),
                    Tag::Emphasis => style = style.add_modifier(Modifier::ITALIC),
                    Tag::Strikethrough => style = style.add_modifier(Modifier::CROSSED_OUT),
                    Tag::BlockQuote(_) => {
                        flush(&mut current, &mut lines);
                        quote += 1;
                        style = style.fg(Color::Gray);
                    }
                    Tag::List(start) => {
                        flush(&mut current, &mut lines);
                        list.push(start);
                    }
                    Tag::Item => {
                        flush(&mut current, &mut lines);
                        item_starts.push(lines.len());
                        let marker = match list.last_mut() {
                            Some(Some(n)) => {
                                let s = format!("{n}. ");
                                *n += 1;
                                s
                            }
                            _ => "• ".into(),
                        };
                        current.push(
                            Span::raw(format!(
                                "{}{marker}",
                                "  ".repeat(list.len().saturating_sub(1))
                            )),
                            None,
                        );
                    }
                    Tag::CodeBlock(kind) => {
                        flush(&mut current, &mut lines);
                        let language = match kind {
                            pulldown_cmark::CodeBlockKind::Fenced(s) => s.to_string(),
                            _ => String::new(),
                        };
                        if !language.is_empty() {
                            lines.push(
                                Line::styled(
                                    format!("  {language}"),
                                    Style::default().fg(Color::DarkGray),
                                )
                                .into(),
                            );
                        }
                        code_start = Some(lines.len());
                        style = style.fg(Color::Yellow);
                    }
                    Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                        link_stack.push(links.len());
                        links.push(dest_url.to_string());
                        style = style.fg(Color::Blue).add_modifier(Modifier::UNDERLINED);
                    }
                    Tag::Table(_) => {
                        flush(&mut current, &mut lines);
                        table = true;
                        rows.clear();
                    }
                    Tag::TableHead | Tag::TableRow => row.clear(),
                    Tag::Paragraph if quote > 0 => {
                        current.push(Span::styled("│ ".repeat(quote), style), None)
                    }
                    _ => {}
                }
            }
            Event::End(tag) => {
                match tag {
                    TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock => {
                        if let Some(title) = heading_title.take() {
                            headings.push((lines.len(), title));
                        }
                        flush(&mut current, &mut lines);
                        if tag == TagEnd::CodeBlock
                            && let Some(start) = code_start.take()
                        {
                            code_blocks.push(start..lines.len());
                        }
                        lines.push(SourceLine::default());
                    }
                    TagEnd::Item => {
                        flush(&mut current, &mut lines);
                        if let Some(start) = item_starts.pop() {
                            list_items.push(start..lines.len());
                        }
                    }
                    TagEnd::List(_) => {
                        list.pop();
                    }
                    TagEnd::BlockQuote(_) => {
                        quote = quote.saturating_sub(1);
                    }
                    TagEnd::Link | TagEnd::Image => {
                        if let Some(link) = link_stack.pop() {
                            current
                                .push(Span::styled(format!(" [{}]", link + 1), style), Some(link));
                        }
                    }
                    TagEnd::TableCell => row.push(std::mem::take(&mut current)),
                    TagEnd::TableHead | TagEnd::TableRow => rows.push(std::mem::take(&mut row)),
                    TagEnd::Table => {
                        table = false;
                        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
                        let widths = (0..columns)
                            .map(|i| {
                                rows.iter()
                                    .filter_map(|r| r.get(i))
                                    .map(SourceLine::width)
                                    .max()
                                    .unwrap_or(0)
                                    .min(40)
                            })
                            .collect::<Vec<_>>();
                        for (n, row) in rows.drain(..).enumerate() {
                            let mut line = SourceLine::default();
                            for (i, mut cell) in row.into_iter().enumerate() {
                                let padding = widths[i].saturating_sub(cell.width());
                                if i > 0 {
                                    line.push(Span::raw(" │ "), None);
                                }
                                if n == 0 {
                                    for (span, _) in &mut cell.0 {
                                        span.style = span.style.add_modifier(Modifier::BOLD);
                                    }
                                }
                                line.0.extend(cell.0);
                                line.push(Span::raw(" ".repeat(padding)), None);
                            }
                            lines.push(line);
                            if n == 0 {
                                lines.push(
                                    Line::raw(
                                        widths
                                            .iter()
                                            .map(|w| "─".repeat(*w))
                                            .collect::<Vec<_>>()
                                            .join("─┼─"),
                                    )
                                    .into(),
                                );
                            }
                        }
                        lines.push(SourceLine::default());
                    }
                    _ => {}
                }
                style = stack.pop().unwrap_or_default();
            }
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                current.push(
                    Span::styled(clean(&text), style),
                    link_stack.last().copied(),
                );
            }
            Event::Code(text) => {
                current.push(
                    Span::styled(clean(&text), style.fg(Color::Yellow)),
                    link_stack.last().copied(),
                );
            }
            Event::SoftBreak => current.push(Span::raw(" "), link_stack.last().copied()),
            Event::HardBreak if table => current.push(Span::raw(" "), link_stack.last().copied()),
            Event::HardBreak => current.push(Span::raw("\n"), None),
            Event::TaskListMarker(checked) => {
                current.push(Span::raw(if checked { "☑ " } else { "☐ " }), None);
            }
            Event::Rule => {
                flush(&mut current, &mut lines);
                lines.push(
                    Line::styled(
                        "─".repeat(width.min(60)),
                        Style::default().fg(Color::DarkGray),
                    )
                    .into(),
                );
            }
            Event::FootnoteReference(text) => current.push(Span::raw(format!("[{text}]")), None),
            _ => {}
        }
    }
    flush(&mut current, &mut lines);
    code_blocks.extend(list_items);
    let mut rendered = layout_blocks(lines, width, code_blocks, headings);
    rendered.links = links;
    rendered
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_and_tabular_links_keep_their_cell_targets_after_joining_blocks() {
        let mut rendered = render("Prefix", 12);
        let offset = rendered.lines.len();
        rendered.extend(render(
            "[some very long 中文 title](04_Requirements/Note.md)\n\n| Doc |\n| --- |\n| [Two](07_Decisions/Two.md) |",
            12,
        ));
        assert!((offset..rendered.lines.len()).any(|row| {
            rendered.lines[row].to_string().contains("中文")
                && (0..12)
                    .any(|column| rendered.link_at(row, column) == Some("04_Requirements/Note.md"))
        }));
        assert!((offset..rendered.lines.len()).any(|row| {
            rendered.lines[row].to_string().contains("Two")
                && rendered.link_at(row, 1) == Some("07_Decisions/Two.md")
        }));
        assert_eq!(rendered.link_at(0, 1), None);
    }
    #[test]
    fn readable_words_wrap_without_splitting() {
        let r = render("Review technical questions.", 16);
        let lines = r
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        assert!(lines.iter().any(|l| l.contains("technical")));
        assert!(lines.iter().any(|l| l.contains("questions")));
        assert!(lines.iter().all(|l| l.width() <= 16));
    }

    #[test]
    fn wiki_syntax_in_code_is_preserved() {
        let r = render(
            "\u{60}[[literal]]\u{60}\n\n\u{60}\u{60}\u{60}\n[[code]]\n\u{60}\u{60}\u{60}",
            80,
        );
        let text = r
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.as_ref())
            .collect::<String>();
        assert!(text.contains("[[literal]]"));
        assert!(text.contains("[[code]]"));
        assert!(r.links.is_empty());
    }

    #[test]
    fn renders_markdown_and_wiki_links_with_safe_cells() {
        let r = render(
            "# Title\n\n**Bold** and [source](file.md) [[02_Domain/CONTEXT|Domain]]\n\n- [x] Done\n\n| A | B |\n|---|---|\n| 中 | value |\n\n\u{1b}[31m",
            25,
        );
        let text = r
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!text.contains("**"));
        assert!(!text.contains("# Title"));
        assert!(text.contains("☑"));
        assert!(!text.contains('\u{1b}'));
        assert!(text.contains("│"));
        assert_eq!(r.links, ["file.md", "wiki:02_Domain/CONTEXT"]);
        assert!(r.lines.iter().any(|l| {
            l.spans
                .iter()
                .any(|s| s.style.add_modifier.contains(Modifier::BOLD))
        }));
        assert!(r.lines.iter().all(|l| l.width() <= 25));
    }
    #[test]
    fn incomplete_stream_and_wide_graphemes_remain_renderable() {
        for s in [
            "**partial",
            "\u{60}\u{60}\u{60}rust\nlet x",
            "中文👩‍💻e\u{301}",
        ] {
            assert!(!render(s, 4).lines.is_empty());
        }
    }
}

#[cfg(test)]
mod heading_navigation {
    use super::*;
    #[test]
    fn linked_headings_use_authored_labels_and_keep_visible_link_numbers() {
        let source = format!(
            "{}\n\n## [**Rules**](Other.md)\n\n## [[政策|Rules]]\n\n## [規則](Other.md) `草案` [7]\n",
            "wrapped text ".repeat(20)
        );
        let mut previous_row = 0;
        for width in [64, 18] {
            let view = render(&source, width);
            let first = view.headings["rules"];
            let second = view.headings["rules-1"];
            assert!(first > previous_row && second > first);
            assert_eq!(view.lines[first].to_string(), "Rules [1]");
            assert_eq!(view.lines[second].to_string(), "Rules [2]");
            assert!(view.headings["規則-草案-7"] > second);
            assert!(!view.headings.contains_key("rules-2"));
            assert!(!view.headings.contains_key("missing"));
            previous_row = first;
        }
    }

    #[test]
    fn duplicate_cjk_heading_offsets_follow_terminal_wrap() {
        let source = "# Intro\n\nlong words ".to_string()
            + &" text".repeat(60)
            + "\n\n## 場地 **規則**\n\nparagraph\n\n## 場地 規則\n";
        let mut first = 0;
        for width in [60, 12] {
            let view = render(&source, width);
            let row = view.headings["場地-規則"];
            assert!(row > first);
            assert!(view.headings["場地-規則-1"] > row);
            assert!(view.lines[row].to_string().contains("場地"));
            first = row;
        }
    }
}
