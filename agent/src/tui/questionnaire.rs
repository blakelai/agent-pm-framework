//! Portable Markdown input for the current Chat clarification round.
use crate::{
    sources,
    workspace::{Document, MAX_FILE, Workspace, atomic_create, hash},
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fmt::Write, path::PathBuf};

const HEADER: &str = "<!-- pm-agent:questionnaire-v1 ";
const QUESTION: &str = "\n<!-- pm-agent:question ";
const ANSWER: &str = "\n<!-- pm-agent:answer -->\n### Answer\n";
const END: &str = "\n<!-- pm-agent:end -->";
const MAX_QUESTIONNAIRE: u64 = 12 * MAX_FILE;

pub(super) struct Reply {
    pub version: String,
    pub prompt: String,
    pub answer: String,
}

pub(super) struct Questionnaire {
    pub session: String,
    pub replies: BTreeMap<String, Reply>,
}

pub(super) fn key(doc: &Document) -> String {
    match &doc.id {
        Some(id) => hash(format!("id:{id}").as_bytes()),
        None => hash(format!("path:{}", doc.path).as_bytes()),
    }
}

pub(super) fn prompt(doc: &Document) -> String {
    let mut text = format!("## {}\n\n", doc.id.as_deref().unwrap_or(&doc.title));
    for line in doc.body.trim().lines() {
        writeln!(text, "> {line}").unwrap();
    }
    if let Some(suggestion) = doc.metadata["suggestion"].as_str() {
        text.push_str(">\n> **Suggested answer**\n");
        for line in suggestion.lines() {
            writeln!(text, "> {line}").unwrap();
        }
    }
    text
}

pub(super) fn uses_chinese(workspace: &Workspace, response_language: Option<&str>) -> Result<bool> {
    Ok(match response_language {
        Some(tag) => tag.eq_ignore_ascii_case("zh-TW"),
        None => workspace.language()?.eq_ignore_ascii_case("zh-TW"),
    })
}

pub(super) fn export<'a>(
    workspace: &Workspace,
    raw_path: &str,
    session: &str,
    chinese: bool,
    docs: impl Iterator<Item = &'a Document>,
) -> Result<PathBuf> {
    let path = sources::expanded(raw_path)?;
    ensure!(
        path.extension().is_some_and(|ext| ext == "md"),
        "Choose a new .md file for the questionnaire"
    );
    let relative = if path.is_relative() {
        Some(path.as_path())
    } else {
        path.strip_prefix(&workspace.root).ok()
    };
    let path = match relative {
        Some(relative) => workspace.path(relative.to_str().context("Path must be UTF-8")?)?,
        None => path,
    };
    let text = render(session, chinese, docs);
    // Exercise the same format and identity checks used on import before publishing.
    parse(&text)?;
    atomic_create(&path, text.as_bytes()).with_context(|| {
        format!(
            "Could not export to {}. Choose a new file that does not already exist",
            path.display()
        )
    })?;
    Ok(path)
}

fn render<'a>(session: &str, chinese: bool, docs: impl Iterator<Item = &'a Document>) -> String {
    let mut text = if chinese {
        format!(
            "{HEADER}{session} -->\n\n# 釐清問卷\n\n請在每題的 **Answer** 標題下方、`pm-agent:end` 註解之前填寫。未回答的題目請留白。**Suggested answer** 是建議回答，可自行修改。請保留 HTML 註解，調整順序時請移動完整題組。匯入後請核對，再按 Ctrl+S 儲存。\n"
        )
    } else {
        format!(
            "{HEADER}{session} -->\n\n# Clarification questionnaire\n\n\
         Write below **Answer** and before the `pm-agent:end` comment. Leave unanswered fields blank. \
         Keep the HTML comments and move whole question sections if reordering.\n"
        )
    };
    for doc in docs {
        writeln!(
            text,
            "{QUESTION}{} {} -->\n{}{}\n{END}",
            key(doc),
            doc.hash,
            prompt(doc),
            ANSWER,
        )
        .unwrap();
    }
    text
}

pub(super) fn read(workspace: &Workspace, raw_path: &str) -> Result<Questionnaire> {
    let path = sources::input_path(workspace, raw_path)?;
    ensure!(path.is_file(), "Select a regular Markdown file");
    let bytes = sources::bytes(&path, MAX_QUESTIONNAIRE)?;
    let text = String::from_utf8(bytes).context("Questionnaire must contain UTF-8 Markdown")?;
    parse(&text).with_context(|| format!("Could not import {}", path.display()))
}

fn parse(text: &str) -> Result<Questionnaire> {
    ensure!(
        text.len() as u64 <= MAX_QUESTIONNAIRE,
        "Questionnaire exceeds its file size limit"
    );
    let normalized = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let (header, body) = normalized
        .split_once('\n')
        .context("Missing questionnaire header")?;
    let session = header
        .strip_prefix(HEADER)
        .and_then(|line| line.strip_suffix(" -->"))
        .context("Expected a pm-agent Markdown questionnaire with its original header")?;
    let mut sections = body.split(QUESTION);
    let preamble = sections.next().unwrap_or_default();
    ensure!(
        !preamble.contains(ANSWER) && !preamble.contains(END),
        "An answer section is missing its question marker"
    );
    let mut replies = BTreeMap::new();
    for section in sections {
        let (marker, body) = section
            .split_once(" -->\n")
            .context("Invalid question marker")?;
        let (key, version) = marker.split_once(' ').context("Missing question version")?;
        ensure!(
            [key, version]
                .iter()
                .all(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())),
            "Invalid question identity or version"
        );
        let (prompt, response) = body
            .split_once(ANSWER)
            .context("Missing answer marker or heading")?;
        let (answer, trailing) = response
            .split_once(END)
            .context("Missing end of answer marker")?;
        ensure!(
            trailing.trim().is_empty(),
            "Unexpected text after the end of an answer"
        );
        let answer = answer.trim_matches('\n');
        ensure!(
            answer.len() as u64 <= MAX_FILE,
            "A questionnaire answer exceeds the source file size limit"
        );
        ensure!(
            answer
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\n' | '\t')),
            "A questionnaire answer contains an unsupported control character"
        );
        let reply = Reply {
            version: version.into(),
            prompt: prompt.trim().into(),
            answer: answer.into(),
        };
        ensure!(
            replies.insert(key.into(), reply).is_none(),
            "A question occurs more than once in the questionnaire"
        );
    }
    ensure!(
        !replies.is_empty(),
        "Questionnaire has no question sections"
    );
    Ok(Questionnaire {
        session: session.into(),
        replies,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questionnaire_binds_reordered_markdown_answers_and_rejects_ambiguous_sections() {
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        let version = "c".repeat(64);
        let header = format!("{HEADER}session -->\n# Clarification questionnaire\n");
        let block = |key: &str, answer: &str| {
            format!("{QUESTION}{key} {version} -->\n## Question\n{ANSWER}\n{answer}\n{END}\n")
        };
        let markdown = "### Preferred behavior\n\n    code()\n\n- Keep ordering";
        let one = block(&first, markdown);
        let two = block(&second, "Different answer");
        let imported = parse(&format!("\u{feff}{header}{two}{one}")).unwrap();
        assert_eq!(imported.replies[&first].answer, markdown);
        assert_eq!(imported.replies[&second].answer, "Different answer");
        assert!(parse(&format!("{header}{one}{one}")).is_err());
        assert!(parse(&format!("{header}{one}{two}").replacen(END, "", 1)).is_err());
        assert!(parse(&format!("{header}{one}{two}").replacen(QUESTION, "\n", 1)).is_err());
    }
}
