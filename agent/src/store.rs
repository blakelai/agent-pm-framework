use crate::workspace::Document;
pub(crate) mod history;
use anyhow::Result;
use rusqlite::{Connection, params};
use serde::{Serialize, de::DeserializeOwned};
use std::path::Path;

const SAVE_SESSION: &str = "INSERT INTO sessions(id,updated,payload) VALUES (?1,?2,?3) ON CONFLICT(id) DO UPDATE SET updated=excluded.updated,payload=excluded.payload";
const FINISH_CALL: &str = "UPDATE ledger SET status=?1,result=?2 WHERE session=?3 AND call_id=?4";

pub struct Store {
    conn: std::sync::Mutex<Connection>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct CallRecord {
    pub call_id: String,
    pub name: String,
    pub arguments: String,
    pub status: String,
    pub result: Option<String>,
}
// In the supported schema ledger.id is the INTEGER PRIMARY KEY (the SQLite rowid).
fn ordered_calls(db: &Connection, session: &str, limit: Option<u32>) -> Result<Vec<CallRecord>> {
    let mut statement = db.prepare(
        "SELECT call_id,name,arguments,status,result FROM ledger
         WHERE session=?1 ORDER BY id LIMIT ?2",
    )?;
    // SQLite uses a negative LIMIT for an unbounded query.
    let rows = statement.query_map(params![session, limit.map_or(-1, i64::from)], |r| {
        Ok(CallRecord {
            call_id: r.get(0)?,
            name: r.get(1)?,
            arguments: r.get(2)?,
            status: r.get(3)?,
            result: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = crate::storage::open(path)?.0;
        Ok(Self {
            conn: std::sync::Mutex::new(conn),
        })
    }
    pub fn save<T: Serialize>(&self, id: &str, state: &T) -> Result<()> {
        self.conn.lock().unwrap().execute(
            SAVE_SESSION,
            params![
                id,
                chrono::Utc::now().to_rfc3339(),
                serde_json::to_string(state)?
            ],
        )?;
        Ok(())
    }
    pub fn load<T: DeserializeOwned>(&self, id: &str) -> Result<T> {
        let text: String = self.conn.lock().unwrap().query_row(
            "SELECT payload FROM sessions WHERE id=?1",
            [id],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&text)?)
    }
    pub fn sessions(&self) -> Result<Vec<(String, String)>> {
        Ok(self
            .conn
            .lock()
            .unwrap()
            .prepare("SELECT id,updated FROM sessions ORDER BY updated DESC")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }
    /// Local audit evidence. Never interprets, resolves or replays a tool call.
    pub fn calls(&self, session: &str) -> Result<Vec<CallRecord>> {
        const AUDIT_LIMIT: u32 = 10_000;
        let calls = ordered_calls(&self.conn.lock().unwrap(), session, Some(AUDIT_LIMIT + 1))?;
        anyhow::ensure!(
            calls.len() <= AUDIT_LIMIT as usize,
            "Tool audit exceeds 10,000 calls; no partial evidence returned"
        );
        Ok(calls)
    }
    pub(crate) fn saved_draft_results(&self, session: &str) -> Result<Vec<String>> {
        let connection = self.conn.lock().unwrap();
        let mut statement = connection.prepare(
            "SELECT result FROM ledger WHERE session=?1 AND name='write_draft' AND status='completed' AND result IS NOT NULL ORDER BY rowid",
        )?;
        Ok(statement
            .query_map([session], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub(crate) fn checked_system_documents(
        &self,
        session: &str,
        query: &str,
        repo: &str,
    ) -> Result<bool> {
        let db = self.conn.lock().unwrap();
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM ledger WHERE session=?1 AND name IN ('system_context','query_context')
            AND coalesce(json_extract(arguments,'$.include_code'),0)=0 AND json_extract(arguments,'$.expect_sha256') IS NULL
            AND status='completed' AND json_valid(result) AND json_extract(result,'$.query')=?2
            AND (json_extract(arguments,'$.repo') IS NULL OR json_extract(arguments,'$.repo')=?3))",
            params![session, query, repo],
            |r| r.get(0),
        )?)
    }
    pub fn begin_call(&self, session: &str, id: &str, name: &str, args: &str) -> Result<()> {
        self.conn.lock().unwrap().execute("INSERT INTO ledger(session,call_id,name,arguments,status) VALUES (?1,?2,?3,?4,'started')",params![session,id,name,args])?;
        Ok(())
    }
    pub fn finish_call(&self, session: &str, id: &str, status: &str, result: &str) -> Result<()> {
        self.conn
            .lock()
            .unwrap()
            .execute(FINISH_CALL, params![status, result, session, id])?;
        Ok(())
    }
    /// Commit a native tool result and its associated goal evidence together.
    pub(crate) fn finish_call_with_session<T: Serialize>(
        &self,
        session: &str,
        id: &str,
        result: &str,
        state: &T,
    ) -> Result<()> {
        let mut connection = self.conn.lock().unwrap();
        let tx = connection.transaction()?;
        anyhow::ensure!(
            tx.execute("UPDATE ledger SET status='completed',result=?1 WHERE session=?2 AND call_id=?3 AND status='started'", params![result, session, id])? == 1,
            "Missing started tool receipt"
        );
        tx.execute(
            SAVE_SESSION,
            params![
                session,
                chrono::Utc::now().to_rfc3339(),
                serde_json::to_string(state)?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn call_result(&self, session: &str, id: &str) -> Result<Option<(String, Option<String>)>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT status,result FROM ledger WHERE session=?1 AND call_id=?2",
                params![session, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    pub fn reindex(&mut self, docs: &[Document]) -> Result<()> {
        let mut connection = self.conn.lock().unwrap();
        let tx = connection.transaction()?;
        tx.execute("DELETE FROM documents", [])?;
        for d in docs {
            tx.execute(
                "INSERT INTO documents VALUES (?1,?2,?3,?4,?5)",
                params![d.path, d.title, d.kind, d.body, d.hash],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn search(&self, query: &str) -> Result<Vec<String>> {
        // instr preserves Chinese and code identifiers without a whitespace tokenizer.
        Ok(self.conn.lock().unwrap().prepare("SELECT path FROM documents WHERE instr(lower(title || char(10) || body || char(10) || path),lower(?1))>0 ORDER BY path LIMIT 100")?.query_map([query],|r|r.get(0))?.collect::<std::result::Result<Vec<_>,_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_call_is_durable_and_not_reinsertable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("runtime.db");
        {
            let s = Store::open(&path).unwrap();
            s.begin_call("s", "c", "external", "{}").unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(
            s.call_result("s", "c").unwrap(),
            Some(("started".into(), None))
        );
        assert!(s.begin_call("s", "c", "external", "{}").is_err());
    }
}
