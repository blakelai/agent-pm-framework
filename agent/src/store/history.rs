//! Complete, ordered session exports and atomic changes to the live history.
use super::{CallRecord, Store, ordered_calls};
use crate::{runtime::Session, workspace::hash};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

// Field order is part of the v1 archive checksum. Keep the stored JSON text verbatim.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionExport {
    format: String,
    pub id: String,
    pub updated: String,
    pub payload: String,
    pub calls: Vec<CallRecord>,
    payload_sha256: String,
    ledger_sha256: String,
}
impl SessionExport {
    fn load(db: &Connection, id: &str) -> Result<Option<Self>> {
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
        let calls = ordered_calls(db, id, None)?;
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
    pub(crate) fn archive_sha256(&self) -> Result<String> {
        Ok(hash(&serde_json::to_vec(self)?))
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
    fn insert(&self, db: &rusqlite::Transaction<'_>) -> Result<()> {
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
        let mut insert = db.prepare(
            "INSERT INTO ledger(session,call_id,name,arguments,status,result)
             VALUES(?1,?2,?3,?4,?5,?6)",
        )?;
        for c in &self.calls {
            insert.execute(params![
                self.id,
                c.call_id,
                c.name,
                c.arguments,
                c.status,
                c.result
            ])?;
        }
        Ok(())
    }
}

/// A consistent read-only view for retention previews and archive publication.
pub(crate) struct HistoryReader(Connection);

impl HistoryReader {
    pub(crate) fn open(path: &Path) -> Result<Option<Self>> {
        Ok(crate::storage::read_snapshot(path)?.map(Self))
    }

    pub(crate) fn session_ids(&self) -> Result<Vec<String>> {
        Ok(self
            .0
            .prepare("SELECT id FROM sessions ORDER BY id")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn export(&self, id: &str) -> Result<Option<SessionExport>> {
        SessionExport::load(&self.0, id)
    }

    pub(crate) fn contains_session(&self, id: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1)",
            [id],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn orphan_ledger_sizes(&self) -> Result<Vec<(String, u64)>> {
        let mut stmt = self.0.prepare(
            "SELECT session, sum(length(CAST(arguments AS BLOB))+length(CAST(coalesce(result,'') AS BLOB))
                +length(call_id)+length(name)+length(status)+length(session))
             FROM ledger WHERE NOT EXISTS(SELECT 1 FROM sessions WHERE sessions.id=ledger.session)
             GROUP BY session",
        )?;
        let mut sizes = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let bytes: i64 = row.get(1)?;
            sizes.push((row.get(0)?, bytes.try_into()?));
        }
        Ok(sizes)
    }

    pub(crate) fn visit_evidence_text(&self, mut visit: impl FnMut(&str, &str)) -> Result<()> {
        let mut stmt = self.0.prepare(
            "SELECT id,payload FROM sessions
             UNION ALL SELECT session,arguments || char(10) || coalesce(result,'') FROM ledger",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let text: String = row.get(1)?;
            visit(&id, &text);
        }
        Ok(())
    }
}

impl Store {
    pub(crate) fn export_active_session(&self, id: &str) -> Result<SessionExport> {
        SessionExport::load(&self.conn.lock().unwrap(), id)?.context("Session is no longer saved")
    }

    /// Keep the live session available until its project records have been updated.
    pub(crate) fn delete_reviewed_session(
        &self,
        id: &str,
        digest: &str,
        before_delete: impl FnOnce(&SessionExport) -> Result<()>,
    ) -> Result<()> {
        let mut db = self.conn.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let live = SessionExport::load(&tx, id)?.context("Session is no longer saved")?;
        ensure!(
            live.archive_sha256()? == digest,
            "Session changed. Reopen the deletion review."
        );
        before_delete(&live)?;
        Self::remove_session_rows(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    fn remove_session_rows(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<()> {
        tx.execute("DELETE FROM ledger WHERE session=?1", [id])?;
        tx.execute("DELETE FROM sessions WHERE id=?1", [id])?;
        Ok(())
    }

    /// Compare the complete live export with the verified archive under the write lock.
    /// Any mismatch rolls back the whole batch. Recovery can skip already removed rows.
    pub(crate) fn remove_verified_sessions<T>(
        &self,
        records: &[T],
        id: impl Fn(&T) -> &str,
        verified_archive_sha256: impl Fn(&T) -> Result<&str>,
    ) -> Result<()> {
        let mut db = self.conn.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for record in records {
            let id = id(record);
            if let Some(live) = SessionExport::load(&tx, id)? {
                ensure!(
                    live.archive_sha256()? == verified_archive_sha256(record)?,
                    "Session changed or held: {id}"
                );
                Self::remove_session_rows(&tx, id)?;
            }
        }
        tx.commit()?;
        db.execute_batch("VACUUM")?;
        let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        ensure!(
            busy == 0,
            "Close SQLite readers and recover to finish reclaiming space"
        );
        Ok(())
    }

    pub(crate) fn restore_session(&self, id: &str, archive: &[u8]) -> Result<()> {
        let export = SessionExport::decode(archive, id)?;
        let mut db = self.conn.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(live) = SessionExport::load(&tx, id)? {
            ensure!(
                serde_json::to_vec(&live)? == archive,
                "Conflicting active session {id}"
            );
        } else {
            export.insert(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_stays_consistent_and_changed_ledger_rolls_back_batch_removal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("runtime.sqlite3");
        let store = Store::open(&path).unwrap();
        for id in ["first", "second"] {
            store.save(id, &serde_json::json!({"id":id})).unwrap();
            store.begin_call(id, "c", "pm", "{}").unwrap();
            store.finish_call(id, "c", "completed", "original").unwrap();
        }
        let snapshot = HistoryReader::open(&path).unwrap().unwrap();
        let mut reviewed = Vec::new();
        for id in snapshot.session_ids().unwrap() {
            let digest = snapshot
                .export(&id)
                .unwrap()
                .unwrap()
                .archive_sha256()
                .unwrap();
            reviewed.push((id, digest));
        }
        store
            .finish_call("second", "c", "reconciled", "correction")
            .unwrap();
        assert_eq!(
            snapshot.export("second").unwrap().unwrap().calls[0]
                .result
                .as_deref(),
            Some("original")
        );
        drop(snapshot);

        let result =
            store.remove_verified_sessions(&reviewed, |(id, _)| id, |(_, digest)| Ok(digest));
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Session changed or held: second")
        );
        assert_eq!(store.sessions().unwrap().len(), 2);
        assert_eq!(
            store.calls("first").unwrap()[0].result.as_deref(),
            Some("original")
        );
        assert_eq!(
            store.calls("second").unwrap()[0].result.as_deref(),
            Some("correction")
        );
    }
}
