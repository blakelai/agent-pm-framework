//! Bounded UTF-8 excerpts. Coordinates count characters and use one-based lines.
use anyhow::{Result, ensure};
use serde_json::{Value, json};

const CHARACTERS: usize = 1800;
const LINES: usize = 12;

pub(super) fn window(text: &str, line: usize, column: usize) -> Result<Value> {
    ensure!(line > 0 && column > 0, "Passage coordinates start at 1");
    let mut lines = text.lines().skip(line - 1).peekable();
    if text.is_empty() && line == 1 && column == 1 {
        return Ok(json!({"start":1,"column":1,"end":0,"text":"","truncated":false,"next":null}));
    }
    ensure!(lines.peek().is_some(), "Start line is outside the source");
    let mut output = String::new();
    let mut remaining = CHARACTERS;
    let mut next = None;
    let mut end = line;
    for index in 0..LINES {
        let Some(value) = lines.next() else { break };
        let first = if index == 0 { column } else { 1 };
        let byte = if first == 1 {
            0
        } else {
            value
                .char_indices()
                .nth(first - 1)
                .map(|(pos, _)| pos)
                .ok_or_else(|| anyhow::anyhow!("Start column is outside the line"))?
        };
        if index > 0 {
            output.push('\n');
            remaining -= 1;
        }
        let mut chars = value[byte..].chars();
        output.extend(chars.by_ref().take(remaining));
        end = line + index;
        if chars.next().is_some() {
            next = Some(json!({"start_line":end,"start_column":first+remaining}));
            break;
        }
        remaining -= value[byte..].chars().count();
        if lines.peek().is_some() && (remaining <= 1 || index + 1 == LINES) {
            next = Some(json!({"start_line":end+1,"start_column":1}));
            break;
        }
    }
    Ok(
        json!({"start":line,"column":column,"end":end,"text":output,"next":next,
        "truncated":line>1 || column>1 || next.is_some()}),
    )
}

pub(super) fn excerpt(text: &str, query: &str) -> Value {
    let position = text.lines().enumerate().find_map(|(index, line)| {
        let normalized = line.to_lowercase();
        let byte = normalized.find(query)?;
        // The byte offset in lowercase text can differ from the original (e.g. İ).
        let mut folded = 0;
        let preceding = line
            .chars()
            .take_while(|ch| {
                if folded >= byte {
                    return false;
                }
                folded += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
                true
            })
            .count();
        Some((index + 1, preceding.saturating_sub(80) + 1))
    });
    let (line, column) = position.unwrap_or((1, 1));
    window(text, line, column).expect("Match coordinates originate in this text")
}

/// Preserve every citation while emitting a passage's text just once per response.
pub(super) fn deduplicate(rows: &mut [Value]) {
    use std::collections::BTreeMap;
    let mut seen = BTreeMap::new();
    let mut budget = 16_000;
    let mut visit = |obj: &mut Value| {
        let (Some(path), Some(sha), Some(text)) = (
            obj["path"].as_str(),
            obj["sha256"]
                .as_str()
                .or_else(|| obj["source_sha256"].as_str()),
            obj["excerpt"]["text"].as_str(),
        ) else {
            return;
        };
        let key = (
            path.to_owned(),
            sha.to_owned(),
            obj["line_basis"].as_str().unwrap_or("file").to_owned(),
            obj["excerpt"]["start"].as_u64(),
            obj["excerpt"]["column"].as_u64().unwrap_or(1),
            text.to_owned(),
        );
        let length = text.chars().count();
        let next = seen.len() + 1;
        let snippet = obj["excerpt"].as_object_mut().unwrap();
        if let Some(id) = seen.get(&key) {
            snippet.remove("text");
            snippet.insert("text_ref".into(), json!(id));
        } else if length > budget {
            snippet.remove("text");
            snippet.insert("omitted_reason".into(), json!("passage_budget"));
        } else {
            budget -= length;
            seen.insert(key, next);
            snippet.insert("passage_id".into(), json!(next));
        }
    };
    for row in rows {
        visit(row);
        if let Some(primary) = row.get_mut("source") {
            visit(primary);
        }
        for pin in row
            .get_mut("sources")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            visit(pin);
        }
    }
}
