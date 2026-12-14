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

pub(super) fn edit(root: &Path, entry: &mut Entry) -> Result<()> {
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
            .or(entry.conflict_draft.as_deref())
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
    if entry.conflict_draft.is_some() {
        ensure!(
            !bytes.split(|&b| b == b'\n').any(|line| {
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                [
                    b"<<<<<<< ours".as_slice(),
                    b"||||||| original",
                    b"=======",
                    b">>>>>>> theirs",
                ]
                .iter()
                .any(|marker| line.ends_with(marker))
            }),
            "Unresolved merge markers in editor output; Vault unchanged"
        );
    }
    entry.target_sha256 = Some(hash(&bytes));
    entry.diff = Some(diff(local, Some(&bytes)));
    entry.reason = Some("operator_edit".into());
    entry.staged = Some(bytes);
    Ok(())
}
