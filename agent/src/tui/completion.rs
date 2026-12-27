//! Local composer suggestions. Selecting a row inserts text; it never executes a command or Skill.
use super::editor::Editor;
use crate::skills::Catalog;
use ratatui::layout::Rect;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Known {
    Stage,
    Resume,
    Reconcile,
}
pub(super) struct Spec {
    pub kind: Known,
    pub name: &'static str,
    aliases: &'static [&'static str],
    argument: &'static str,
    pub optional: bool,
    description: &'static str,
}
impl Spec {
    pub fn usage(&self) -> String {
        if self.optional {
            format!("{} [{}]", self.name, self.argument)
        } else {
            format!("{} {}", self.name, self.argument)
        }
    }
}
pub(super) const SPECS: &[Spec] = &[
    Spec {
        kind: Known::Stage,
        name: "/stage",
        aliases: &[],
        argument: "STAGE",
        optional: false,
        description: "Choose a workflow stage for a new session",
    },
    Spec {
        kind: Known::Resume,
        name: "/resume",
        aliases: &[],
        argument: "ID",
        optional: true,
        description: "Choose a saved session or enter its ID",
    },
    Spec {
        kind: Known::Reconcile,
        name: "/reconcile",
        aliases: &[],
        argument: "ACTUAL_OUTCOME",
        optional: false,
        description: "Record the actual outcome of an interrupted call",
    },
];
pub(super) fn known(input: &str) -> Option<(&'static Spec, &str)> {
    let (name, args) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    SPECS
        .iter()
        .find(|spec| spec.name == name || spec.aliases.contains(&name))
        .map(|spec| (spec, args.trim()))
}
pub const COMMANDS: &[(&str, &str)] = &[
    (
        "/recover-questions",
        "Resume the exact saved question plan after repairing a conflict",
    ),
    (
        "/exclude-question",
        "Skip one question outside the current scope: QUESTION-ID",
    ),
    ("/help", "Show controls and commands"),
    ("/attach", "Attach a PNG or JPEG from a local path"),
    ("/cancel-answer", "Discard the pending answer correction"),
    ("/confirm-answer", "Save the reviewed answer correction"),
    ("/status", "Inspect this session and reported usage"),
    ("/budget", "Inspect reported session usage and token guard"),
    (
        "/goal",
        "Inspect the saved task goal or set it with /goal set",
    ),
    ("/skills", "Choose a project Skill"),
    ("/skills clear", "Clear additional Skills for this session"),
    ("/language", "Choose the response language for new sessions"),
    ("/search", "Filter project documents"),
    ("/pm", "Run a native project-management command"),
    ("/probe", "Explicitly test the configured provider"),
    ("/probe last", "Read the last saved provider observation"),
    ("/session", "List saved sessions"),
    ("/sessions", "Alias for /session"),
    ("/delete-session", "Review deletion of a saved session: ID"),
    (
        "/force-withdraw-question",
        "Review forced withdrawal: PATH, or --all for this Chat",
    ),
    (
        "/rewind",
        "Choose an earlier user message to edit and branch",
    ),
    (
        "/decision-draft",
        "Choose a pending draft to create or revise in this Chat",
    ),
    ("/continue", "Continue a paused session"),
    ("/steer", "Correct the active Chat turn: /steer TEXT"),
    (
        "/continue-independent",
        "Continue only supported independent work",
    ),
    (
        "/work-scope",
        "Inspect what awaits clarification and what can continue",
    ),
    (
        "/finish-grilling",
        "Preview the whole clarification phase; confirm its displayed digest to save",
    ),
    ("/answer", "Answer a recorded question: ID TEXT"),
    (
        "/questionnaire export",
        "Save this clarification round as Markdown: PATH",
    ),
    (
        "/questionnaire import",
        "Review answers from an edited questionnaire: PATH",
    ),
    ("/approve", "Approve the exact pending external call"),
    ("/deny", "Deny the pending call and stop the response"),
    (
        "/discard-pending",
        "Clear undispatched tools before replanning",
    ),
    ("/new", "Start a fresh session"),
    (
        "/exit",
        "Exit; active work is cancelled and its outcome saved",
    ),
    ("/quit", "Alias for /exit"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub value: String,
    pub description: String,
}
pub struct Popup {
    pub items: Vec<Item>,
    pub selected: usize,
    pub offset: usize,
    pub area: Rect,
    pub range: Range<usize>,
    pub skill: bool,
    pub file_query: Option<String>,
    pub(super) file_usage: super::file_argument::Use,
    pub file_searching: bool,
}

pub(super) fn file_delimiter(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '(' | ')'
                | '['
                | ']'
                | '<'
                | '>'
                | '（'
                | '）'
                | '「'
                | '」'
                | '『'
                | '』'
                | '：'
                | '，'
                | '、'
                | '。'
                | '；'
                | '！'
                | '？'
        )
}

pub(super) fn suggest_file(editor: &Editor) -> Option<Popup> {
    let before = editor.text.get(..editor.cursor)?;
    let start = before
        .rfind(file_delimiter)
        .map_or(0, |i| i + before[i..].chars().next().unwrap().len_utf8());
    let query = before[start..].strip_prefix('@')?;
    if query.contains(['@', '"']) {
        return None;
    }
    let end = editor.text[editor.cursor..]
        .find(file_delimiter)
        .map_or(editor.text.len(), |i| editor.cursor + i);
    if editor.text[editor.cursor..end].contains(['"', '@']) {
        return None;
    }
    use super::file_argument::{Use, usage};
    let prefix = &before[..start];
    let file_usage = usage(prefix, &editor.text[end..]);
    if file_usage == Use::Question
        || (file_usage == Use::Mention
            && [
                "/attach ",
                "/force-withdraw-question ",
                "/questionnaire export ",
                "/questionnaire import ",
            ]
            .iter()
            .any(|command| prefix.starts_with(command)))
    {
        return None;
    }
    Some(Popup {
        items: Vec::new(),
        selected: 0,
        offset: 0,
        area: Rect::default(),
        range: start..end,
        skill: false,
        file_usage,
        file_query: Some(query.into()),
        file_searching: !query.is_empty(),
    })
}
pub fn skills(catalog: &Catalog) -> Vec<Item> {
    catalog
        .skills
        .iter()
        .filter(|(name, _)| !catalog.errors.contains_key(*name))
        .map(|(name, skill)| Item {
            value: format!("${name}"),
            description: skill.description.clone(),
        })
        .collect()
}

pub(super) fn answer_argument(editor: &Editor) -> Option<(Range<usize>, &str)> {
    let before = editor.text.get(..editor.cursor)?;
    let tail = before.strip_prefix("/answer")?;
    let query = if tail.is_empty() {
        if editor
            .text
            .as_bytes()
            .get(editor.cursor)
            .is_some_and(|b| !b.is_ascii_whitespace())
        {
            return None;
        }
        ""
    } else {
        tail.strip_prefix(' ')?
    };
    if query.contains(char::is_whitespace) {
        return None;
    }
    let start = editor.cursor - query.len();
    let end = editor.text[editor.cursor..]
        .find(char::is_whitespace)
        .map_or(editor.text.len(), |i| editor.cursor + i);
    Some((start..end, query))
}

pub(super) fn suggest_answer(editor: &Editor, choices: &[Item]) -> Option<Popup> {
    let (range, query) = answer_argument(editor)?;
    let query = query.trim_start_matches('@').to_lowercase();
    let items = choices
        .iter()
        .filter(|i| {
            i.value.to_lowercase().contains(&query) || i.description.to_lowercase().contains(&query)
        })
        .cloned()
        .collect();
    Some(Popup {
        items,
        selected: 0,
        offset: 0,
        area: Rect::default(),
        range,
        skill: false,
        file_usage: Default::default(),
        file_query: None,
        file_searching: false,
    })
}

pub fn suggest(editor: &Editor, skills: &[Item], active_turn: bool) -> Option<Popup> {
    let before = editor.text.get(..editor.cursor)?;
    let start = before
        .rfind(char::is_whitespace)
        .map_or(0, |i| i + before[i..].chars().next().unwrap().len_utf8());
    let token = &before[start..];
    let end = editor.text[editor.cursor..]
        .find(char::is_whitespace)
        .map_or(editor.text.len(), |i| editor.cursor + i);
    let (range, query, options, skill) = if token.starts_with('$')
        && before[..start]
            .split_whitespace()
            .all(|s| s.starts_with('$'))
    {
        (start..end, token.to_string(), skills.to_vec(), true)
    } else if before.starts_with('/') && !before.contains('\n') {
        let mut query = before.to_owned();
        let options = if let Some((spec, argument)) = known(before)
            && spec.kind == Known::Stage
            && before.len() > spec.name.len()
        {
            query = format!("{} {argument}", spec.name);
            crate::runtime::STAGES
                .iter()
                .map(|(name, _, _)| Item {
                    value: format!("{} {name}", spec.name),
                    description: "Workflow stage (new sessions only)".into(),
                })
                .collect()
        } else if before.starts_with("/language ") {
            [
                ("auto", "Follow user preference"),
                ("en", "English"),
                ("zh-TW", "Traditional Chinese (Taiwan)"),
                ("zh-CN", "Simplified Chinese"),
                ("ja-JP", "Japanese"),
                ("ko-KR", "Korean"),
            ]
            .into_iter()
            .map(|(tag, label)| Item {
                value: format!("/language {tag}"),
                description: label.into(),
            })
            .collect()
        } else if let Some(operation) = before.strip_prefix("/pm ") {
            // The PM operation picker has finished once the first argument begins.
            if operation.trim_start().contains(char::is_whitespace) {
                return None;
            }
            crate::pm_command::OPERATIONS
                .iter()
                .map(|op| Item {
                    value: format!("/pm {}", op.name),
                    description: "Native PM command; arguments may be required".into(),
                })
                .collect()
        } else if start == 0
            || before.starts_with("/skills ")
            || before.starts_with("/probe ")
            || (before.starts_with("/questionnaire ")
                && COMMANDS
                    .iter()
                    .any(|(command, _)| command.starts_with(before)))
        {
            COMMANDS
                .iter()
                .copied()
                .chain(SPECS.iter().flat_map(|s| {
                    std::iter::once(s.name)
                        .chain(s.aliases.iter().copied())
                        .map(move |name| (name, s.description))
                }))
                .filter(|(value, _)| active_turn || *value != "/steer")
                .map(|(value, description)| Item {
                    value: value.into(),
                    description: description.into(),
                })
                .collect()
        } else {
            return None;
        };
        (0..end, query, options, false)
    } else {
        return None;
    };
    let prefix = query.to_lowercase();
    let items = options
        .into_iter()
        .filter(|i| i.value.to_lowercase().starts_with(&prefix))
        .collect();
    Some(Popup {
        items,
        selected: 0,
        offset: 0,
        area: Rect::default(),
        range,
        skill,
        file_usage: Default::default(),
        file_query: None,
        file_searching: false,
    })
}

impl Popup {
    pub fn move_by(&mut self, down: bool) {
        self.selected = if down {
            (self.selected + 1).min(self.items.len().saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        };
    }
    pub fn insert(&self, editor: &mut Editor) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        let suffix = &editor.text[self.range.end..];
        let trailing_space = if self.file_query.is_some() {
            !suffix.starts_with(file_delimiter)
        } else {
            !suffix.starts_with(char::is_whitespace)
        };
        let answer_arg = answer_argument(editor).is_some() && self.range.start >= "/answer".len();
        let prefix = if answer_arg && self.range.start == "/answer".len() {
            " "
        } else {
            ""
        };
        let text = format!(
            "{prefix}{}{}",
            item.value,
            if trailing_space { " " } else { "" }
        );
        let existing_separator = if answer_arg && !trailing_space {
            suffix.chars().next().map_or(0, char::len_utf8)
        } else {
            0
        };
        editor.text.replace_range(self.range.clone(), &text);
        editor.cursor = self.range.start + text.len() + existing_separator;
    }
}

/// Recall is local to the running UI; Down restores the unfinished draft exactly.
#[derive(Default)]
pub struct History {
    entries: Vec<String>,
    position: Option<usize>,
    draft: Option<(String, usize)>,
}
impl History {
    pub fn remember(&mut self, text: &str) {
        self.edited();
        if !text.trim().is_empty() && self.entries.last().is_none_or(|last| last != text) {
            self.entries.push(text.into());
            if self.entries.len() > 200 {
                self.entries.remove(0);
            }
        }
    }
    pub fn edited(&mut self) {
        self.position = None;
        self.draft = None;
    }
    pub fn recall(&mut self, editor: &mut Editor, down: bool) {
        if down {
            let Some(position) = self.position else {
                return;
            };
            if position + 1 >= self.entries.len() {
                if let Some((text, cursor)) = self.draft.take() {
                    editor.text = text;
                    editor.cursor = cursor;
                }
                self.position = None;
                return;
            }
            self.position = Some(position + 1);
        } else {
            if self.entries.is_empty() {
                return;
            }
            if self.position.is_none() {
                self.draft = Some((editor.text.clone(), editor.cursor));
            }
            self.position = Some(
                self.position
                    .map_or(self.entries.len() - 1, |n| n.saturating_sub(1)),
            );
        }
        editor.text = self.entries[self.position.unwrap()].clone();
        editor.cursor = editor.text.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pm_completion_releases_enter_after_editing_file_command_arguments() {
        let mut editor = Editor::default();
        editor.insert("/pm evi");
        assert!(suggest(&editor, &[], false).is_some());
        editor.insert("dence --path \"openwiki/課程 @2.md\" --end 2");
        assert!(suggest(&editor, &[], false).is_none());
    }

    #[test]
    fn questionnaire_completion_releases_enter_when_a_path_has_been_entered() {
        let mut editor = Editor::default();
        editor.insert("/questionnaire ex");
        let popup = suggest(&editor, &[], false).unwrap();
        assert_eq!(popup.items[0].value, "/questionnaire export");

        for action in ["export", "import"] {
            editor.clear();
            editor.insert(&format!(
                "/questionnaire {action} exports/rollout questions.md"
            ));
            assert!(suggest(&editor, &[], false).is_none());
        }
    }
    #[test]
    fn completes_cursor_token_preserves_suffix_and_only_activating_skill_prefixes() {
        let skills = vec![Item {
            value: "$risk-review".into(),
            description: "Review risks".into(),
        }];
        let mut e = Editor::default();
        e.insert("$ri analyse 中文");
        e.cursor = 3;
        suggest(&e, &skills, false).unwrap().insert(&mut e);
        assert_eq!(e.text, "$risk-review analyse 中文");
        e.clear();
        e.insert("Source says $ri");
        assert!(suggest(&e, &skills, false).is_none());
        e.clear();
        e.insert("$pm-review $ri");
        assert_eq!(suggest(&e, &skills, false).unwrap().range.start, 11);
        e.clear();
        e.insert("/sta prd");
        e.cursor = 4;
        let mut p = suggest(&e, &skills, false).unwrap();
        p.selected = p.items.iter().position(|i| i.value == "/stage").unwrap();
        p.insert(&mut e);
        assert_eq!(e.text, "/stage prd");
    }
    #[test]
    fn recall_restores_multiline_unicode_draft_and_cursor() {
        let mut h = History::default();
        h.remember("first");
        h.remember("second");
        let mut e = Editor::default();
        e.insert("未送出\ndraft");
        e.cursor = 3;
        h.recall(&mut e, false);
        assert_eq!(e.text, "second");
        h.recall(&mut e, false);
        assert_eq!(e.text, "first");
        h.recall(&mut e, true);
        h.recall(&mut e, true);
        assert_eq!(e.text, "未送出\ndraft");
        assert_eq!(e.cursor, 3);
    }
}

#[cfg(test)]
mod command_specs {
    use super::*;
    #[test]
    fn help_dispatch_and_picker_share_command_names() {
        for spec in SPECS {
            assert!(super::super::view::help().contains(&spec.usage()));
            assert_eq!(
                known(&format!("{}　example", spec.name)).unwrap().1,
                "example"
            );
            assert!(known(&format!("{}x", spec.name)).is_none());
        }
    }
}
