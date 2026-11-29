//! Versioned cold locations and byte-preserving session records.
use super::*;
use crate::{runtime::Session, store::CallRecord};
use rusqlite::{Connection, OptionalExtension, params};

pub(crate) const PRIVATE: &str = ".pm-agent/retention/sessions-v1";
pub(crate) const PUBLIC: &str = "90_Agent/Run-Archive-v1";
pub(crate) const INDEX: &str = "90_Agent/Run-Indexes";
pub(super) const DATABASE: &str = ".pm-agent/runtime.sqlite3";
const STAGING: &str = ".retention-partial";
pub(crate) const PENDING: &str = ".pm-agent/retention/pending.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Unit {
    format: String,
    pub id: String,
    pub updated: String,
    pub payload: String,
    pub calls: Vec<CallRecord>,
    payload_sha256: String,
    ledger_sha256: String,
}
impl Unit {
    pub fn load(db: &Connection, id: &str) -> Result<Option<Self>> {
        let Some((updated, payload)) = db
            .query_row(
                "SELECT updated,payload FROM sessions WHERE id=?1",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let mut statement = db.prepare(
            "SELECT call_id,name,arguments,status,result FROM ledger WHERE session=?1 ORDER BY id",
        )?;
        let calls: Vec<CallRecord> = statement
            .query_map([id], |r| {
                Ok(CallRecord {
                    call_id: r.get(0)?,
                    name: r.get(1)?,
                    arguments: r.get(2)?,
                    status: r.get(3)?,
                    result: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(Self {
            format: "pm-agent-session-v1".into(),
            id: id.into(),
            updated,
            payload_sha256: hash(payload.as_bytes()),
            ledger_sha256: hash(&serde_json::to_vec(&calls)?),
            payload,
            calls,
        }))
    }
    pub fn decode(bytes: &[u8], id: &str) -> Result<Self> {
        let unit: Self = serde_json::from_slice(bytes)?;
        ensure!(
            unit.format == "pm-agent-session-v1"
                && unit.id == id
                && unit.payload_sha256 == hash(unit.payload.as_bytes())
                && unit.ledger_sha256 == hash(&serde_json::to_vec(&unit.calls)?),
            "Invalid session archive manifest or checksums"
        );
        let session: Session = serde_json::from_str(&unit.payload)?;
        ensure!(session.id == id, "Archived session identity mismatch");
        Ok(unit)
    }
    pub fn hold(&self) -> Option<String> {
        let Ok(s) = serde_json::from_str::<Session>(&self.payload) else {
            return Some("unknown session format".into());
        };
        if s.id != self.id {
            return Some("session identity mismatch".into());
        }
        if !matches!(s.status, crate::execution::Status::Completed) {
            return Some(format!("session state {:?}", s.status));
        }
        if s.pending_approval.is_some()
            || s.draft_preview.is_some()
            || !s.pending.is_empty()
            || s.deferred_steering.is_some()
            || !s.blocked_questions.is_empty()
            || s.questions.iter().any(|q| !q.resolved)
            || s.goal.is_some_and(|g| g.is_active())
        {
            return Some("outstanding work, review or clarification".into());
        }
        if s.request_ledger.is_some_and(|l| {
            l.requests
                .iter()
                .any(|r| matches!(r.state, crate::budget::State::Started))
        }) || self
            .calls
            .iter()
            .any(|c| !matches!(c.status.as_str(), "completed" | "reconciled") || c.result.is_none())
        {
            return Some("uncertain request or tool outcome".into());
        }
        None
    }
    pub fn logical_bytes(&self) -> u64 {
        (self.payload.len()
            + self.updated.len()
            + self.id.len()
            + self
                .calls
                .iter()
                .map(|c| {
                    self.id.len()
                        + c.call_id.len()
                        + c.name.len()
                        + c.arguments.len()
                        + c.status.len()
                        + c.result.as_deref().unwrap_or("").len()
                })
                .sum::<usize>()) as u64
    }
    pub fn insert(&self, db: &Connection) -> Result<()> {
        ensure!(
            db.query_row(
                "SELECT count(*) FROM ledger WHERE session=?1",
                [&self.id],
                |r| r.get::<_, i64>(0)
            )? == 0,
            "Live session has orphan tool calls"
        );
        db.execute(
            "INSERT INTO sessions(id,updated,payload) VALUES(?1,?2,?3)",
            params![self.id, self.updated, self.payload],
        )?;
        for c in &self.calls {
            db.execute("INSERT INTO ledger(session,call_id,name,arguments,status,result) VALUES(?1,?2,?3,?4,?5,?6)",params![self.id,c.call_id,c.name,c.arguments,c.status,c.result])?;
        }
        Ok(())
    }
}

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
        Unit::decode(bytes, &loc.id)?;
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
pub(super) fn open_read(w: &Workspace) -> Result<Option<Connection>> {
    let path = w.path(DATABASE)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    crate::storage::check_database(&path)?;
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.execute_batch("BEGIN")?;
    Ok(Some(conn))
}
pub(super) fn ids(db: &Connection) -> Result<Vec<String>> {
    Ok(db
        .prepare("SELECT id FROM sessions ORDER BY id")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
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
