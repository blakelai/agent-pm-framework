//! Locate rendered Markdown constructs without losing their positions in the source.
use pulldown_cmark::{Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};
use regex::Regex;
use std::{borrow::Cow, iter::Peekable, ops::Range, sync::LazyLock};

const OPTIONS: Options = Options::ENABLE_WIKILINKS
    .union(Options::ENABLE_TABLES)
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_MATH);

/// Local document destination, with a decoded file path and the original URL suffix.
pub(crate) fn local_document_link<'a>(event: &'a Event<'_>) -> Option<(String, &'a str)> {
    let Event::Start(Tag::Link {
        dest_url,
        link_type,
        ..
    }) = event
    else {
        return None;
    };
    if matches!(link_type, LinkType::WikiLink { .. })
        || dest_url.starts_with("//")
        || reqwest::Url::parse(dest_url).is_ok()
    {
        return None;
    }
    let end = dest_url.find(['?', '#']).unwrap_or(dest_url.len());
    (end > 0).then(|| (crate::okf::decode(&dest_url[..end]), &dest_url[end..]))
}

pub(crate) fn literal_ranges(body: &str) -> impl Iterator<Item = Range<usize>> {
    Parser::new_ext(body, OPTIONS)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            matches!(
                event,
                Event::Start(Tag::CodeBlock(_))
                    | Event::Code(_)
                    | Event::Html(_)
                    | Event::InlineHtml(_)
                    | Event::InlineMath(_)
                    | Event::DisplayMath(_)
            )
            .then_some(range)
        })
}

fn in_literal(literals: &mut Peekable<impl Iterator<Item = Range<usize>>>, offset: usize) -> bool {
    while literals.peek().is_some_and(|range| range.end <= offset) {
        literals.next();
    }
    literals.peek().is_some_and(|range| range.contains(&offset))
}

pub(crate) struct Prose<'a> {
    visible: Cow<'a, str>,
    // Visible offset at each removed comment and the total bytes removed there.
    removed: Vec<(usize, usize)>,
}

pub(crate) struct Heading {
    pub(crate) level: HeadingLevel,
    pub(crate) path: Vec<String>,
    pub(crate) content_end: usize,
}

pub(crate) fn append_heading_text(title: &mut String, event: &Event<'_>) {
    match event {
        Event::Text(text) | Event::Code(text) | Event::InlineMath(text) => title.push_str(text),
        Event::SoftBreak | Event::HardBreak => title.push(' '),
        _ => (),
    }
}

pub(crate) fn heading_label(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl<'a> Prose<'a> {
    pub(crate) fn new(body: &'a str) -> Self {
        let mut prose = Self {
            visible: Cow::Borrowed(body),
            removed: vec![],
        };
        if !body.contains("%%") {
            return prose;
        }
        let mut literals = literal_ranges(body).peekable();
        let mut delimiters = body.match_indices("%%").filter_map(|(offset, _)| {
            let backslashes = body[..offset].bytes().rev().take_while(|&b| b == b'\\');
            backslashes.count().is_multiple_of(2).then_some(offset)
        });
        let mut visible = String::new();
        let mut cursor = 0;
        while let Some(start) = delimiters.next() {
            if in_literal(&mut literals, start) {
                continue;
            }
            let Some(end) = delimiters.next() else {
                break;
            };
            visible.push_str(&body[cursor..start]);
            cursor = end + "%%".len();
            prose.removed.push((visible.len(), cursor - visible.len()));
        }
        if cursor > 0 {
            visible.push_str(&body[cursor..]);
            prose.visible = Cow::Owned(visible);
        }
        prose
    }

    pub(crate) fn text(&self) -> &str {
        &self.visible
    }

    pub(crate) fn parser(&self) -> Parser<'_> {
        Parser::new_ext(self.text(), OPTIONS)
    }

    // Only rewrite spans that were contiguous in the source so comments stay intact.
    pub(crate) fn source_range(&self, range: Range<usize>) -> Option<Range<usize>> {
        if range.is_empty() {
            return None;
        }
        let removed_at = |offset| {
            let index = self.removed.partition_point(|&(start, _)| start <= offset);
            index
                .checked_sub(1)
                .map_or(0, |index| self.removed[index].1)
        };
        let removed = removed_at(range.start);
        (removed == removed_at(range.end - 1)).then(|| range.start + removed..range.end + removed)
    }

    pub(crate) fn wiki_link(
        &self,
        event: &Event<'_>,
        range: Range<usize>,
    ) -> Option<(Range<usize>, &str)> {
        if !matches!(
            event,
            Event::Start(
                Tag::Link {
                    link_type: LinkType::WikiLink { .. },
                    ..
                } | Tag::Image {
                    link_type: LinkType::WikiLink { .. },
                    ..
                }
            )
        ) {
            return None;
        }
        let raw = self.text().get(range.clone())?;
        let reference = raw
            .strip_prefix('!')
            .unwrap_or(raw)
            .strip_prefix("[[")?
            .strip_suffix("]]")?;
        Some((self.source_range(range)?, reference))
    }

    pub(crate) fn headings(&self) -> Vec<Heading> {
        let mut headings = Vec::new();
        let mut ancestors: Vec<(HeadingLevel, String)> = Vec::new();
        let mut current = None;
        for (event, span) in self.parser().into_offset_iter() {
            match event {
                Event::Start(Tag::Heading { level, .. }) => {
                    current = Some((level, String::new(), span.start));
                }
                Event::End(TagEnd::Heading(_)) => {
                    let Some((level, title, end)) = current.take() else {
                        continue;
                    };
                    while ancestors
                        .last()
                        .is_some_and(|(parent, _)| *parent as u8 >= level as u8)
                    {
                        ancestors.pop();
                    }
                    let title = heading_label(&title);
                    let has_title = !title.is_empty();
                    ancestors.push((level, title));
                    if has_title
                        && let Some(last_byte) = end.checked_sub(1)
                        && let Some(source) = self.source_range(last_byte..end)
                    {
                        headings.push(Heading {
                            level,
                            path: ancestors.iter().map(|(_, title)| title.clone()).collect(),
                            content_end: source.end,
                        });
                    }
                }
                event => {
                    if let Some((_, title, end)) = &mut current {
                        *end = (*end).max(span.end);
                        append_heading_text(title, &event);
                    }
                }
            }
        }
        headings
    }

    pub(crate) fn block_anchors(&self) -> impl Iterator<Item = (Range<usize>, &str)> {
        static ANCHOR: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?m)(?:^|[ \t])(?P<marker>\^(?P<id>[A-Za-z0-9_-]+))[ \t]*\r?$").unwrap()
        });
        let mut literals = literal_ranges(self.text()).peekable();
        ANCHOR
            .captures_iter(self.text())
            .filter_map(move |matched| {
                let marker = matched.name("marker").unwrap();
                if in_literal(&mut literals, marker.start()) {
                    return None;
                }
                Some((
                    self.source_range(marker.range())?,
                    matched.name("id").unwrap().as_str(),
                ))
            })
    }
}
