//! Versioned cold locations and byte-preserving session records.
use super::*;

pub(crate) const PRIVATE: &str = ".pm-agent/retention/sessions-v1";
pub(crate) const PUBLIC: &str = "90_Agent/Run-Archive-v1";
pub(crate) const INDEX: &str = "90_Agent/Run-Indexes";
pub(super) const DATABASE: &str = ".pm-agent/runtime.sqlite3";
const STAGING: &str = ".retention-partial";
pub(crate) const PENDING: &str = ".pm-agent/retention/pending.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Locator {
    pub id: String,
    pub date: NaiveDate,
    pub month: String,
    pub sha256: String,
}
impl Locator {
    pub fn path(&self, session: bool) -> String {
        let (dir, ext) = if session {
            (PRIVATE, "json")
        } else {
            (PUBLIC, "md")
        };
        format!(
            "{dir}/{}_{}_{}_{}.{ext}",
            self.date, self.month, self.sha256, self.id
        )
    }
    pub fn parse(path: &str, session: bool) -> Result<Self> {
        let (dir, ext) = if session {
            (PRIVATE, ".json")
        } else {
            (PUBLIC, ".md")
        };
        let name = path
            .strip_prefix(&format!("{dir}/"))
            .and_then(|p| p.strip_suffix(ext))
            .context("Invalid cold locator")?;
        let mut parts = name.splitn(4, '_');
        let date = parts.next().unwrap().parse()?;
        let month = parts.next().context("Missing Run period")?.to_string();
        NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d")?;
        let sha256 = parts.next().context("Missing digest")?.to_string();
        ensure!(
            sha256.len() == 64
                && sha256
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "Invalid archive SHA-256"
        );
        let id = parts.next().context("Missing record ID")?.to_string();
        crate::records::identifier(&id)?;
        let loc = Self {
            id,
            date,
            month,
            sha256,
        };
        ensure!(loc.path(session) == path, "Noncanonical archive locator");
        Ok(loc)
    }
}
pub(crate) fn private_path(path: &str) -> bool {
    Locator::parse(path, true).is_ok()
}
pub(super) fn list(w: &Workspace, session: bool) -> Result<Vec<Locator>> {
    let dir = if session { PRIVATE } else { PUBLIC };
    let root = w.path(dir)?;
    let mut result = Vec::new();
    if root.try_exists()? {
        for entry in fs::read_dir(root)? {
            let e = entry?;
            ensure!(e.file_type()?.is_file(), "Unexpected entry in {dir}");
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid archive filename"))?;
            if name == STAGING {
                continue;
            }
            result.push(Locator::parse(&format!("{dir}/{name}"), session)?);
        }
    }
    result.sort_by_key(|l| l.path(session));
    Ok(result)
}
// One reserved staging file per scope bounds interrupted writes. The journal
// exists before staging begins. A fresh file and a no-clobber hard link publish
// on the same filesystem, even if the archive directory is a separate mount.
pub(super) fn discard_partial(w: &Workspace, session: bool) -> Result<()> {
    let dir = if session { PRIVATE } else { PUBLIC };
    let path = w.path(&format!("{dir}/{STAGING}"))?;
    if path.try_exists()? {
        ensure!(path.is_file(), "Invalid archive staging file");
        fs::remove_file(&path)?;
        super::sync_parent(&path)?;
    }
    Ok(())
}
pub(super) fn publish_copy(
    w: &Workspace,
    loc: &Locator,
    session: bool,
    bytes: &[u8],
) -> Result<()> {
    use std::io::Write;
    let dir = if session { PRIVATE } else { PUBLIC };
    let staging = w.path(&format!("{dir}/{STAGING}"))?;
    let target = w.path(&loc.path(session))?;
    fs::create_dir_all(w.path(dir)?)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&staging)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::hard_link(&staging, &target)?;
    super::sync_parent(&target)?;
    super::sync_parent(&w.path(dir)?)?;
    discard_partial(w, session)
}
pub(crate) fn private_files(w: &Workspace) -> Result<Vec<String>> {
    Ok(list(w, true)?
        .into_iter()
        .map(|loc| loc.path(true))
        .collect())
}
pub(super) fn read(w: &Workspace, l: &Locator, session: bool) -> Result<Vec<u8>> {
    let path = l.path(session);
    let bytes = fs::read(w.path(&path)?)?;
    verify(&path, &bytes, session)?;
    Ok(bytes)
}
pub(crate) fn verify(path: &str, bytes: &[u8], session: bool) -> Result<()> {
    let loc = Locator::parse(path, session)?;
    ensure!(
        hash(bytes) == loc.sha256,
        "Archive checksum mismatch: {path}"
    );
    if session {
        SessionExport::decode(bytes, &loc.id)?;
    } else {
        let (m, _) = workspace::parse_note(std::str::from_utf8(bytes)?)?;
        ensure!(
            m["type"] == "agent_run" && m["id"] == format!("RUN-{}", loc.id),
            "Archived Run identity mismatch"
        );
    }
    Ok(())
}
pub(super) fn run_path(id: &str) -> String {
    format!("90_Agent/Runs/RUN-{id}.md")
}
pub(super) fn disk_bytes(w: &Workspace) -> Result<u64> {
    let mut total = 0;
    for suffix in ["", "-wal", "-shm"] {
        let path = w.path(&format!("{DATABASE}{suffix}"))?;
        if path.try_exists()? {
            total += fs::metadata(path)?.len();
        }
    }
    Ok(total)
}
