use crate::{
    pm_command,
    provider::ToolSpec,
    workspace::{Workspace, hash},
};
use anyhow::{Context, Result, bail, ensure};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde_json::{Value, json};

const SHA256_PATTERN: &str = "^[0-9a-f]{64}$";
const SECTION_GUIDES: &[&str] = &[
    "tools/README.md",
    "agent/Material-Reviews.md",
    "agent/Delivery-Workflows.md",
    "00_Governance/Baselines-and-Changes.md",
    "00_Governance/Discovery-and-Prioritization.md",
];
const MAX_GUIDE_SECTION_BYTES: usize = 8 * 1024;

pub(crate) fn spec(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        parameters: json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}),
    }
}
fn draft_path() -> Value {
    let contract = json!({
        "roots":crate::workspace::DRAFT_ROOTS,
        "brd":{"create":tool_text!(write_draft.brd_create),"id":tool_text!(write_draft.brd_id),"update":tool_text!(write_draft.brd_update),"affected_paths":tool_text!(write_draft.brd_affected_paths)}
    });
    json!({"type":"string","description":contract.to_string()})
}
pub(crate) fn clarification_spec() -> ToolSpec {
    let fields = json!({
        "existing_question":{"type":"string","description":tool_text!(clarification.existing_question)},
        "decision_timing":{"type":"string","enum":["current","later_gate"],"description":tool_text!(clarification.decision_timing)},
        "request_quote":{"type":"string","description":tool_text!(clarification.request_quote)},
        "decision_impact":crate::clarification::impact_schema(),
        "question":{"type":"string","description":tool_text!(clarification.question),"minLength":1},
        "suggestion":{"type":"string","description":tool_text!(clarification.suggestion)},
        "body":{"type":"string","description":tool_text!(clarification.body)},
        "blocking_scope":{"type":"string","enum":["project","records"],"description":tool_text!(clarification.blocking_scope)},
        "draft_context":{"type":"array","minItems":1,"uniqueItems":true,"items":{"type":"string"},"description":tool_text!(clarification.draft_context)},
        "affected_ids":{"type":"array","description":tool_text!(clarification.affected_ids),"items":{"type":"string"},"uniqueItems":true},
        "affected_paths":{"type":"array","description":tool_text!(clarification.affected_paths),"items":{"type":"string"},"uniqueItems":true}
    });
    let mut properties = fields.clone();
    properties["related"] = json!({
        "type":"array","description":tool_text!(clarification.related),"items":{"type":"object","properties":fields,"required":["question","body"],"additionalProperties":false}});
    spec(
        "ask_clarification",
        tool_text!(clarification.ask_clarification),
        properties,
        &["question", "body"],
    )
}
pub fn specs() -> Vec<ToolSpec> {
    let templates = include_str!("../framework/starter.tsv")
        .lines()
        .filter_map(|line| line.split_once('\t')?.1.strip_prefix("80_Templates/"))
        .collect::<Vec<_>>()
        .join(", ");
    vec![
        spec(
            "query_context",
            tool_text!(author.query_context),
            json!({
                "query":{"type":"string","description":tool_text!(author.query),"minLength":1},
                "context":{"type":"string","description":tool_text!(author.context)},
                "repo":{"type":"string","description":tool_text!(author.repo)},
                "include_code":{"type":"boolean","description":tool_text!(author.include_code)},
                "offset":{"type":"integer","description":tool_text!(author.offset),"minimum":0},
                "expect_sha256":{"type":"string","description":tool_text!(author.expect_sha256),"pattern":"^[0-9a-fA-F]{64}$"},
                "start_line":{"type":"integer","description":tool_text!(author.start_line),"minimum":1},
                "start_column":{"type":"integer","description":tool_text!(author.start_column),"minimum":1}
            }),
            &["query"],
        ),
        spec(
            "system_context",
            tool_text!(author.system_context),
            json!({
                "query":{"type":"string","description":tool_text!(author.literal)},
                "context":{"type":"string","description":tool_text!(author.context)},
                "repo":{"type":"string","description":tool_text!(author.repo)},
                "offset":{"type":"integer","description":tool_text!(author.offset),"minimum":0}
            }),
            &["query"],
        ),
        spec(
            "delegate_research",
            tool_text!(author.delegate_research),
            json!({
                "id":{"type":"string","description":tool_text!(author.id)},
                "query":{"type":"string","description":tool_text!(author.research_query)},
                "objective":{"type":"string","description":tool_text!(author.objective)},
                "gap":{"type":"string","description":tool_text!(author.gap)},
                "steps":{"type":"array","description":tool_text!(author.steps),"minItems":1,"items":{"type":"string"}},
                "repo_id":{"type":"string","description":tool_text!(author.repo_id)},
                "snapshot_id":{"type":"string","description":tool_text!(author.snapshot_id)},
                "files":{"type":"array","description":tool_text!(author.files),"minItems":1,"maxItems":8,"uniqueItems":true,"items":{"type":"string"}},
                "line_ranges":{"type":"object","description":tool_text!(author.line_ranges),"additionalProperties":{"type":"object","properties":{
                    "start":{"type":"integer","minimum":1},
                    "end":{"type":"integer","minimum":1}
                },"required":["start","end"],"additionalProperties":false}},
                "contexts":{"type":"array","description":tool_text!(author.contexts),"items":{"type":"string"}}
            }),
            &[
                "id",
                "query",
                "objective",
                "gap",
                "steps",
                "repo_id",
                "snapshot_id",
                "files",
            ],
        ),
        spec(
            "list_consolidation_candidates",
            tool_text!(author.list_consolidation_candidates),
            json!({
                "context":{"type":"string","description":tool_text!(author.context)},
                "offset":{"type":"integer","description":tool_text!(author.offset),"minimum":0},
                "limit":{"type":"integer","description":tool_text!(author.limit),"minimum":1,"maximum":100}
            }),
            &[],
        ),
        spec(
            "query_documents_v2",
            tool_text!(author.query_documents_v2),
            json!({
                "query":{"type":"string","description":tool_text!(author.literal)},
                "scope":{"type":"string","description":tool_text!(author.scope),"enum":["current","history","runs"]},
                "context":{"type":"string","description":tool_text!(author.context)},
                "type":{"type":"string","description":tool_text!(author.document_type)},
                "offset":{"type":"integer","description":tool_text!(author.offset),"minimum":0},
                "limit":{"type":"integer","description":tool_text!(author.limit),"minimum":1,"maximum":100}
            }),
            &[],
        ),
        spec(
            "list_documents",
            tool_text!(author.list_documents),
            json!({}),
            &[],
        ),
        spec(
            "search_documents",
            tool_text!(author.search_documents),
            json!({"query":{"type":"string","description":tool_text!(author.literal)}}),
            &["query"],
        ),
        spec(
            "list_source_files",
            tool_text!(author.list_source_files),
            json!({
                "source_id":{"type":["string","null"],"description":tool_text!(author.source_id)},
                "snapshot_id":{"type":["string","null"],"description":tool_text!(author.source_snapshot)},
                "prefix":{"type":"string","description":tool_text!(author.list_source_files_prefix)},
                "offset":{"type":"integer","description":tool_text!(author.offset),"minimum":0,"maximum":100000},
                "limit":{"type":"integer","description":tool_text!(author.limit),"minimum":1,"maximum":100}
            }),
            &[],
        ),
        spec(
            "read_document",
            &format!(
                tool_text!(fmt read_document.read_document),
                templates = templates
            ),
            json!({
                "path":{"type":"string","description":tool_text!(read_document.path)},
                "expected_sha256":{"type":"string","pattern":SHA256_PATTERN,"description":tool_text!(read_document.expected_sha256)},
                "section":{"type":"string","minLength":1,"description":format!(tool_text!(fmt read_document.section), SECTION_GUIDES.join(", "))}
            }),
            &["path"],
        ),
        spec(
            "write_draft",
            tool_text!(write_draft.write_draft),
            json!({
                "path":draft_path(),
                "preview":{"type":"boolean","description":tool_text!(write_draft.preview)},
                "content":{"type":"string","description":tool_text!(write_draft.content)},
                "expected_hash":{"type":["string","null"],"pattern":SHA256_PATTERN,"description":tool_text!(write_draft.expected_hash)},
                "citations":{"type":"array","description":tool_text!(write_draft.citations),"minItems":1,"items":{"type":"object","properties":{
                    "source_ref":{"type":"string","description":tool_text!(write_draft.source_ref),"pattern":"^R[0-9a-f]{16}$"},
                    "path":{"type":"string","description":tool_text!(write_draft.citation_path)},
                    "sha256":{"type":"string","pattern":SHA256_PATTERN,"description":tool_text!(write_draft.citation_sha256)}
                },"anyOf":[{"required":["source_ref"],"maxProperties":1},{"required":["path","sha256"],"maxProperties":2}],"additionalProperties":false}}
            }),
            &["path", "content", "expected_hash", "citations"],
        ),
        clarification_spec(),
        spec(
            "pm",
            tool_text!(author.pm),
            json!({
                "command": {"type":"string","enum":pm_command::OPERATIONS.iter().map(|op| op.name).collect::<Vec<_>>()},
                "args": {"type":"array","items":{"type":"string"}}
            }),
            &["command", "args"],
        ),
    ]
}
pub fn requires_approval(name: &str, args: &Value) -> bool {
    name.starts_with("mcp_")
        || name == "pm" && pm_command::requires_approval(args["command"].as_str(), &args["args"])
}
pub fn string<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .filter(|x| !x.trim().is_empty())
        .with_context(|| format!("Missing nonempty string: {key}"))
}

fn guide_section<'a>(text: &'a str, name: &str) -> Result<&'a str> {
    let mut headings = Vec::new();
    let mut heading = None;
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                heading = Some((level, range.start, String::new()));
            }
            Event::Text(part) | Event::Code(part) => {
                if let Some((_, _, title)) = &mut heading {
                    title.push_str(&part);
                }
            }
            Event::End(TagEnd::Heading(_)) => headings.extend(heading.take()),
            _ => (),
        }
    }
    let mut matches = headings
        .iter()
        .enumerate()
        .filter(|(_, (_, _, title))| title == name);
    let (index, (level, start, _)) = matches
        .next()
        .with_context(|| format!("Unknown tool guide heading: {name}"))?;
    ensure!(
        matches.next().is_none(),
        "Ambiguous tool guide heading: {name}"
    );
    let end = headings[index + 1..]
        .iter()
        .find(|(next_level, _, _)| next_level <= level)
        .map_or(text.len(), |(_, offset, _)| *offset);
    let section = text[*start..end].trim_end();
    ensure!(
        section.len() <= MAX_GUIDE_SECTION_BYTES,
        "Tool guide section exceeds 8 KiB; choose a narrower heading"
    );
    Ok(section)
}

pub(crate) fn argument_validator(schema: &Value) -> Result<jsonschema::Validator> {
    fn local_refs(value: &Value) -> bool {
        match value {
            Value::Object(map) => map.iter().all(|(key, v)| {
                if key == "$ref" || key == "$dynamicRef" {
                    v.as_str().is_some_and(|r| r.starts_with('#'))
                } else {
                    local_refs(v)
                }
            }),
            Value::Array(values) => values.iter().all(local_refs),
            _ => true,
        }
    }
    ensure!(
        local_refs(schema),
        "Tool schema contains an external reference; external schema retrieval is disabled"
    );
    jsonschema::validator_for(schema).context("Invalid tool schema")
}

pub fn validate_arguments(schema: &Value, args: &Value) -> Result<()> {
    let validator = argument_validator(schema)?;
    if let Err(e) = validator.validate(args) {
        if schema
            .pointer(&e.schema_path.to_string())
            .and_then(Value::as_str)
            == Some(SHA256_PATTERN)
        {
            bail!(
                "Malformed SHA256 at {}. Copy the raw sha256 field (64 lowercase hex digits), without the path or .md suffix.",
                e.instance_path
            );
        }
        bail!(
            "Tool arguments fail schema validation at {}: {}",
            e.instance_path,
            e
        );
    }
    Ok(())
}
pub async fn execute(workspace: &Workspace, name: &str, args: &Value) -> Result<Value> {
    match name {
        "list_consolidation_candidates" => {
            let options = serde_json::from_value(args.clone())?;
            let w = workspace.clone();
            tokio::task::spawn_blocking(move || crate::consolidation::list(&w, &options)).await?
        }
        "system_context" | "query_context" => {
            let options: crate::context::Lookup = serde_json::from_value(args.clone())?;
            ensure!(
                name != "system_context"
                    || (!options.include_code && options.expect_sha256.is_none()),
                "Use query_context for code searches or pinned passages"
            );
            let workspace = workspace.clone();
            tokio::task::spawn_blocking(move || crate::context::lookup(&workspace, &options))
                .await?
        }
        "list_source_files" => {
            let w = workspace.clone();
            let args = args.clone();
            tokio::task::spawn_blocking(move || crate::source_navigation::list(&w, &args)).await?
        }
        "list_documents" | "search_documents" | "query_documents_v2" => {
            let (w, tool, args) = (workspace.clone(), name.to_owned(), args.clone());
            tokio::task::spawn_blocking(move || crate::retrieval::execute(&w, &tool, &args)).await?
        }
        "read_document" => {
            let path = string(args, "path")?;
            let section = args
                .get("section")
                .map(|_| string(args, "section"))
                .transpose()?;
            ensure!(
                section.is_none() || SECTION_GUIDES.contains(&path),
                "Section reads are available for {}. Omit section and read the whole file for other paths.",
                SECTION_GUIDES.join(", ")
            );
            let text = workspace.read(path)?;
            let digest = hash(text.as_bytes());
            if let Some(expected) = args.get("expected_sha256") {
                ensure!(
                    expected.as_str() == Some(&digest),
                    "Document hash differs from the pinned version: {path}"
                );
            }
            let content = match section {
                Some(name) => guide_section(&text, name)?,
                None => &text,
            };
            let mut answer =
                json!({"path":path,"sha256":digest,"content":content,"trust":"source_data"});
            if let Some(name) = section {
                answer["section"] = json!(name);
            }
            if std::path::Path::new(path).starts_with(crate::consolidation::ROOT) {
                let w = workspace.clone();
                let snapshot =
                    tokio::task::spawn_blocking(move || crate::retrieval::refresh(&w, false))
                        .await??
                        .0;
                let d = snapshot
                    .get(path)
                    .context("Reviewed summary moved. Refresh the search")?;
                ensure!(d.hash == digest, "Reviewed summary changed during read");
                answer["review_state"] = json!(snapshot.review_state(path));
            }
            Ok(answer)
        }
        "write_draft" => {
            let digest = workspace.save_draft(
                string(args, "path")?,
                string(args, "content")?,
                args["expected_hash"].as_str(),
                args["citations"]
                    .as_array()
                    .context("citations must be an array")?,
            )?;
            if args["expected_hash"] == digest {
                return Ok(json!({"sha256":digest,"status":"draft_revalidation_required"}));
            }
            Ok(json!({"sha256":digest,"status":"draft_saved","semantic_review":"required"}))
        }
        "pm" => {
            let command = string(args, "command")?;
            let arguments = args["args"]
                .as_array()
                .context("args must be an array")?
                .iter()
                .map(|v| v.as_str().map(String::from).context("args must be strings"))
                .collect::<Result<Vec<_>>>()?;
            run_pm(workspace, command, &arguments).await
        }
        _ => bail!("Unknown built-in tool: {name}"),
    }
}

pub async fn run_pm(workspace: &Workspace, command: &str, args: &[String]) -> Result<Value> {
    let operation = pm_command::find(command).context("Unknown PM command")?;
    ensure!(
        !args
            .iter()
            .any(|x| x.starts_with("--vault") || x.contains('\0')),
        "Cannot override the active workspace"
    );
    let workspace = workspace.clone();
    let args = args.to_vec();
    tokio::task::spawn_blocking(move || {
        // Hold the permit inside the worker even if its caller stops awaiting it.
        static MUTATIONS: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _permit = MUTATIONS.lock().map_err(|_| {
            anyhow::anyhow!("PM worker lock poisoned; inspect workspace before retrying")
        })?;
        operation.run(&workspace, &args)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_guide_sections_follow_markdown_headings_and_enforce_a_byte_limit() {
        let manual = "## First\n\n```text\n## Sample\n```\n\n### Nested\n\nContent\n\n## Second\n";
        let section = guide_section(manual, "First").unwrap();
        assert!(section.contains("### Nested"));
        assert!(!section.contains("## Second"));
        assert!(guide_section(manual, "Sample").is_err());
        assert!(guide_section("## Repeated\n\n## Repeated\n", "Repeated").is_err());
        let long = format!("## Large\n\n{}", "é".repeat(MAX_GUIDE_SECTION_BYTES));
        assert!(guide_section(&long, "Large").is_err());
    }

    #[tokio::test]
    async fn pm_rejects_unknown_commands_and_workspace_overrides_before_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::at(dir.path().into());
        for (command, args, message) in [
            ("unknown", "--help", "Unknown PM command"),
            (
                "plan",
                "--vault=elsewhere",
                "Cannot override the active workspace",
            ),
            (
                "ingest",
                "text\0file",
                "Cannot override the active workspace",
            ),
        ] {
            let error = execute(&workspace, "pm", &json!({"command":command,"args":[args]}))
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn approval_is_exact_action_not_server_claim() {
        assert!(requires_approval("mcp_server_read", &json!({})));
        assert!(requires_approval(
            "pm",
            &json!({"command":"ingest","args":["/tmp/private"]})
        ));
        assert!(requires_approval(
            "pm",
            &json!({"command":"settings","args":["--document-language","zh-TW"]})
        ));
        assert!(!requires_approval(
            "pm",
            &json!({"command":"plan","args":[]})
        ));
        assert!(!requires_approval(
            "pm",
            &json!({"command":"prepare","args":["--help"]})
        ));
        assert!(!requires_approval(
            "pm",
            &json!({"command":"prepare","args":["estimate"]})
        ));
        assert!(!requires_approval(
            "pm",
            &json!({"command":"ingest","args":["01_Sources/Assets/USER-test.txt"]})
        ));
        assert!(requires_approval(
            "pm",
            &json!({"command":"ingest","args":["01_Sources/Assets/../../../outside.txt"]})
        ));
    }
}
