//! Search Vault-relative paths on a worker so completion never walks files on the UI thread.
use super::{
    completion::Item,
    file_argument::{self, Use},
};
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
    size: u64,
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
            let size = entry.metadata().ok()?.len();
            if !entry.file_type().is_file() || size > crate::chat_images::MAX_IMAGE_BYTES as u64 {
                return None;
            }
            let path = entry.path().strip_prefix(&w.root).ok()?.to_str()?;
            (!path.chars().any(char::is_control)).then(|| Entry {
                path: path.into(),
                folded: path.to_lowercase(),
                size,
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

fn search(w: &Workspace, entries: &[Entry], query: &str, usage: &Use) -> Vec<Item> {
    let snapshot = match usage {
        Use::Snapshot(Some(repo)) => {
            let prefix = crate::records::Records::load(w).ok().and_then(|records| {
                let doc = records.by_id(&format!("REPO-{repo}")).ok()?;
                let snapshot = doc.metadata["latest_snapshot"].as_str()?;
                Some(crate::sources::captured_path(snapshot, ""))
            });
            let Some(prefix) = prefix else {
                return Vec::new();
            };
            Some(prefix)
        }
        Use::Snapshot(None) => return Vec::new(),
        _ => None,
    };
    let query = query.to_lowercase();
    let mut ranked = entries
        .iter()
        .filter(|entry| {
            if let Some(prefix) = &snapshot
                && !entry.path.starts_with(prefix)
            {
                return false;
            }
            match usage {
                Use::Image => {
                    entry.folded.ends_with(".png")
                        || entry.folded.ends_with(".jpg")
                        || entry.folded.ends_with(".jpeg")
                }
                Use::PmFile => true,
                _ => entry.size <= MAX_FILE,
            }
        })
        .filter_map(|entry| rank(&entry.folded, &query).map(|score| (score, &entry.path)))
        .collect::<Vec<_>>();
    ranked.sort_unstable();
    ranked
        .into_iter()
        .filter_map(|(_, path)| {
            // Binary inputs are opened only by the command's normal submission handler.
            let value = match usage {
                Use::Image | Use::PmFile => {
                    if !w.path(path).ok()?.is_file() {
                        return None;
                    }
                    if *usage == Use::Image {
                        path.clone()
                    } else {
                        file_argument::argv_path(path)
                    }
                }
                Use::Snapshot(_) => {
                    w.read(path).ok()?;
                    file_argument::argv_path(path.strip_prefix(snapshot.as_deref()?)?)
                }
                Use::WholePath => {
                    w.read(path).ok()?;
                    path.clone()
                }
                Use::Mention | Use::Question => {
                    w.read(path).ok()?;
                    if path.chars().any(|c| {
                        super::completion::file_delimiter(c) || matches!(c, '@' | '"' | '\\')
                    }) {
                        format!("@{}", serde_json::to_string(path).ok()?)
                    } else {
                        format!("@{path}")
                    }
                }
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
    mut requests: mpsc::UnboundedReceiver<(u64, String, Use)>,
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
        let (ticket, query, usage) = request;
        let matches = search(&w, &cache.as_ref().unwrap().1, &query, &usage);
        if results.send((ticket, query, matches)).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_path_adapts_to_the_command_without_losing_literal_at_sign_or_suffix() {
        use crate::tui::{completion::suggest_file, editor::Editor};
        let (_dir, w) = crate::session_contract::fixture();
        let name = "01_Sources/Assets/測試 @day.txt";
        std::fs::write(w.path(name).unwrap(), "test").unwrap();
        std::fs::write(
            w.path("01_Sources/Assets/測試 @image.png").unwrap(),
            [255, 0],
        )
        .unwrap();
        let entries = candidates(&w);
        for (before, rest, usage, value) in [
            (
                "/questionnaire import ",
                "",
                Use::WholePath,
                name.to_owned(),
            ),
            (
                "/force-withdraw-question ",
                "",
                Use::WholePath,
                name.to_owned(),
            ),
            (
                "/pm ingest ",
                " --help",
                Use::PmFile,
                file_argument::argv_path(name),
            ),
            (
                "Read (",
                ") and keep @other",
                Use::Mention,
                format!("@{}", serde_json::to_string(name).unwrap()),
            ),
        ] {
            let mut editor = Editor {
                text: format!("{before}@測試more{rest}"),
                cursor: before.len() + "@測試".len(),
            };
            let mut popup = suggest_file(&editor).unwrap();
            popup.items = search(&w, &entries, "測試", &usage);
            popup.selected = popup.items.iter().position(|i| i.value == value).unwrap();
            popup.insert(&mut editor);
            assert_eq!(editor.text.trim_end(), format!("{before}{value}{rest}"));
        }
        let image = search(&w, &entries, "測試", &Use::Image);
        assert_eq!(image.len(), 1);
        assert_eq!(image[0].value, "01_Sources/Assets/測試 @image.png");
    }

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
            search(&w, &entries, query, &Use::Mention)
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
