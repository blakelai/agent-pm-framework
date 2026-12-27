//! Local OKF authoring checks. These check structure, not truth or human approval.
use crate::workspace::{MAX_FILE, Workspace};
use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use regex::Regex;
use serde::Serialize;
use serde_yaml::{Mapping, Value};
use std::{fs, path::Path};

pub(crate) const VERSION: &str = "0.3";
pub(crate) const SPEC: &str =
    "https://github.com/open-knowledge-format/open-knowledge-format/blob/main/SPEC.md";

const PRIVATE: &[&str] = &[
    ".git",
    ".obsidian",
    "__pycache__",
    "exports",
    "target",
    ".pm-agent",
    ".venv",
];
const RAW: &[&str] = &[
    "01_Sources/Inbox/",
    "01_Sources/Assets/",
    "01_Sources/Extracted/",
    "03_Systems/Snapshots/",
    "00_Governance/Baselines/",
];

pub(crate) fn inventory(workspace: &Workspace) -> Result<Vec<String>> {
    let mut paths = vec![];
    for entry in walkdir::WalkDir::new(&workspace.root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0 || !PRIVATE.contains(&e.file_name().to_string_lossy().as_ref())
        })
    {
        let entry = entry?;
        if entry.file_type().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        if name == ".env" || name.starts_with(".env.") && name != ".env.example" {
            continue;
        }
        paths.push(
            entry
                .path()
                .strip_prefix(&workspace.root)?
                .to_string_lossy()
                .into_owned(),
        );
    }
    paths.sort();
    Ok(paths)
}
pub(crate) fn read_text(workspace: &Workspace, path: &str) -> Result<String> {
    let file = workspace.path(path)?;
    let meta = fs::metadata(&file)?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_FILE,
        "Expected a regular UTF-8 document of at most 2 MiB"
    );
    fs::read_to_string(file).context("Cannot read UTF-8 document")
}
pub(crate) fn frontmatter(text: &str) -> Result<(Option<(&str, Mapping)>, &str)> {
    let mut lines = text.split_inclusive('\n');
    let opening = lines.next().unwrap_or_default();
    if line_text(opening).trim_start_matches('\u{feff}') != "---" {
        return Ok((None, text));
    }
    let mut end = opening.len();
    for line in lines {
        if line_text(line) == "---" {
            let meta = serde_yaml::from_str::<Value>(&text[opening.len()..end])
                .context("Invalid or duplicate YAML frontmatter")?;
            let Value::Mapping(meta) = meta else {
                anyhow::bail!("Frontmatter must be a mapping");
            };
            let body = end + line.len();
            return Ok((Some((&text[..body], meta)), &text[body..]));
        }
        end += line.len();
    }
    anyhow::bail!("Unclosed YAML frontmatter")
}

fn line_text(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(line)
}

pub(crate) fn hidden(path: &Path) -> bool {
    path.iter()
        .any(|part| part.to_string_lossy().starts_with('.'))
}
#[derive(Debug, Serialize)]
pub struct Profile {
    pub okf_version: &'static str,
    pub documents_checked: usize,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub conformant: bool,
    pub scope: &'static str,
}
pub fn inspect_authored(workspace: &Workspace) -> Result<Profile> {
    let paths = inventory(workspace)?;
    inspect_paths(workspace, &paths)
}
pub(crate) fn inspect_paths(workspace: &Workspace, paths: &[String]) -> Result<Profile> {
    check_paths(
        workspace,
        &paths
            .iter()
            .filter(|p| authored(p))
            .cloned()
            .collect::<Vec<_>>(),
        true,
    )
}
pub(crate) fn authored(path: &str) -> bool {
    path.ends_with(".md")
        // Application contributor instructions retain their native format.
        // Vault AGENTS.md and the application knowledge guides still follow OKF.
        && path != "agent/AGENTS.md"
        // Only the compiled inventory identifies application prompt fragments.
        // An extra note or a Vault-local manifest cannot expand this exception.
        && !path.strip_prefix("agent/resources/prompts/").is_some_and(|name| {
            include_str!("../resources/prompts/SHA256SUMS")
                .lines()
                .any(|line| line.split_once("  ").is_some_and(|(_, file)| file == name))
        })
        && !Path::new(path).starts_with(crate::vault_paths::WITHDRAWAL_ARCHIVE)
        && !RAW.iter().any(|r| path.starts_with(r))
        && !Path::new(path)
            .components()
            .any(|c| c.as_os_str() == ".agents")
}
pub fn check_bundle(root: &Path) -> Result<Profile> {
    ensure!(root.is_dir(), "OKF bundle must be a directory");
    let workspace = Workspace::at(root.canonicalize()?);
    let mut paths = vec![];
    for entry in walkdir::WalkDir::new(&workspace.root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !hidden(Path::new(e.file_name())))
    {
        let entry = entry?;
        if entry.file_type().is_file() && entry.path().extension().is_some_and(|e| e == "md") {
            paths.push(
                entry
                    .path()
                    .strip_prefix(&workspace.root)?
                    .to_str()
                    .context("Bundle paths must be UTF-8")?
                    .to_owned(),
            );
        }
    }
    paths.sort();
    check_paths(&workspace, &paths, false)
}
fn check_paths(workspace: &Workspace, paths: &[String], strict: bool) -> Result<Profile> {
    let dates = Regex::new(r"^\d{4}-\d{2}-\d{2}$")?;
    let mut output = Profile {
        okf_version: VERSION,
        documents_checked: 0,
        errors: vec![],
        warnings: vec![],
        conformant: false,
        scope: if strict {
            "project profile"
        } else {
            "bundle structure"
        },
    };
    for path in paths {
        output.documents_checked += 1;
        let checked = (|| -> Result<()> {
            let text = read_text(workspace, path)?;
            let (meta, body) = frontmatter(&text)?;
            match Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
            {
                "index.md" => {
                    ensure!(
                        path == "index.md" || meta.is_none(),
                        "Only root index.md may have frontmatter"
                    );
                    check_index(body)?;
                }
                "log.md" => {
                    ensure!(meta.is_none(), "log.md must not carry concept frontmatter");
                    check_log(body, &dates)?;
                }
                _ => {
                    let Some((_, meta)) = meta.filter(|(_, m)| nonempty(m.get("type"))) else {
                        let message = "Concept needs YAML frontmatter with a nonempty string type";
                        ensure!(!strict, "{message}");
                        output.warnings.push(format!("{path}: skipped. {message}"));
                        return Ok(());
                    };
                    ensure!(
                        !strict || meta.get("title").and_then(Value::as_str).is_some(),
                        "This project profile requires a title"
                    );
                    check_optional_fields(path, &meta, &mut output.warnings);
                }
            }
            Ok(())
        })();
        if let Err(error) = checked {
            output.errors.push(format!("{path}: {error:#}"));
        }
    }
    output.conformant = output.errors.is_empty() && (!strict || output.documents_checked > 0);
    Ok(output)
}

fn check_index(body: &str) -> Result<()> {
    let mut heading = false;
    let mut item_depth = 0;
    for event in Parser::new(body) {
        match event {
            Event::End(TagEnd::Heading(_)) => heading = true,
            Event::Start(Tag::Item) => item_depth += 1,
            Event::End(TagEnd::Item) => item_depth -= 1,
            Event::Start(Tag::Link { .. }) if heading && item_depth > 0 => return Ok(()),
            _ => {}
        }
    }
    ensure!(heading, "Index needs a section heading");
    anyhow::bail!("Index needs Markdown list links")
}

fn check_log(body: &str, dates: &Regex) -> Result<()> {
    use pulldown_cmark::HeadingLevel::H2;
    let mut heading = None;
    let mut previous: Option<(NaiveDate, bool)> = None;
    let mut depth = 0;
    for event in Parser::new(body) {
        match event {
            Event::Start(tag) => {
                if depth == 0 && matches!(tag, Tag::Heading { level: H2, .. }) {
                    heading = Some(String::new());
                }
                if depth == 1
                    && matches!(tag, Tag::Item)
                    && let Some((_, has_entry)) = &mut previous
                {
                    *has_entry = true;
                }
                depth += 1;
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some(heading) = &mut heading {
                    heading.push_str(&text);
                }
            }
            Event::End(tag) => {
                depth -= 1;
                if depth == 0 && tag == TagEnd::Heading(H2) {
                    let heading = heading.take().unwrap_or_default();
                    ensure!(dates.is_match(&heading), "Invalid log date");
                    let date = NaiveDate::parse_from_str(&heading, "%Y-%m-%d")
                        .context("Invalid log date")?;
                    if let Some((previous_date, has_entry)) = previous {
                        ensure!(date <= previous_date, "Log dates must be newest first");
                        ensure!(
                            has_entry,
                            "Log date group {previous_date} needs a list entry"
                        );
                    }
                    previous = Some((date, false));
                }
            }
            _ => {}
        }
    }
    let (date, has_entry) = previous.context("Log needs date-grouped entries")?;
    ensure!(has_entry, "Log date group {date} needs a list entry");
    Ok(())
}

fn nonempty(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

fn supplied(value: &&Value) -> bool {
    !value.is_null()
        && value.as_str() != Some("")
        && !value.as_sequence().is_some_and(Vec::is_empty)
}

fn check_optional_fields(path: &str, meta: &Mapping, warnings: &mut Vec<String>) {
    if let Some(status) = meta.get("status").filter(supplied)
        && !matches!(status.as_str(), Some("draft" | "stable" | "deprecated"))
    {
        warnings.push(format!(
            "{path}: use workflow_status for project states; status is the OKF lifecycle"
        ));
    }
    for (family, required) in [
        ("sources", &["resource"][..]),
        ("generated", &["by"][..]),
        ("verified", &["by", "at"][..]),
        ("parameters", &["name", "type"][..]),
    ] {
        let Some(value) = meta.get(family).filter(supplied) else {
            continue;
        };
        let entries = if family != "generated" {
            value.as_sequence().map(Vec::as_slice)
        } else {
            None
        }
        .unwrap_or(std::slice::from_ref(value));
        if entries
            .iter()
            .any(|item| required.iter().any(|key| !nonempty(item.get(*key))))
        {
            warnings.push(format!(
                "{path}: optional {family} entries should contain {}",
                required.join(" and ")
            ));
        }
    }
}
