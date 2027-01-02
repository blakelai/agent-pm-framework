//! Navigation tokens expand in prose only. They never add evidence or relations.
use super::*;
use pulldown_cmark::{Event, Options, Parser, Tag};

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
// A Markdown destination is already a link. Never persist an ephemeral
// handle there, or render a second link inside it.
fn portable(dest: &str, offset: usize) -> Result<()> {
    if dest.starts_with("//") || reqwest::Url::parse(dest).is_ok() {
        return Ok(());
    }
    let local = crate::okf::decode(dest);
    let ephemeral = local.split(['/', '?', '#', '=', '&']).any(|part| {
        part.strip_prefix('R')
            .is_some_and(|id| id.len() == 20 && id.bytes().all(|b| b.is_ascii_hexdigit()))
    });
    ensure!(
        !ephemeral && !local.contains("{{link:"),
        "content at byte {offset}: a Markdown destination cannot contain a session reference. Replace the entire link with standalone {{{{link:SOURCE_REF|label}}}} using the current source_ref from read, or use a relative Vault path."
    );
    Ok(())
}

pub(super) fn render(w: &Workspace, state: &State, path: &str, body: &str) -> Result<String> {
    let parser = Parser::new_ext(
        body,
        Options::ENABLE_WIKILINKS
            | Options::ENABLE_TABLES
            | Options::ENABLE_MATH
            | Options::ENABLE_FOOTNOTES,
    );
    let mut excluded = Vec::new();
    for (_, definition) in parser.reference_definitions().iter() {
        portable(&definition.dest, definition.span.start)?;
        excluded.push(definition.span.clone());
    }
    for (event, range) in parser.into_offset_iter() {
        if let Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) = event {
            portable(&dest_url, range.start)?;
            excluded.push(range);
        }
    }
    if !body.contains("{{link:") {
        return Ok(body.into());
    }
    excluded.extend(crate::markdown::literal_ranges(body));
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
