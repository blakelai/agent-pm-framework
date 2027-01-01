//! Navigation tokens expand in prose only. They never add evidence or relations.
use super::*;
use pulldown_cmark::{Event, Parser, Tag};

fn destination(from: &str, to: &str) -> String {
    let mut dir = from.split('/').collect::<Vec<_>>();
    dir.pop();
    let components = to.split('/').collect::<Vec<_>>();
    let shared = dir
        .iter()
        .zip(&components)
        .take_while(|(a, b)| a == b)
        .count();
    format!(
        "{}{}",
        "../".repeat(dir.len() - shared),
        crate::okf::encode(&components[shared..].join("/"))
    )
}
fn label(s: &str) -> Result<String> {
    ensure!(
        !s.trim().is_empty()
            && !s.chars().any(char::is_control)
            && !s.contains("{{")
            && !s.contains("}}"),
        "Use a single plain-text link label"
    );
    let mut text = String::new();
    for c in s.chars() {
        if c.is_ascii_punctuation() {
            text.push('\\');
        }
        text.push(c);
    }
    Ok(text)
}
pub(super) fn render(w: &Workspace, state: &State, path: &str, body: &str) -> Result<String> {
    if !body.contains("{{link:") {
        return Ok(body.into());
    }
    let mut excluded = crate::markdown::literal_ranges(body).collect::<Vec<_>>();
    excluded.extend(Parser::new(body).into_offset_iter().filter_map(|(e, r)| {
        matches!(e, Event::Start(Tag::Link { .. } | Tag::Image { .. })).then_some(r)
    }));
    let mut text = String::new();
    let mut last = 0;
    for (start, _) in body.match_indices("{{link:") {
        if excluded.iter().any(|r| r.contains(&start)) {
            continue;
        }
        ensure!(
            start >= last && !body[..start].ends_with('!'),
            "Use standalone navigation links, never nested links or embeds"
        );
        let (token, _) = body[start + 7..]
            .split_once("}}")
            .context("Unclosed link token")?;
        let (key, alias) = token
            .split_once('|')
            .map_or((token, None), |(k, t)| (k, Some(t)));
        let pin = authoring::pin(state, w, key)?;
        let dest = destination(path, &pin.path);
        let note = parse_note(&w.read(&pin.path)?).ok();
        let title = alias
            .or_else(|| note.as_ref()?.0["title"].as_str())
            .unwrap_or(&pin.path);
        text.push_str(&body[last..start]);
        text.push_str(&format!("[{}]({dest})", label(title)?));
        last = start + 7 + token.len() + 2;
    }
    text.push_str(&body[last..]);
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn navigation_is_relative_and_safe() {
        assert_eq!(
            destination("08_Verification/Cases/TC.md", "04_Requirements/PRD a#1.md"),
            "../../04_Requirements/PRD%20a%231.md"
        );
        assert_eq!(
            destination("04_Requirements/PRD.md", "04_Requirements/BRD.md"),
            "BRD.md"
        );
        assert!(label("a\nb").is_err());
        assert_eq!(label("](a)").unwrap(), r"\]\(a\)");
    }
}
