//! Search Vault-relative paths on a worker so completion never walks files on the UI thread.
use super::completion::Item;
use crate::{
    vault_paths,
    workspace::{MAX_FILE, Workspace},
};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use walkdir::WalkDir;

const LIMIT: usize = 12;
const INDEX_LIFETIME: Duration = Duration::from_secs(2);

struct Entry {
    path: String,
    folded: String,
}

fn candidates(w: &Workspace) -> Vec<Entry> {
    WalkDir::new(&w.root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            let Ok(path) = entry.path().strip_prefix(&w.root) else {
                return false;
            };
            let Some(path) = path.to_str() else {
                return false;
            };
            !entry.file_type().is_symlink()
                && !path.starts_with(vault_paths::RUN_ARCHIVE)
                && (entry.file_name() == ".agents" && entry.depth() == 1
                    || !entry.file_name().to_string_lossy().starts_with('.'))
                && (vault_paths::readable_knowledge(path)
                    || entry.file_type().is_dir() && matches!(path, "agent" | "tests" | "tools"))
        })
        .filter_map(|entry| {
            let entry = entry.ok()?;
            if !entry.file_type().is_file() || entry.metadata().ok()?.len() > MAX_FILE {
                return None;
            }
            let path = entry.path().strip_prefix(&w.root).ok()?.to_str()?;
            (!path.chars().any(char::is_control)).then(|| Entry {
                path: path.into(),
                folded: path.to_lowercase(),
            })
        })
        .collect()
}

fn rank(path: &str, query: &str) -> Option<(u8, usize)> {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name == query {
        return Some((0, name.len()));
    }
    if name.starts_with(query) {
        return Some((1, name.len()));
    }
    if name.contains(query) {
        return Some((2, name.len()));
    }
    if path.contains(query) {
        return Some((3, path.len()));
    }
    let mut rest = path;
    let mut span = 0;
    for ch in query.chars() {
        let offset = rest.find(ch)? + ch.len_utf8();
        span += offset;
        rest = &rest[offset..];
    }
    Some((4, span))
}

fn search(w: &Workspace, entries: &[Entry], query: &str) -> Vec<Item> {
    let query = query.to_lowercase();
    let mut ranked = entries
        .iter()
        .filter_map(|entry| rank(&entry.folded, &query).map(|score| (score, &entry.path)))
        .collect::<Vec<_>>();
    ranked.sort_unstable();
    ranked
        .into_iter()
        .filter_map(|(_, path)| {
            // Use the same path, size and UTF-8 checks as the Agent read tool.
            w.read(path).ok()?;
            let value = if path
                .chars()
                .any(|c| super::completion::file_delimiter(c) || matches!(c, '@' | '"' | '\\'))
            {
                format!("@{}", serde_json::to_string(path).ok()?)
            } else {
                format!("@{path}")
            };
            Some(Item {
                value,
                description: String::new(),
            })
        })
        .take(LIMIT)
        .collect()
}

pub(super) fn worker(
    w: Workspace,
    mut requests: mpsc::UnboundedReceiver<(u64, String)>,
    results: mpsc::UnboundedSender<(u64, String, Vec<Item>)>,
) {
    let mut cache: Option<(Instant, Vec<Entry>)> = None;
    while let Some(mut request) = requests.blocking_recv() {
        if cache
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() >= INDEX_LIFETIME)
        {
            cache = Some((Instant::now(), candidates(&w)));
        }
        // Keystrokes that arrived while walking the vault only need the newest query.
        while let Ok(latest) = requests.try_recv() {
            request = latest;
        }
        let (ticket, query) = request;
        let matches = search(&w, &cache.as_ref().unwrap().1, &query);
        if results.send((ticket, query, matches)).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_vault_paths_and_only_offers_readable_text() {
        let (_dir, w) = crate::session_contract::fixture();
        for (path, bytes) in [
            ("04_Requirements/Payment.md", b"# Payment".as_slice()),
            ("04_Requirements/Payment rules.txt", b"Payment rules"),
            ("01_Sources/Assets/Payment.txt", b"Recorded material"),
            ("04_Requirements/Payment.bin", &[0xff]),
            ("04_Requirements/.Payment-private", b"ignored"),
            (".pm-agent/Payment.txt", b"runtime state"),
            ("agent/src/Payment.rs", b"application code"),
        ] {
            let path = w.path(path).unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            w.root.join("agent/src/Payment.rs"),
            w.root.join("04_Requirements/Payment link.md"),
        )
        .unwrap();
        let entries = candidates(&w);
        let values = |query| {
            search(&w, &entries, query)
                .into_iter()
                .map(|item| item.value)
                .collect::<Vec<_>>()
        };
        assert_eq!(values("PAYMENT.MD"), ["@04_Requirements/Payment.md"]);
        let matches = values("pay");
        assert_eq!(
            matches[..3],
            [
                "@04_Requirements/Payment.md",
                "@01_Sources/Assets/Payment.txt",
                "@\"04_Requirements/Payment rules.txt\""
            ]
        );
        assert!(!matches.iter().any(|path| path.contains("Payment.bin")
            || path.contains("link.md")
            || path.contains(".pm-agent")
            || path.contains(".Payment-private")
            || path.contains("agent/src")));
        assert_eq!(values("rutxt")[0], "@\"04_Requirements/Payment rules.txt\"");
    }
}
