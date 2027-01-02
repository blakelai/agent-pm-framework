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
    let rows = statement.query_map(params![session, limit.map_or(-1, i64::from)], call_record)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn call_record(r: &rusqlite::Row<'_>) -> rusqlite::Result<CallRecord> {
    Ok(CallRecord {
        call_id: r.get(0)?,
        name: r.get(1)?,
        arguments: r.get(2)?,
        status: r.get(3)?,
        result: r.get(4)?,
    })
}

// Per-document append-only stream shares the save transaction, outside UUID
// conversations. Deleting a conversation cannot erase a document receipt.
fn claim_stream(path: &str) -> String {
    format!("claims:{}", crate::workspace::hash(path.as_bytes()))
}
impl Store {
    pub(crate) fn claim_receipt(&self, path: &str) -> Result<Option<crate::claims::Receipt>> {
        use rusqlite::OptionalExtension;
        let db = self.conn.lock().unwrap();
        let raw:Option<String>=db.query_row("SELECT result FROM ledger WHERE session=?1 AND name='claim_snapshot' AND status='completed' ORDER BY id DESC LIMIT 1",[claim_stream(path)],|row|row.get(0)).optional()?;
        raw.map(|r| serde_json::from_str(&r).map_err(Into::into))
            .transpose()
    }

    pub(crate) fn read_only(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok(Self {
            conn: std::sync::Mutex::new(conn),
        })
    }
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
    pub fn latest_receipt(&self, session: &str) -> Result<Option<CallRecord>> {
        use rusqlite::OptionalExtension;
        Ok(self.conn.lock().unwrap().query_row(
            "SELECT call_id,name,arguments,status,result FROM ledger WHERE session=?1 AND status!='started' ORDER BY id DESC LIMIT 1",
            [session],call_record).optional()?)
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
    /// Read only the current operation's draft calls. Keep journal order even
    /// when a single model response included several writes to one path.
    pub(crate) fn draft_calls(&self, session: &str, ids: &[&str]) -> Result<Vec<CallRecord>> {
        let connection = self.conn.lock().unwrap();
        let mut statement = connection.prepare(
            "SELECT call_id,name,arguments,status,result FROM ledger
             WHERE session=?1 AND name='write_draft' AND status='completed'
               AND call_id IN (SELECT value FROM json_each(?2)) ORDER BY id",
        )?;
        Ok(statement
            .query_map(params![session, serde_json::to_string(ids)?], call_record)?
            .collect::<rusqlite::Result<_>>()?)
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
    pub(crate) fn has_project_output(&self, session: &str) -> Result<bool> {
        let connection = self.conn.lock().unwrap();
        let mut statement = connection.prepare(
            "SELECT name,arguments,result FROM ledger
             WHERE session=?1 AND status='completed' AND result IS NOT NULL
               AND name IN ('write_draft','propose_decision','delegate_research','pm')",
        )?;
        let mut rows = statement.query([session])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let result: serde_json::Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
            let result = if name == "pm" && result["status"] == "completed" {
                &result["result"]
            } else {
                &result
            };
            let published = match name.as_str() {
                "write_draft" => matches!(result["status"].as_str(), Some("draft_saved" | "saved")),
                "propose_decision" => result["status"] == "published",
                "delegate_research" => result["status"] == "research_recorded",
                "pm" if result["project_written"] == true
                    || result["imported"].as_u64().is_some_and(|n| n > 0) =>
                {
                    let args: serde_json::Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
                    args["command"] == "intake"
                }
                "pm" if result["successful"] == true => {
                    let args: serde_json::Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
                    match args["command"].as_str() {
                        Some("baseline") => result["manifest"].is_string(),
                        Some("ingest" | "repo-add" | "sync" | "evidence") => result["reports"]
                            .as_array()
                            .is_some_and(|reports| !reports.is_empty()),
                        Some("settings") => {
                            result["settings"].is_object()
                                && (args["args"].as_array().is_some_and(|args| !args.is_empty())
                                    || args["args"]
                                        .as_object()
                                        .is_some_and(|args| !args.is_empty()))
                        }
                        _ => false,
                    }
                }
                _ => false,
            };
            if published {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(crate) fn checked_system_documents(
        &self,
        session: &str,
        query: &str,
        repo: &str,
        snapshot: &str,
    ) -> Result<bool> {
        let db = self.conn.lock().unwrap();
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM ledger WHERE session=?1 AND name IN ('system_context','query_context')
            AND coalesce(json_extract(arguments,'$.include_code'),0)=0 AND json_extract(arguments,'$.expect_sha256') IS NULL
            AND status='completed' AND json_valid(result) AND json_extract(result,'$.query')=?2
            AND EXISTS(SELECT 1 FROM json_each(result,'$.repositories') AS repo
                       WHERE json_extract(repo.value,'$.repo_id')=?3
                       AND json_extract(repo.value,'$.searched_document_snapshot')=?4))",
            params![session, query, repo, snapshot],
            |r| r.get(0),
        )?)
    }
    pub fn begin_call(&self, session: &str, id: &str, name: &str, args: &str) -> Result<()> {
        self.conn.lock().unwrap().execute("INSERT INTO ledger(session,call_id,name,arguments,status) VALUES (?1,?2,?3,?4,'started')",params![session,id,name,args])?;
        Ok(())
    }
    // Pure tools and captured user replies have no uncertain dispatch window.
    pub(crate) fn record_local(
        &self,
        state: &crate::runtime::Session,
        call: &crate::provider::Call,
        result: &str,
    ) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("INSERT INTO ledger(session,call_id,name,arguments,status,result) VALUES (?1,?2,?3,?4,'completed',?5)",params![state.id,call.local_id(),call.name,call.arguments,result])?;
        tx.execute(
            SAVE_SESSION,
            params![
                state.id,
                chrono::Utc::now().to_rfc3339(),
                serde_json::to_string(state)?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn begin_question_round(
        &self,
        session: &str,
        call: &crate::provider::Call,
        plan: &str,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute("INSERT INTO ledger(session,call_id,name,arguments,status,result) VALUES (?1,?2,?3,?4,'started',?5)",params![session,call.local_id(),call.name,call.arguments,plan])?;
        Ok(())
    }
    pub fn finish_call(&self, session: &str, id: &str, status: &str, result: &str) -> Result<()> {
        self.conn
            .lock()
            .unwrap()
            .execute(FINISH_CALL, params![status, result, session, id])?;
        Ok(())
    }
    /// Commit a started call's actual outcome and the resulting session state together.
    pub(crate) fn finish_call_with_session<T: Serialize>(
        &self,
        session: &str,
        id: &str,
        status: &str,
        result: &str,
        state: &T,
    ) -> Result<()> {
        let mut connection = self.conn.lock().unwrap();
        let tx = connection.transaction()?;
        anyhow::ensure!(
            tx.execute("UPDATE ledger SET status=?1,result=?2 WHERE session=?3 AND call_id=?4 AND status='started'", params![status, result, session, id])? == 1,
            "Missing started tool receipt"
        );
        // Local trust anchors contain no session data and outlive Chat deletion.
        if status == "completed"
            && result.contains("claim_proof")
            && tx.query_row(
                "SELECT name FROM ledger WHERE session=?1 AND call_id=?2",
                params![session, id],
                |r| r.get::<_, String>(0),
            )? == "write_draft"
        {
            let saved: serde_json::Value = serde_json::from_str(result)?;
            if saved["status"] == "saved"
                && saved["review"] == "supported"
                && !saved["claim_proof"].is_null()
            {
                let proof: crate::claims::Receipt =
                    serde_json::from_value(saved["claim_proof"].clone())?;
                let path = saved["document"]["path"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Missing claim target"))?;
                tx.execute("INSERT INTO ledger(session,call_id,name,arguments,status,result) VALUES(?1,?2,'claim_snapshot','{}','completed',?3)",params![claim_stream(path),id,serde_json::to_string(&proof)?])?;
            }
        }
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
    pub(crate) fn call_result_for(
        &self,
        session: &str,
        call: &crate::provider::Call,
    ) -> Result<Option<(String, Option<String>)>> {
        use rusqlite::OptionalExtension;
        let row = self
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT name,arguments,status,result FROM ledger WHERE session=?1 AND call_id=?2",
                params![session, call.local_id()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get(2)?,
                        row.get(3)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(name, arguments, status, result)| {
            anyhow::ensure!(
                name == call.name && arguments == call.arguments,
                "Saved tool receipt belongs to a different request; inspect the session before continuing"
            );
            Ok((status, result))
        }).transpose()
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
    use serde_json::json;

    #[tokio::test]
    async fn delegation_requires_a_document_search_of_the_planned_snapshot() {
        use crate::{evaluation, records::Records, sources, tools, workspace::Workspace};
        let framework =
            Workspace::open(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = evaluation::prepare(&framework, "wiki-code-conflict", dir.path(), "en")
            .await
            .unwrap();
        let w = Workspace::open(&root.join("vault")).unwrap();
        let store = Store::open(&dir.path().join("test.db")).unwrap();
        let query = "absent policy term";
        let args = json!({"query":query});
        let lookup = |tool, call_id| {
            let w = &w;
            let store = &store;
            let args = &args;
            async move {
                let result = tools::execute(w, tool, args).await.unwrap();
                assert_eq!(result["total_matches"], 0);
                store
                    .begin_call("session", call_id, tool, &args.to_string())
                    .unwrap();
                store
                    .finish_call("session", call_id, "completed", &result.to_string())
                    .unwrap();
            }
        };
        let snapshot = || {
            Records::load(&w)
                .unwrap()
                .by_id("REPO-EVAL")
                .unwrap()
                .metadata["latest_snapshot"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let checked = |snapshot| {
            store
                .checked_system_documents("session", query, "EVAL", snapshot)
                .unwrap()
        };
        let old = snapshot();
        let scoped_args = json!({"source_id":"REPO-EVAL","snapshot_id":old});
        let scoped = tools::execute(&w, "list_source_files", &scoped_args)
            .await
            .unwrap();
        let files = scoped["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        let capture = format!("03_Systems/Snapshots/{old}/files/");
        assert!(
            files
                .iter()
                .all(|file| file["path"].as_str().unwrap().starts_with(&capture))
        );
        store
            .begin_call(
                "session",
                "scoped-files",
                "list_source_files",
                &scoped_args.to_string(),
            )
            .unwrap();
        store
            .finish_call("session", "scoped-files", "completed", &scoped.to_string())
            .unwrap();
        for (path, expected) in [
            ("openwiki/Access.md", "30 days"),
            ("src/access.rs", "1..=7"),
        ] {
            let file = files
                .iter()
                .find(|file| file["source_path"] == path)
                .unwrap();
            let pinned = json!({"path":file["path"],"expected_sha256":file["sha256"]});
            let data = tools::execute(&w, "read_document", &pinned).await.unwrap();
            assert!(data["content"].as_str().unwrap().contains(expected));
            assert_eq!(data["sha256"], file["sha256"]);
            store
                .begin_call("session", path, "read_document", &pinned.to_string())
                .unwrap();
            store
                .finish_call("session", path, "completed", &data.to_string())
                .unwrap();
        }
        assert!(!checked(&old));
        lookup("query_context", "first").await;
        assert!(checked(&old));

        std::fs::write(
            root.join("repository/openwiki/Access.md"),
            "# Updated guide",
        )
        .unwrap();
        let workspace = w.clone();
        tokio::task::spawn_blocking(move || {
            sources::sync(&Records::load(&workspace).unwrap(), "EVAL")
        })
        .await
        .unwrap()
        .unwrap();
        let new = snapshot();
        assert_ne!(new, old);
        assert!(!checked(&new));
        lookup("system_context", "second").await;
        assert!(checked(&new));
        assert!(
            !store
                .checked_system_documents("session", query, "OTHER", &new)
                .unwrap()
        );
    }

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
