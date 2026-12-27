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
        text.push_str(msg!(questionnaire.suggested_answer));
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
        msg!(questionnaire.choose_a_new_md_file_for)
    );
    let relative = if path.is_relative() {
        Some(path.as_path())
    } else {
        path.strip_prefix(&workspace.root).ok()
    };
    let path = match relative {
        Some(relative) => workspace.path(
            relative
                .to_str()
                .context(msg!(questionnaire.path_must_be_utf))?,
        )?,
        None => path,
    };
    let text = render(session, chinese, docs);
    // Exercise the same format and identity checks used on import before publishing.
    parse(&text)?;
    atomic_create(&path, text.as_bytes()).with_context(|| {
        format!(
            msg!(fmt questionnaire.could_not_export_to_choose_a),
            path.display()
        )
    })?;
    Ok(path)
}

fn render<'a>(session: &str, chinese: bool, docs: impl Iterator<Item = &'a Document>) -> String {
    let mut text = if chinese {
        format!(
            msg!(fmt zh_tw.questionnaire.instructions),
            HEADER = HEADER,
            session = session
        )
    } else {
        format!(
            msg!(fmt questionnaire.instructions),
            HEADER = HEADER,
            session = session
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
    ensure!(
        path.is_file(),
        msg!(questionnaire.select_a_regular_markdown_file)
    );
    let bytes = sources::bytes(&path, MAX_QUESTIONNAIRE)?;
    let text = String::from_utf8(bytes)
        .context(msg!(questionnaire.questionnaire_must_contain_utf_markdown))?;
    parse(&text).with_context(|| format!(msg!(fmt questionnaire.could_not_import), path.display()))
}

fn parse(text: &str) -> Result<Questionnaire> {
    ensure!(
        text.len() as u64 <= MAX_QUESTIONNAIRE,
        msg!(questionnaire.questionnaire_exceeds_its_file_size_limit)
    );
    let normalized = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let (header, body) = normalized
        .split_once('\n')
        .context(msg!(questionnaire.missing_questionnaire_header))?;
    let session = header
        .strip_prefix(HEADER)
        .and_then(|line| line.strip_suffix(" -->"))
        .context(msg!(
            questionnaire.expected_a_pm_agent_markdown_questionnaire
        ))?;
    let mut sections = body.split(QUESTION);
    let preamble = sections.next().unwrap_or_default();
    ensure!(
        !preamble.contains(ANSWER) && !preamble.contains(END),
        msg!(questionnaire.an_answer_section_is_missing_its)
    );
    let mut replies = BTreeMap::new();
    for section in sections {
        let (marker, body) = section
            .split_once(" -->\n")
            .context(msg!(questionnaire.invalid_question_marker))?;
        let (key, version) = marker
            .split_once(' ')
            .context(msg!(questionnaire.missing_question_version))?;
        ensure!(
            [key, version]
                .iter()
                .all(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())),
            msg!(questionnaire.invalid_question_identity_or_version)
        );
        let (prompt, response) = body
            .split_once(ANSWER)
            .context(msg!(questionnaire.missing_answer_marker_or_heading))?;
        let (answer, trailing) = response
            .split_once(END)
            .context(msg!(questionnaire.missing_end_of_answer_marker))?;
        ensure!(
            trailing.trim().is_empty(),
            msg!(questionnaire.unexpected_text_after_the_end_of)
        );
        let answer = answer.trim_matches('\n');
        ensure!(
            answer.len() as u64 <= MAX_FILE,
            msg!(questionnaire.a_questionnaire_answer_exceeds_the_source)
        );
        ensure!(
            answer
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\n' | '\t')),
            msg!(questionnaire.a_questionnaire_answer_contains_an_unsupported)
        );
        let reply = Reply {
            version: version.into(),
            prompt: prompt.trim().into(),
            answer: answer.into(),
        };
        ensure!(
            replies.insert(key.into(), reply).is_none(),
            msg!(questionnaire.a_question_occurs_more_than_once)
        );
    }
    ensure!(
        !replies.is_empty(),
        msg!(questionnaire.questionnaire_has_no_question_sections)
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
