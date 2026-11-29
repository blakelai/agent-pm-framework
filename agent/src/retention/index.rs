//! Rebuildable monthly navigation for the verified shared archive.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use workspace::Document;

fn render(path: &str, body: &str) -> Result<String> {
    let title = path
        .rsplit('/')
        .next()
        .context("Missing index filename")?
        .trim_end_matches(".md");
    workspace::note(
        json!({"type":"agent_run_index","language":"en","title":title,
        "index_body_sha256":hash(body.trim().as_bytes())}),
        body,
    )
}

pub(super) fn managed(d: &Document) -> bool {
    d.path.starts_with(&format!("{}/", archive::INDEX))
        && render(&d.path, &d.body).is_ok_and(|expected| hash(expected.as_bytes()) == d.hash)
}

fn excerpt<'a>(meta: &'a Value, body: &'a str) -> &'a str {
    let mut lines = body.lines();
    let conclusion = meta["conclusion"].as_str().or_else(|| {
        lines.find(|line| {
            matches!(
                line.trim().to_ascii_lowercase().as_str(),
                "## conclusion" | "## outcome"
            )
        })?;
        lines
            .find(|line| !line.trim().is_empty())
            .filter(|line| !line.starts_with('#'))
    });
    conclusion.unwrap_or("Completed. See the Run for recorded evidence.")
}

// Run text is quoted as plain Markdown text so archived links keep their
// original meaning when a short excerpt is displayed in another directory.
fn plain(raw: &str) -> String {
    let mut text = String::new();
    for c in raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
    {
        if matches!(
            c,
            '\\' | '[' | ']' | '<' | '>' | '*' | '_' | '#' | '`' | '!'
        ) {
            text.push('\\');
        }
        text.push(c);
    }
    text
}

pub(super) fn rebuild(w: &Workspace) -> Result<()> {
    let mut months = BTreeMap::<String, Vec<(String, String)>>::new();
    for loc in archive::list(w, false)? {
        let data = archive::read(w, &loc, false)?;
        let (meta, body) = workspace::parse_note(std::str::from_utf8(&data)?)?;
        let path = loc.path(false);
        let relative = path
            .strip_prefix("90_Agent/")
            .context("Invalid archive path")?;
        let stage = plain(meta["stage"].as_str().unwrap_or("unspecified"));
        let row = format!(
            "- [RUN-{}](../{}) {}",
            loc.id,
            relative,
            plain(excerpt(&meta, &body))
        );
        months.entry(loc.month).or_default().push((stage, row));
    }
    let (docs, _) = crate::retrieval::refresh(w, false)?;
    let mut obsolete: BTreeSet<_> = docs
        .iter()
        .filter(|d| managed(d))
        .map(|d| d.path.clone())
        .collect();
    for (month, mut rows) in months {
        rows.sort();
        for (page, chunk) in rows.chunks(100).enumerate() {
            let path = format!("{}/Runs-{}-{}.md", archive::INDEX, month, page + 1);
            let mut body = format!("# Archived Runs for {month}\n");
            let mut section = None;
            for (stage, row) in chunk {
                if section != Some(stage) {
                    body.push_str(&format!("\n## {stage}\n\n"));
                    section = Some(stage);
                }
                body.push_str(row);
                body.push('\n');
            }
            let content = render(&path, &body)?;
            let target = w.path(&path)?;
            if obsolete.remove(&path) {
                let existing = fs::read(&target)?;
                ensure!(
                    hash(&existing) == docs.get(&path).unwrap().hash,
                    "Run index changed: {path}"
                );
                if existing != content.as_bytes() {
                    workspace::atomic_write(&target, content.as_bytes())?;
                    sync_parent(&target)?;
                }
            } else {
                publish(&target, content.as_bytes())?;
            }
        }
    }
    for path in obsolete {
        remove_verified(&w.path(&path)?, &docs.get(&path).unwrap().hash)?;
    }
    Ok(())
}
