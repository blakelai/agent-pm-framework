use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) fn reset_source(old: &Release, target: &Release) -> Result<()> {
    if old.format == 1 && starter::releases()?.contains(old) {
        return Ok(());
    }
    ensure!(
        old.format == 2
            && old.content_sha256.as_ref() == Some(&Release::digest(&old.managed))
            && !old.managed.is_empty()
            && old.managed.keys().all(|p| !p.is_empty()
                && !p.contains(['\\', ':'])
                && p.split('/').all(|c| !matches!(c, "" | "." | "..")))
            && old.managed.values().all(|s| s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
        "Invalid version marker; reset requires a verified marker structure"
    );
    let version = semver::Version::parse(&old.version)?;
    ensure!(
        version
            .cmp_precedence(&semver::Version::parse(&target.version)?)
            .is_lt(),
        "Refusing downgrade or uncertain same-version reset"
    );
    ensure!(
        !starter::releases()?
            .iter()
            .any(|r| r.version == old.version),
        "Known version: use its verified inventory, or repair a mismatched marker"
    );
    Ok(())
}

pub(super) fn diff(old: Option<&[u8]>, new: Option<&[u8]>) -> String {
    let patch =
        diffy::create_patch_bytes(old.unwrap_or_default(), new.unwrap_or_default()).to_bytes();
    let label = match (old, new) {
        (None, Some(_)) => "add",
        (Some(_), None) => "delete",
        _ => "update",
    };
    let rendered = match std::str::from_utf8(&patch) {
        Ok(text) => text
            .chars()
            .map(|c| {
                if c != '\n'
                    && (c.is_control()
                        || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
                {
                    c.escape_default().to_string()
                } else {
                    c.to_string()
                }
            })
            .collect(),
        Err(_) => format!("binary patch (base64): {}", STANDARD.encode(patch)),
    };
    format!("{label}\n{rendered}")
}

#[derive(Debug)]
pub(super) struct ConflictDraft {
    bytes: Vec<u8>,
    token: String,
}

/// Run the line merge with reversible framing so even literal diff3 markers
/// and unterminated input lines are distinguishable from diffy's delimiters.
pub(super) fn conflict_draft(base: &[u8], local: &[u8], upstream: &[u8]) -> Result<ConflictDraft> {
    fn frame(input: &[u8]) -> Vec<u8> {
        let mut output = Vec::new();
        for line in input.split_inclusive(|&b| b == b'\n') {
            output.push(0);
            output.extend_from_slice(line);
            if !line.ends_with(b"\n") {
                output.extend_from_slice(b"\0\n");
            }
        }
        output
    }

    let mut token = format!("[pm-agent-conflict:{}]", hash(base));
    while [base, local, upstream]
        .iter()
        .any(|s| s.windows(token.len()).any(|w| w == token.as_bytes()))
    {
        token = format!("[pm-agent-conflict:{}]", hash(token.as_bytes()));
    }
    let merged = diffy::merge_bytes(&frame(base), &frame(local), &frame(upstream))
        .err()
        .context("Cannot reconstruct the conflict for editing")?;
    let mut bytes = Vec::new();
    for line in merged.split_inclusive(|&b| b == b'\n') {
        if let Some(original) = line.strip_prefix(b"\0") {
            bytes.extend_from_slice(original.strip_suffix(b"\0\n").unwrap_or(original));
        } else {
            let marker = line
                .strip_suffix(b"\n")
                .context("Incomplete merge delimiter")?;
            // An unterminated side needs a display newline only if a divider follows.
            if !bytes.is_empty() && !bytes.ends_with(b"\n") {
                bytes.push(b'\n');
            }
            bytes.extend_from_slice(marker);
            bytes.push(b' ');
            bytes.extend_from_slice(token.as_bytes());
            bytes.push(b'\n');
        }
    }
    Ok(ConflictDraft { bytes, token })
}

pub(super) enum EditOutcome {
    Ready,
    Unresolved,
}

pub(super) fn edit(root: &Path, entry: &mut Entry) -> Result<EditOutcome> {
    let tmp = std::env::temp_dir().canonicalize()?;
    ensure!(
        !tmp.starts_with(root.canonicalize()?),
        "Editor staging must be outside the Vault"
    );
    let dir = tempfile::tempdir_in(tmp)?;
    let path = dir.path().join(
        Path::new(&entry.path)
            .file_name()
            .context("Missing file name")?,
    );
    let bundled = ASSETS
        .iter()
        .find(|a| a.managed && a.path == entry.path)
        .map(|a| a.bytes);
    let workspace = Workspace::open(root)?;
    let local = read(&workspace, &entry.path, MAX_ASSET)?;
    ensure!(
        matches(
            local.as_ref(),
            entry.current_sha256.as_deref(),
            entry.current_access
        ),
        "File changed since review"
    );
    let local = local.as_ref().map(|s| s.bytes.as_slice());
    fs::write(
        &path,
        entry
            .staged
            .as_deref()
            .or_else(|| {
                entry
                    .conflict_draft
                    .as_ref()
                    .map(|draft| draft.bytes.as_slice())
            })
            .or(bundled)
            .or(local)
            .unwrap_or_default(),
    )?;
    let editor = std::env::var_os("VISUAL")
        .or_else(|| std::env::var_os("EDITOR"))
        .context("Set VISUAL or EDITOR to an editor executable or wrapper")?;
    ensure!(
        std::process::Command::new(editor)
            .arg(&path)
            .current_dir(dir.path())
            .status()?
            .success(),
        "Editor cancelled or failed"
    );
    let meta = fs::symlink_metadata(&path)?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_ASSET,
        "Editor output must be a bounded regular file"
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_ASSET + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_ASSET as usize,
        "Edited file is too large"
    );
    if let Some(draft) = &mut entry.conflict_draft
        && bytes
            .windows(draft.token.len())
            .any(|w| w == draft.token.as_bytes())
    {
        draft.bytes = bytes;
        entry.staged = None;
        return Ok(EditOutcome::Unresolved);
    }
    entry.target_sha256 = Some(hash(&bytes));
    entry.diff = Some(diff(local, Some(&bytes)));
    entry.reason = Some("operator_edit".into());
    entry.staged = Some(bytes);
    Ok(EditOutcome::Ready)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unterminated_conflicting_sides_end_before_generated_dividers() {
        let draft = conflict_draft(b"base", b"local", b"upstream").unwrap();
        let tag = &draft.token;
        let expected = format!(
            "<<<<<<< ours {tag}\nlocal\n||||||| original {tag}\nbase\n======= {tag}\nupstream\n>>>>>>> theirs {tag}\n"
        );
        assert_eq!(String::from_utf8(draft.bytes).unwrap(), expected);
    }

    #[test]
    fn conflict_tokens_avoid_literal_input_and_preserve_unterminated_context() {
        let base = b"shared\r\nold\r\n\r\ntail";
        let literal = format!("[pm-agent-conflict:{}]", hash(base));
        let local = format!("shared\r\n{literal}\r\n\r\ntail");
        let upstream = b"shared\r\nnew\r\n\r\ntail";
        let draft = conflict_draft(base, local.as_bytes(), upstream).unwrap();
        assert_ne!(draft.token, literal);
        assert!(draft.bytes.starts_with(b"shared\r\n<<<<<<< ours "));
        assert!(draft.bytes.ends_with(b"\r\ntail"));
        assert!(
            String::from_utf8(draft.bytes)
                .unwrap()
                .contains(&format!("{literal}\r\n"))
        );
    }
}
