//! Operator-reviewed retention of shared execution notes and private runtime history.
pub(crate) mod archive;
mod index;
mod policy;
use crate::workspace::{self, Workspace, WorkspaceLock, hash};
use anyhow::{Context, Result, ensure};
use archive::{Locator, Unit};
use chrono::{NaiveDate, Utc};
use policy::{Plan, Policy, Scope};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::Path};

const LAST: &str = ".pm-agent/retention/last.json";

#[derive(clap::Subcommand)]
pub enum Action {
    /// Show selection, holds and exact destinations for an operator-supplied policy.
    Preview(Policy),
    /// Apply the reviewed policy after checking current evidence.
    Apply {
        #[command(flatten)]
        policy: Policy,
        #[arg(long)]
        expect: String,
    },
    /// Resume an interrupted reviewed operation, or stop further removals.
    Recover {
        #[arg(long)]
        stop: bool,
    },
    /// Read a verified archived Run or private session, including its history.
    Inspect(Record),
    /// Restore exact recorded evidence to the active store.
    Restore(Record),
}

#[derive(clap::Args)]
pub struct Record {
    #[arg(value_enum)]
    kind: Kind,
    id: String,
    /// Select an exact version if multiple versions exist for this ID.
    #[arg(long)]
    sha256: Option<String>,
}
#[derive(Clone, Copy, clap::ValueEnum)]
enum Kind {
    Sessions,
    Runs,
}

fn sync_parent(path: &Path) -> Result<()> {
    fs::File::open(path.parent().context("Missing parent")?)?.sync_all()?;
    Ok(())
}
fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    if path.try_exists()? {
        ensure!(
            fs::read(path)? == bytes,
            "Conflicting existing file: {}",
            path.display()
        );
    } else {
        workspace::atomic_create(path, bytes)?;
    }
    sync_parent(path)?;
    // The cold store or journal directory itself may have just been created.
    if let Some(parent) = path.parent() {
        sync_parent(parent)?
    }
    Ok(())
}
fn remove_verified(path: &Path, sha: &str) -> Result<()> {
    ensure!(
        hash(&fs::read(path)?) == sha,
        "Changed file: {}",
        path.display()
    );
    fs::remove_file(path)?;
    sync_parent(path)
}

#[derive(Serialize, Deserialize)]
struct Journal {
    review_sha256: String,
    plan: Plan,
}

impl Journal {
    fn load(w: &Workspace) -> Result<Self> {
        let j: Self = serde_json::from_slice(&fs::read(w.path(archive::PENDING)?)?)?;
        ensure!(
            j.plan.format == "retention-plan-v1" && j.plan.digest()? == j.review_sha256,
            "Invalid retention journal"
        );
        let session = j.plan.policy.scope.session();
        for item in &j.plan.selected {
            ensure!(
                item.hold.is_none()
                    && Locator::parse(&item.loc.path(session), session)? == item.loc,
                "Invalid selection in retention journal"
            );
        }
        Ok(j)
    }
}

fn copy_unit(
    w: &Workspace,
    loc: &Locator,
    session: bool,
    db: Option<&rusqlite::Connection>,
) -> Result<()> {
    let path = w.path(&loc.path(session))?;
    if !path.try_exists()? {
        let bytes = if session {
            let unit = Unit::load(db.context("Missing active database")?, &loc.id)?
                .context("Missing live session and archive")?;
            serde_json::to_vec(&unit)?
        } else {
            fs::read(w.path(&archive::run_path(&loc.id))?)?
        };
        ensure!(
            hash(&bytes) == loc.sha256,
            "Source changed after review: {}",
            loc.id
        );
        archive::publish_copy(w, loc, session, &bytes)?;
    }
    archive::read(w, loc, session)?;
    Ok(())
}

fn apply_journal(w: &Workspace, j: &Journal) -> Result<Value> {
    let p = &j.plan;
    let scope = p.policy.scope;
    let session = scope.session();
    let before = archive::disk_bytes(w)?;
    if !scope.expires() {
        archive::discard_partial(w, session)?;
        let db = if session {
            archive::open_read(w)?
        } else {
            None
        };
        for item in &p.selected {
            copy_unit(w, &item.loc, session, db.as_ref())?;
        }
    }
    if scope == Scope::Runs {
        index::rebuild(w)?;
    }
    // Recheck incoming references, terminal state and pressure after publishing all
    // cold copies. A recovered batch may already have removed some reviewed items.
    let (fresh, _) = policy::plan(w, &p.policy, p.day)?;
    let allowed: std::collections::BTreeSet<_> =
        fresh.selected.iter().map(|i| i.loc.path(session)).collect();
    if scope == Scope::Sessions {
        let path = w.path(archive::DATABASE)?;
        ensure!(path.is_file(), "Missing active database during recovery");
        let mut db = crate::storage::open(&path)?.0;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for i in &p.selected {
            let loc = &i.loc;
            let cold = loc.path(true);
            if let Some(active) = Unit::load(&tx, &loc.id)? {
                ensure!(
                    allowed.contains(&cold) && hash(&serde_json::to_vec(&active)?) == loc.sha256,
                    "Session changed or held: {}",
                    loc.id
                );
                archive::read(w, loc, true)?;
                tx.execute("DELETE FROM ledger WHERE session=?1", [&loc.id])?;
                tx.execute("DELETE FROM sessions WHERE id=?1", [&loc.id])?;
            }
        }
        tx.commit()?;
        db.execute_batch("VACUUM")?;
        let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        ensure!(
            busy == 0,
            "Close SQLite readers and recover to finish reclaiming space"
        );
    } else {
        for i in &p.selected {
            let loc = &i.loc;
            let cold = loc.path(session);
            let path = if scope.expires() {
                w.path(&cold)?
            } else {
                w.path(&archive::run_path(&loc.id))?
            };
            if path.try_exists()? {
                ensure!(
                    allowed.contains(&cold),
                    "Record changed or held: {}",
                    loc.id
                );
                archive::read(w, loc, session)?;
                remove_verified(&path, &loc.sha256)?;
            }
        }
    }
    if scope == Scope::RunArchives {
        index::rebuild(w)?;
    }
    let report = json!({"status":"applied","review_sha256":j.review_sha256,"scope":scope,"records":p.selected.len(),
        "runtime_bytes_before":before,"runtime_bytes_after":archive::disk_bytes(w)?});
    workspace::atomic_write(
        &w.path(LAST)?,
        &serde_json::to_vec(&json!({"journal":j,"report":report}))?,
    )?;
    sync_parent(&w.path(LAST)?)?;
    clear(w)?;
    Ok(report)
}
fn receipt_current(w: &Workspace, j: &Journal) -> Result<bool> {
    let scope = j.plan.policy.scope;
    let db = if scope == Scope::Sessions {
        archive::open_read(w)?
    } else {
        None
    };
    for item in &j.plan.selected {
        let loc = &item.loc;
        Locator::parse(&loc.path(scope.session()), scope.session())?;
        if scope.expires() {
            if w.path(&loc.path(scope.session()))?.try_exists()? {
                return Ok(false);
            }
        } else {
            if scope == Scope::Runs && w.path(&archive::run_path(&loc.id))?.try_exists()? {
                return Ok(false);
            }
            if let Some(db) = &db
                && Unit::load(db, &loc.id)?.is_some()
            {
                return Ok(false);
            }
            archive::read(w, loc, scope.session())?;
        }
    }
    Ok(true)
}
fn clear(w: &Workspace) -> Result<()> {
    let path = w.path(archive::PENDING)?;
    fs::remove_file(&path)?;
    sync_parent(&path)
}
fn record(w: &Workspace, r: &Record, restore: bool) -> Result<Value> {
    let session = matches!(r.kind, Kind::Sessions);
    let id = if session {
        &r.id
    } else {
        r.id.strip_prefix("RUN-").unwrap_or(&r.id)
    };
    crate::records::identifier(id)?;
    let matches: Vec<_> = archive::list(w, session)?
        .into_iter()
        .filter(|l| l.id == id && r.sha256.as_ref().is_none_or(|h| h == &l.sha256))
        .collect();
    let loc = matches.first().context("No matching archived record")?;
    ensure!(
        matches.iter().all(|l| l.sha256 == loc.sha256),
        "Multiple archived versions; select --sha256 from retention preview"
    );
    let data = archive::read(w, loc, session)?;
    if !restore {
        let content = if session {
            serde_json::from_slice(&data)?
        } else {
            json!(std::str::from_utf8(&data)?)
        };
        return Ok(json!({"archive":loc.path(session),"sha256":loc.sha256,"content":content}));
    }
    if session {
        let unit = Unit::decode(&data, id)?;
        let mut db = crate::storage::open(&w.path(archive::DATABASE)?)?.0;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(existing) = Unit::load(&tx, id)? {
            ensure!(
                serde_json::to_vec(&existing)? == data,
                "Conflicting active session {id}"
            );
        } else {
            unit.insert(&tx)?;
        }
        tx.commit()?;
    } else {
        publish(&w.path(&archive::run_path(id))?, &data)?;
    }
    Ok(json!({"status":"restored","id":id,"sha256":loc.sha256,"archive":loc.path(session)}))
}

pub fn run(w: &Workspace, action: &Action) -> Result<Value> {
    let _lock = if matches!(action, Action::Inspect(_)) {
        None
    } else {
        Some(WorkspaceLock::retention(w)?)
    };
    let pending = w.path(archive::PENDING)?.try_exists()?;
    let day = Utc::now().date_naive();
    match action {
        Action::Recover { stop } => {
            if !pending {
                return Ok(json!({"status":"no_pending_operation"}));
            }
            let j = Journal::load(w)?;
            if *stop {
                if !j.plan.policy.scope.expires() {
                    archive::discard_partial(w, j.plan.policy.scope.session())?;
                }
                let index_error = if j.plan.policy.scope.session() {
                    None
                } else {
                    index::rebuild(w).err().map(|e| format!("{e:#}"))
                };
                clear(w)?;
                Ok(
                    json!({"status":"stopped","review_sha256":j.review_sha256,"index_error":index_error}),
                )
            } else {
                apply_journal(w, &j)
            }
        }
        Action::Inspect(r) => record(w, r, false),
        Action::Restore(r) => {
            ensure!(!pending, "Run retention recover first");
            record(w, r, true)
        }
        Action::Preview(policy) => Ok(policy::plan(w, policy, day)?.1),
        Action::Apply { policy, expect } => {
            crate::scenarios::require_no_pending_apply(w)?;
            if pending {
                let j = Journal::load(w)?;
                ensure!(
                    &j.review_sha256 == expect
                        && serde_json::to_value(policy)? == serde_json::to_value(&j.plan.policy)?,
                    "Another retention review is pending; use retention recover"
                );
                return apply_journal(w, &j);
            }
            let (plan, _) = policy::plan(w, policy, day)?;
            if plan.digest()? != *expect {
                let last = w.path(LAST)?;
                if last.try_exists()? {
                    let receipt: Value = serde_json::from_slice(&fs::read(last)?)?;
                    if receipt["report"]["review_sha256"] == *expect {
                        let j: Journal = serde_json::from_value(receipt["journal"].clone())?;
                        if j.plan.digest()? == *expect
                            && serde_json::to_value(&j.plan.policy)?
                                == serde_json::to_value(policy)?
                            && receipt_current(w, &j)?
                        {
                            return Ok(
                                json!({"status":"already_applied","receipt":receipt["report"]}),
                            );
                        }
                    }
                }
                anyhow::bail!("Retention preview is stale or mismatched; preview again")
            }
            if plan.selected.is_empty() {
                return Ok(json!({"status":"nothing_selected","review_sha256":expect}));
            }
            let j = Journal {
                review_sha256: expect.clone(),
                plan,
            };
            publish(&w.path(archive::PENDING)?, &serde_json::to_vec(&j)?)?;
            apply_journal(w, &j)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    // Exercise durable states at both boundaries of the real SQLite transaction.
    // Deliberately leave the real journal in place, as if the process had exited.
    #[test]
    fn interrupted_session_publication_and_committed_removal_reconcile() {
        for committed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let w = Workspace::at(dir.path().to_owned());
            let path = w.path(archive::DATABASE).unwrap();
            let store = Store::open(&path).unwrap();
            let id = "interrupted-session";
            store
                .save(
                    id,
                    &json!({"id":id,"status":"completed","provider_fingerprint":"test",
                "history":[],"pending":[],"questions":[],"stage":"prd","last_output":"done"}),
                )
                .unwrap();
            store
                .begin_call(id, "call-one", "read_document", "{}")
                .unwrap();
            store
                .finish_call(id, "call-one", "completed", "exact bytes")
                .unwrap();
            drop(store);
            let policy = Policy {
                scope: Scope::Sessions,
                older_than_days: None,
                max_count: Some(0),
                max_bytes: None,
                stage: None,
                holds: vec![],
            };
            let (plan, _) = policy::plan(&w, &policy, Utc::now().date_naive()).unwrap();
            let j = Journal {
                review_sha256: plan.digest().unwrap(),
                plan,
            };
            publish(
                &w.path(archive::PENDING).unwrap(),
                &serde_json::to_vec(&j).unwrap(),
            )
            .unwrap();
            assert!(WorkspaceLock::acquire(&w).is_err());
            let loc = &j.plan.selected[0].loc;
            if committed {
                let db = archive::open_read(&w).unwrap().unwrap();
                copy_unit(&w, loc, true, Some(&db)).unwrap();
                drop(db);
                let db = rusqlite::Connection::open(&path).unwrap();
                db.execute_batch("BEGIN; DELETE FROM ledger; DELETE FROM sessions; COMMIT")
                    .unwrap();
            } else {
                let directory = w.path(archive::PRIVATE).unwrap();
                fs::create_dir_all(&directory).unwrap();
                fs::write(directory.join(".retention-partial"), b"unfinished copy").unwrap();
            }
            let done = run(&w, &Action::Recover { stop: false }).unwrap();
            assert_eq!(done["status"], "applied");
            assert_eq!(
                run(&w, &Action::Recover { stop: false }).unwrap()["status"],
                "no_pending_operation"
            );
            assert!(Store::open(&path).unwrap().sessions().unwrap().is_empty());
            let saved = archive::read(&w, loc, true).unwrap();
            assert_eq!(
                Unit::decode(&saved, id).unwrap().calls[0].result.as_deref(),
                Some("exact bytes")
            );
            assert!(WorkspaceLock::acquire(&w).is_ok());
        }
    }

    #[test]
    fn new_reference_after_publication_protects_live_run_during_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::at(dir.path().to_owned());
        let source = w.path(&archive::run_path("pilot")).unwrap();
        let note=workspace::note(json!({"type":"agent_run","id":"RUN-pilot","title":"Pilot","workflow_status":"completed"}),"# Pilot").unwrap();
        publish(&source, note.as_bytes()).unwrap();
        let p = Policy {
            scope: Scope::Runs,
            older_than_days: None,
            max_count: Some(0),
            max_bytes: None,
            stage: None,
            holds: vec![],
        };
        let (plan, _) = policy::plan(&w, &p, Utc::now().date_naive()).unwrap();
        let j = Journal {
            review_sha256: plan.digest().unwrap(),
            plan,
        };
        publish(
            &w.path(archive::PENDING).unwrap(),
            &serde_json::to_vec(&j).unwrap(),
        )
        .unwrap();
        let loc = &j.plan.selected[0].loc;
        copy_unit(&w, loc, false, None).unwrap();
        fs::write(
            w.path("Order.canvas").unwrap(),
            r#"{"file":"90_Agent/Runs/RUN-pilot.md"}"#,
        )
        .unwrap();
        assert!(run(&w, &Action::Recover { stop: false }).is_err());
        assert_eq!(fs::read(source).unwrap(), note.as_bytes());
        assert_eq!(
            run(&w, &Action::Recover { stop: true }).unwrap()["status"],
            "stopped"
        );
        assert!(WorkspaceLock::acquire(&w).is_ok());
    }
}
