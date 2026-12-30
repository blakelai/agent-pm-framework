//! User-facing projections of tool data. Original calls/results stay in session history.
use crate::provider::Call;
use serde_json::Value;

pub(super) struct Presentation {
    pub title: String,
    pub preview: String,
    pub body: String,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

pub(super) fn action(call: &Call) -> String {
    let args = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    match call.name.as_str() {
        "search" => format!(
            msg!(fmt tool_display.search_documents_by_keyword),
            text(&args, "query")
        ),
        "read" => format!(msg!(fmt tool_display.read_document), args["target"]),
        "write_draft" if args["target"].is_string() => {
            format!(msg!(fmt tool_display.save_draft), text(&args, "target"))
        }
        "ask_clarification" if args["questions"].is_array() => format!(
            msg!(fmt tool_display.ask_for_clarification),
            text(&args["questions"][0], "question")
        ),
        "update_plan" | "propose_decision" => call.name.replace('_', " "),
        "query_context" => format!(
            msg!(fmt tool_display.read_project_context),
            text(&args, "query")
        ),
        "system_context" => format!(
            msg!(fmt tool_display.find_system_context),
            text(&args, "query")
        ),
        "delegate_research" => format!(msg!(fmt tool_display.research), text(&args, "objective")),
        "query_documents_v2" => msg!(tool_display.find_project_documents).into(),
        "list_consolidation_candidates" => {
            msg!(tool_display.find_notes_for_consolidation_review).into()
        }
        "list_documents" => msg!(tool_display.list_project_documents).into(),
        "search_documents" => format!(
            msg!(fmt tool_display.search_documents_by_keyword),
            text(&args, "query")
        ),
        "list_source_files" => {
            if text(&args, "source_id").is_empty() {
                msg!(tool_display.list_registered_sources).into()
            } else {
                format!(
                    msg!(fmt tool_display.list_source_files),
                    text(&args, "source_id")
                )
            }
        }
        "read_document" => format!(msg!(fmt tool_display.read_document), text(&args, "path")),
        "write_draft" => format!(msg!(fmt tool_display.save_draft), text(&args, "path")),
        "ask_clarification" => format!(
            msg!(fmt tool_display.ask_for_clarification),
            text(&args, "question")
        ),
        "resolve_clarification" => format!(
            msg!(fmt tool_display.resolve_clarification),
            text(&args, "path")
        ),
        "pm" => pm_action(text(&args, "command")).into(),
        _ => format!(msg!(fmt tool_display.external_tool), call.name),
    }
}

fn pm_action(command: &str) -> &'static str {
    crate::pm_command::find(command).map_or(msg!(tool_display.run_project_operation), |op| op.title)
}

pub(super) fn failed(value: &Value) -> bool {
    matches!(value["status"].as_str(), Some("rejected" | "failed"))
        || value.get("error").is_some_and(|v| !v.is_null())
        || value["success"] == false
        || value["successful"] == false
        || value["exit_code"].as_i64().is_some_and(|n| n != 0)
}

fn status(value: &Value) -> String {
    if failed(value) {
        return msg!(tool_display.error_reported).into();
    }
    match text(value, "status") {
        "draft_saved" => msg!(tool_display.draft_saved_review_required).into(),
        "waiting_for_user" => msg!(tool_display.waiting_for_your_answer).into(),
        "blocked_by_clarification" => msg!(tool_display.blocked_by_clarification).into(),
        "blocked_by_grounding" => msg!(tool_display.blocked_by_source_support_review).into(),
        "" => msg!(tui.result_recorded).into(),
        other => other.replace('_', " "),
    }
}

pub(super) fn present(
    call: &Call,
    state: &str,
    result: Option<&str>,
    workspace: Option<&crate::workspace::Workspace>,
) -> Presentation {
    let args = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let value = result.and_then(|s| serde_json::from_str::<Value>(s).ok());
    let outcome = value.as_ref().map(status).unwrap_or_else(|| state.into());
    let mut preview = String::new();
    let mut body = format!(
        msg!(fmt tool_display.tool_request),
        call.name,
        describe(&args)
    );
    if args.is_null() && !call.arguments.trim().is_empty() {
        body.push_str(msg!(tool_display.request_could_not_be_interpreted_inspect));
    }
    if let Some(value) = &value {
        body.push_str("\n\nResult\n");
        match call.name.as_str() {
            "list_documents" | "search_documents" if value.is_array() => {
                let rows = value.as_array().unwrap();
                let count = rows.len();
                let count_label = if call.name == "search_documents" && count >= 60 {
                    format!(
                        msg!(fmt tool_display.documents_returned_search_limit_reached_total),
                        count = count
                    )
                } else {
                    format!(msg!(fmt tool_display.documents_found), count = count)
                };
                preview = count_label.clone();
                if !rows.is_empty() {
                    preview.push('\n');
                    preview.push_str(&names(rows));
                }
                body.push_str(&count_label);
                body.push('\n');
                body.push_str(&describe_result(value));
            }
            "query_documents_v2" if value["documents"].is_array() => {
                let rows = value["documents"].as_array().unwrap();
                preview = format!(
                    msg!(fmt tool_display.of_documents),
                    rows.len(),
                    value["total"],
                    names(rows)
                );
                body.push_str(&describe_result(value));
            }
            "list_source_files" if !failed(value) => {
                let rows = value["files"].as_array().or(value["sources"].as_array());
                if let Some(rows) = rows {
                    preview = format!(msg!(fmt tool_display.entries_returned), rows.len());
                    if let Some(total) = value["total"].as_u64() {
                        preview.push_str(&format!(
                            msg!(fmt tool_display.in_selected_scope),
                            total = total
                        ));
                    }
                    if !value["next_offset"].is_null() {
                        preview.push_str(msg!(tool_display.more_pages_available));
                    }
                    preview.push_str(&format!("\n{}", names(rows)));
                }
                body.push_str(msg!(tool_display.listing_only_file_contents_have_not));
                body.push_str(&describe_result(value));
            }
            "read_document" if value["content"].is_string() && !failed(value) => {
                let content = text(value, "content");
                preview = format!(
                    msg!(fmt tool_display.lines_read),
                    content.lines().count(),
                    excerpt(content)
                );
                body.push_str(&format!(
                    msg!(fmt tool_display.file_sha256_document_content),
                    text(value, "path"),
                    text(value, "sha256"),
                    content
                ));
            }
            "write_draft" if matches!(value["status"].as_str(), Some("draft_saved" | "saved")) => {
                preview = if args["expected_hash"].is_string() || args["base_ref"].is_string() {
                    msg!(tool_display.draft_update_saved)
                } else {
                    msg!(tool_display.new_draft_saved)
                }
                .into();
                preview.push_str(msg!(tool_display.human_semantic_review_is_still_required));
                body.push_str(&preview);
                body.push('\n');
                body.push_str(&describe_result(value));
            }
            "ask_clarification" if value["status"] == "waiting_for_user" => {
                preview = format!(
                    "{}\n{}",
                    text(&args, "question"),
                    text(value, "question_path")
                );
                body.push_str(&describe_result(value));
            }
            "resolve_clarification" => {
                preview = text(&args, "resolution").into();
                body.push_str(&describe_result(value));
            }
            "pm" if args["command"] == "validate"
                && let Some(report) = crate::validation::human_report(value, workspace) =>
            {
                preview = report.lines().next().unwrap_or_default().into();
                body.push_str(&report);
            }
            "pm" => {
                preview = pm_preview(value);
                let mut details = value.clone();
                let mut reports = vec![];
                if let Some(rows) = details.get_mut("reports").and_then(Value::as_array_mut) {
                    for report in rows {
                        let path = text(report, "path").to_owned();
                        if let Some(fields) = report.as_object_mut()
                            && let Some(Value::String(content)) = fields.remove("content")
                        {
                            reports.push(format!(
                                msg!(fmt tool_display.report),
                                path = path,
                                content = content
                            ));
                        }
                    }
                }
                body.push_str(&describe_result(&details));
                if !reports.is_empty() {
                    body.push_str(msg!(tool_display.report_content));
                    body.push_str(&reports.join("\n\n"));
                }
            }
            _ => {
                body.push_str(&describe_result(value));
            }
        }
        if failed(value) {
            preview = value.get("error").map(describe).unwrap_or_else(|| {
                format!(
                    msg!(fmt tool_display.exit_code),
                    value["exit_code"],
                    text(value, "stderr")
                )
            });
        } else if text(value, "status").starts_with("blocked_") {
            preview = format!("{}\n{}", status(value), text(value, "question_path"));
        }
        if preview.trim().is_empty() {
            preview = describe_result(value);
        }
    } else if let Some(result) = result {
        // Legacy and external text results are still readable, without a JSON envelope.
        preview = excerpt(result);
        body.push_str(&format!(msg!(fmt tool_display.result), result = result));
    } else {
        preview = describe(&args);
    }
    bound(&mut body, 120_000);
    bound(&mut preview, 2_000);
    let needs_attention = state == "Approval required"
        || state.starts_with("Stopped")
        || value.as_ref().is_some_and(|v| {
            failed(v)
                || text(v, "status").starts_with("blocked_")
                || v["status"] == "waiting_for_user"
        });
    Presentation {
        title: if needs_attention {
            format!("{outcome} · {}", action(call))
        } else {
            format!("{} · {outcome}", action(call))
        },
        preview,
        body,
    }
}

fn names(rows: &[Value]) -> String {
    let labels = rows
        .iter()
        .take(3)
        .map(|v| {
            ["title", "source_path", "path", "id"]
                .iter()
                .find_map(|key| v[key].as_str())
                .unwrap_or(msg!(tool_display.unnamed_entry))
        })
        .collect::<Vec<_>>()
        .join(" · ");
    if rows.len() > 3 {
        format!(msg!(fmt tool_display.more), rows.len() - 3, labels = labels)
    } else {
        labels
    }
}

fn excerpt(content: &str) -> String {
    content
        .lines()
        .filter(|s| !s.trim().is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
}

fn pm_preview(value: &Value) -> String {
    let mut lines = vec![];
    if let Some(counts) = value.get("counts") {
        lines.push(describe(counts));
    }
    if let Some(reports) = value["reports"].as_array() {
        for report in reports.iter().take(2) {
            lines.push(format!(
                msg!(fmt tool_display.report_path),
                text(report, "path")
            ));
        }
    }
    if lines.is_empty() {
        let stdout = text(value, "stdout");
        if !stdout.trim().is_empty() {
            lines.push(excerpt(stdout));
        }
    }
    lines.join("\n")
}

/// Plain field/value layout, including all approval arguments. No data is interpreted
/// as terminal instructions or Markdown. Bounded to protect the display projection.
pub(super) fn describe(value: &Value) -> String {
    describe_data(value, false)
}
fn describe_result(value: &Value) -> String {
    describe_data(value, true)
}
fn describe_data(value: &Value, decode_text: bool) -> String {
    fn visit(value: &Value, depth: usize, out: &mut String, decode_text: bool) {
        if out.len() > 120_000 {
            return;
        }
        if depth > 12 {
            out.push_str(msg!(tool_display.further_nested_details_are_available_in));
            return;
        }
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    if out.len() > 120_000 {
                        break;
                    }
                    out.push_str(&"  ".repeat(depth));
                    let label = key.replace('_', " ");
                    out.push_str(&label);
                    out.push(':');
                    if value.is_object() || value.is_array() {
                        out.push('\n');
                        visit(value, depth + 1, out, decode_text);
                    } else {
                        out.push(' ');
                        visit(value, depth + 1, out, decode_text);
                    }
                }
                if fields.is_empty() {
                    out.push_str("None\n");
                }
            }
            Value::Array(rows) => {
                if rows.is_empty() {
                    out.push_str(msg!(tool_display.no_entries));
                }
                for (i, row) in rows.iter().enumerate() {
                    if out.len() > 120_000 {
                        break;
                    }
                    out.push_str(&format!("{}{}. ", "  ".repeat(depth), i + 1));
                    if row.is_object() || row.is_array() {
                        out.push('\n');
                    }
                    visit(row, depth + 1, out, decode_text);
                }
            }
            Value::String(s) => {
                if decode_text
                    && let Ok(nested) = serde_json::from_str::<Value>(s)
                    && (nested.is_object() || nested.is_array())
                {
                    out.push('\n');
                    visit(&nested, depth + 1, out, decode_text);
                } else {
                    let mut s = s.clone();
                    bound(&mut s, 120_000);
                    out.push_str(&s);
                    out.push('\n');
                }
            }
            Value::Null => out.push_str(msg!(tool_display.null_not_provided)),
            Value::Bool(b) => out.push_str(if *b { "true\n" } else { "false\n" }),
            Value::Number(n) => out.push_str(&format!("{n}\n")),
        }
    }
    let mut out = String::new();
    visit(value, 0, &mut out, decode_text);
    bound(&mut out, 120_000);
    out.trim_end().into()
}

fn bound(text: &mut String, limit: usize) {
    if text.len() > limit {
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(msg!(
            tool_display.display_shortened_complete_data_remains_in
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn present(call: &Call, state: &str, result: Option<&str>) -> Presentation {
        super::present(call, state, result, None)
    }
    use serde_json::json;

    fn call(name: &str, args: Value) -> Call {
        Call {
            execution_id: None,
            id: "fixture".into(),
            name: name.into(),
            arguments: args.to_string(),
        }
    }

    #[test]
    fn every_builtin_has_a_specific_action_and_readable_result() {
        for spec in crate::tools::specs() {
            let c = call(
                &spec.name,
                json!({"query":"付款", "path":"notes/[v1]**.md", "command":"validate", "question":"Which date?"}),
            );
            let p = present(
                &c,
                "Running",
                Some("{\"status\":\"recorded\",\"detail\":\"Evidence retained\"}"),
            );
            assert!(!p.title.starts_with("External tool"), "{}", spec.name);
            assert!(p.body.contains("Evidence retained"));
            assert!(!p.body.contains("{\"status\""));
        }
        assert!(
            action(&call("resolve_clarification", json!({"path":"Q1.md"})))
                .starts_with("Resolve clarification")
        );
        for command in crate::tools::specs()
            .into_iter()
            .find(|s| s.name == "pm")
            .unwrap()
            .parameters["properties"]["command"]["enum"]
            .as_array()
            .unwrap()
        {
            assert_ne!(
                pm_action(command.as_str().unwrap()),
                "Run project operation"
            );
        }
    }

    #[test]
    fn search_counts_do_not_claim_a_total_when_the_tool_limit_is_reached() {
        let c = call("search_documents", json!({"query":"付款"}));
        let p = present(
            &c,
            "Running",
            Some(&json!([{"title":"付款流程", "path":"付款.md"},{"title":"Refunds"}]).to_string()),
        );
        assert!(p.title.contains("付款"));
        assert!(p.preview.contains("2 documents found"));
        assert!(p.preview.contains("付款流程"));
        let rows = vec![json!({"title":"Match"}); 60];
        let p = present(&c, "Running", Some(&json!(rows).to_string()));
        assert!(p.preview.contains("total unknown"));
        assert!(p.preview.contains("+57 more"));
        assert!(
            present(&c, "Running", Some("[]"))
                .preview
                .contains("0 documents found")
        );
    }

    #[test]
    fn projections_keep_failures_pagination_and_review_requirements_visible() {
        let p = present(
            &call("pm", json!({"command":"validate"})),
            "Running",
            Some("{\"successful\":false,\"exit_code\":2,\"stderr\":\"Missing file\"}"),
        );
        assert!(p.title.contains("Error reported"));
        assert!(p.preview.contains("Missing file"));
        let p = present(
            &call("list_source_files", json!({"source_id":"S1"})),
            "Running",
            Some("{\"files\":[{\"path\":\"a.md\"}],\"total\":50,\"next_offset\":1}"),
        );
        assert!(p.preview.contains("more pages"));
        assert!(p.body.contains("contents have not been read"));
        let p = present(
            &call("write_draft", json!({"path":"draft.md"})),
            "Running",
            Some("{\"status\":\"draft_saved\"}"),
        );
        assert!(p.title.contains("review required"));
        assert!(p.preview.contains("Human semantic review"));
    }

    #[test]
    fn approval_arguments_and_legacy_results_are_readable_without_json() {
        let c = call(
            "mcp_docs_update",
            json!({"path":"**[file]**.md", "enabled":false, "ids":["A", "B"]}),
        );
        let p = present(&c, "Approval required", None);
        assert!(p.body.contains("**[file]**.md"));
        assert!(p.body.contains("enabled: false"));
        assert!(p.body.contains("A") && p.body.contains("B"));
        assert!(!p.body.contains("{\""));
        assert!(
            present(&c, "Result recorded", Some("Legacy text response"))
                .body
                .contains("Legacy text response")
        );
        // Unexpected historical result shapes still have a readable fallback.
        for result in ["null", "[]", "\"Legacy text\"", "{}"] {
            present(
                &call("pm", json!({"command":"status"})),
                "Result recorded",
                Some(result),
            );
        }
    }
}
