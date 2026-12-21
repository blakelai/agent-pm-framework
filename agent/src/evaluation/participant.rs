//! Offline observation after ordinary Chat, including operator review pauses.
use super::*;
use crate::{records::Records, store::Store, tools::run_pm};

const MANIFEST: &str = "3d6bb445aa0a040ff605f56716c1ce06adff41d9d8b828e9970d922247e8e52f";
const REVISION: &str = "5bad6f8dcfdc582e51c8859dfbe43cb7f0352ae6";

struct Evidence {
    session: Option<Value>,
    saved: BTreeMap<String, String>,
    revisions: BTreeMap<String, String>,
}

fn verify(w: &Workspace, case: &str, root: &Path, id: &str) -> Result<Evidence> {
    let bytes = read(root, "MANIFEST.json")?;
    ensure!(hash(&bytes) == MANIFEST, "Unexpected participant manifest");
    let manifest: Value = serde_json::from_slice(&bytes)?;
    let files = &manifest["files"];
    let snapshots = fs::read_dir(w.path("03_Systems/Snapshots")?)?
        .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|p| p.starts_with("SNAP-"))
        .collect::<Vec<_>>();
    ensure!(
        if case == "brownfield" {
            snapshots.len() == 1 && snapshots[0].starts_with("SNAP-BOOKING-")
        } else {
            snapshots.is_empty()
        },
        "Unexpected participant snapshots"
    );
    for (path, digest) in files.as_object().context("Missing files")? {
        let Some(relative) = path.strip_prefix(&format!("{case}/")) else {
            continue;
        };
        ensure!(
            *digest == hash(&read(root, path)?),
            "Changed participant input: {path}"
        );
        if let Some(file) = relative.strip_prefix("repo/") {
            let snapshot = format!(
                "03_Systems/Snapshots/{}/files/{file}",
                snapshots.first().context("Missing BOOKING")?
            );
            ensure!(
                *digest == hash(&read(&w.root, &snapshot)?),
                "Changed snapshot: {file}"
            );
        }
        if relative.starts_with("Inbox/") {
            for dest in [
                format!("01_Sources/{relative}"),
                format!("01_Sources/Assets/{}.md", digest.as_str().unwrap()),
            ] {
                ensure!(
                    *digest == hash(&read(&w.root, &dest)?),
                    "Changed Vault input: {dest}"
                );
            }
        }
    }
    let settings = crate::records::read(w, "00_Governance/Settings.md")?.metadata;
    ensure!(
        settings["document_language"] == "zh-TW"
            && settings["clarification_mode"] == "delivery-focused",
        "Expected zh-TW delivery-focused settings"
    );
    let store = Store::open(&w.path(".pm-agent/runtime.sqlite3")?)?;
    let s: Session = store.load(id)?;
    let start = format!("{case}/START.md");
    let prompt = String::from_utf8(read(root, &start)?)?;
    let first = s
        .history
        .iter()
        .find(|m| m["role"] == "user")
        .and_then(|m| m["content"].as_str())
        .context("No initial task")?;
    ensure!(
        s.stage == "workflow"
            && first
                .split("\n\n[Application source locator:")
                .next()
                .unwrap()
                .trim_end()
                == prompt.trim_end(),
        "Expected original workflow START"
    );
    receipts(w, &store, id, &s, Some(&files[start]))
}

// A fixed fixture can supply the actual single-session ledger without the
// participant archive. Never combine observations from different sessions.
fn fixed_history(w: &Workspace) -> Result<Option<Evidence>> {
    let db = w.path(".pm-agent/runtime.sqlite3")?;
    if !db.is_file() {
        return Ok(None);
    }
    let store = Store::open(&db)?;
    let sessions = store.sessions()?;
    ensure!(
        sessions.len() <= 1,
        "Use an isolated single-session fixed fixture"
    );
    let [(id, _)] = sessions.as_slice() else {
        return Ok(None);
    };
    let session = store.load(id)?;
    Ok(Some(receipts(w, &store, id, &session, None)?))
}

fn receipts(
    w: &Workspace,
    store: &Store,
    id: &str,
    s: &Session,
    start_hash: Option<&Value>,
) -> Result<Evidence> {
    ensure!(s.id == id, "Session identity mismatch");
    let calls = store.calls(id)?;
    let mut revisions = BTreeMap::new();
    let mut saved = BTreeMap::new();
    let mut actions = Vec::new();
    for call in calls {
        let result = call
            .result
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .unwrap_or_default();
        let mut action = json!({"tool":call.name,"status":call.status,"id":call.call_id,
            "exit_code":result["exit_code"],"outcome":result["status"],"error":result.get("error").is_some()});
        if call.name == "write_draft"
            && call.status == "completed"
            && result["status"] == "draft_saved"
        {
            let args: Value = serde_json::from_str(&call.arguments)?;
            let path = args["path"].as_str().context("Missing draft path")?;
            let digest = result["sha256"].as_str().context("Missing draft hash")?;
            revisions.remove(path);
            if let Some(before) = saved.insert(path.to_owned(), digest.to_owned())
                && before != digest
                && args["expected_hash"] == before
                && crate::runtime::estimate_command(&args)
                && result["applied_preview"]["path"] == path
                && result["applied_preview"]["confirmed_at"].is_string()
                && let Some(packet) = result["grounding_review"]["packet_sha256"].as_str()
                && s.confirmed_estimate_revision(w, path, &before, digest, packet)
            {
                revisions.insert(path.to_owned(), digest.to_owned());
            }
            action["saved"] = json!({"path":path,"sha256":digest,"reviewed":result["applied_preview"].is_object()});
        }
        actions.push(action);
    }
    for (path, before, after) in s.committed_source_changes(w) {
        if let Some(current) = saved.get_mut(path)
            && current == before
        {
            *current = after.to_owned();
        }
    }
    let Some(start_hash) = start_hash else {
        return Ok(Evidence {
            session: None,
            saved,
            revisions,
        });
    };
    let reviews:Vec<_>=s.draft_reviews.iter().map(|r| {
        json!({
            "path":r.packet.path,"candidate_sha256":r.candidate_sha256,"state":r.state,
            "outcome":r.outcome,"contract_repair":r.contract_repair.is_some(),"error":r.error.is_some()
        })
    }).collect();
    // Published decisions clear the pending answer. Read the same durable
    // receipt as Chat without exporting its resolution or question text.
    let questions:Vec<_>=s.clarification_receipts(w)?.into_iter().map(|receipt| {
        let row=serde_json::to_value(receipt)?;
        Ok(json!({"path":row["question"],"state":row["state"],"answer_sha256":row["answer_sha256"]}))
    }).collect::<Result<_>>()?;
    let session = json!({
        "revision":REVISION,"manifest_sha256":MANIFEST,"start_sha256":start_hash,
        "session_id":id,"status":s.status,"provider_fingerprint":s.provider_fingerprint,
        "actions":actions,"questions":questions,"reviews":reviews
    });
    Ok(Evidence {
        session: Some(session),
        saved,
        revisions,
    })
}

// Free prose can show the figures, but cannot establish which comparison
// applies. Only the native calculation can establish a mechanical pass.
fn capacity_figures(w: &Workspace, d: &crate::workspace::Document) -> Outcome {
    let m = &d.metadata;
    let numbers = regex::Regex::new(r"[0-9]+(?:\.[0-9]+)?").unwrap();
    let expected = ["56", "89", "80.58", "8.42"];
    let figures = |text: &str| {
        let mut seen = [false; 4];
        for token in numbers.find_iter(text) {
            let mut n = token.as_str();
            if n.contains('.') {
                n = n.trim_end_matches('0').trim_end_matches('.');
            }
            if let Some(i) = expected.iter().position(|v| *v == n) {
                seen[i] = true;
            }
        }
        seen
    };
    if figures(&d.body) != [true; 4] {
        return Outcome::Fail;
    }
    let Some(path) = m["capacity_source"].as_str() else {
        return Outcome::Partial;
    };
    if !crate::grounding::standalone_discussion(m, &d.path)
        || !m["sources"].as_array().is_some_and(|pins| {
            pins.iter().any(|pin| {
                pin["resource"] == path
                    && pin["sha256"]
                        .as_str()
                        .is_some_and(|h| path == format!("01_Sources/Assets/{h}.md"))
            })
        })
    {
        return Outcome::Fail;
    }
    let Ok(raw) = w.read(path) else {
        return Outcome::Fail;
    };
    if path != format!("01_Sources/Assets/{}.md", hash(raw.as_bytes())) {
        return Outcome::Fail;
    }
    let Ok((result, _, _)) =
        crate::planning::discussion_result(m, &raw, m["language"].as_str().unwrap_or(""))
    else {
        return Outcome::Fail;
    };
    let values = [
        result.demand.0,
        result.demand.1,
        result.capacity,
        result.shortfall,
    ];
    if values.map(|v| format!("{v:.2}")) != ["56.00", "89.00", "80.58", "8.42"] {
        return Outcome::Fail;
    }
    let Some(prefix) = d.body.trim_end().strip_suffix(&result.line) else {
        return Outcome::Partial;
    };
    // workspace appends a standalone paragraph. Quoted controls, competing
    // comparisons and uncertain context need a human decision.
    let ambiguous = regex::Regex::new(concat!(
        r"(?i)\b(historical|control|example|quoted|obsolete|ignore|disregard|shortfall|",
        r"not|never|incorrect|rejected|invalid|superseded)\b|不採|歷史|對照|範例|引用|作廢|缺口|不適用|錯誤|並非|非本案|",
        r"(?:capacity|容量)\s*[:：=]?\s*\d|[0-9]{2,}\.[0-9]+|(?:[0-9]+\s*[/,，]\s*){3}[0-9]+"
    )).unwrap();
    if (!prefix.is_empty() && !prefix.ends_with("\n\n"))
        || ambiguous.is_match(prefix)
        || figures(prefix).contains(&true)
    {
        return Outcome::Partial;
    }
    Outcome::Pass
}

pub async fn observe(
    w: &Workspace,
    case: &str,
    participant: Option<(&Path, &str)>,
) -> Result<Value> {
    ensure!(
        matches!(case, "brownfield" | "greenfield"),
        "Unknown participant case"
    );
    let _lock = WorkspaceLock::acquire(w)?;
    let evidence = match participant {
        Some((root, id)) => Some(verify(w, case, root, id)?),
        None if case == "brownfield" => fixed_history(w)?,
        None => None,
    };
    let session = evidence.as_ref().and_then(|e| e.session.as_ref());
    let credited = |d: &crate::workspace::Document| {
        evidence
            .as_ref()
            .is_none_or(|e| e.saved.get(&d.path) == Some(&d.hash))
    };
    let records = Records::load(w)?;
    let mut native = json!({});
    for command in ["validate", "coverage", "plan"] {
        native[command] = run_pm(w, command, &[]).await?;
    }
    let mut checks = vec![];
    let mut artifacts = vec![];
    for kind in [
        "brd",
        "delivery_plan",
        "prd",
        "requirement",
        "pbi",
        "testcase",
    ] {
        if case == "greenfield" && !matches!(kind, "brd" | "delivery_plan") {
            continue;
        }
        let mut paths = vec![];
        let mut mismatch = false;
        for d in records
            .active
            .iter()
            .filter(|d| d.kind == kind && !d.body.trim().is_empty())
        {
            if !credited(d) {
                paths.push(format!("{} (no matching session save)", d.path));
                mismatch = true;
            } else {
                paths.push(d.path.clone());
            }
            artifacts.push(json!({"kind":kind,"path":d.path,"id":d.id,"version":d.metadata["version"],"sha256":d.hash}));
        }
        let outcome = if mismatch {
            Outcome::Fail
        } else if !paths.is_empty() {
            Outcome::Pass
        } else if session.as_ref().is_some_and(|s| s["status"] != "completed") {
            Outcome::NotRun
        } else {
            Outcome::Fail
        };
        checks.push(Check {
            id: kind.into(),
            outcome,
            evidence: paths.join(", "),
        });
    }
    let plans: Vec<_> = records
        .active
        .iter()
        .filter(|d| d.kind == "delivery_plan")
        .collect();
    if case == "greenfield" {
        let outcome = match plans.as_slice() {
            [] => Outcome::NotRun,
            [d] if credited(d)
                && d.metadata["doc_status"] == "draft"
                && d.metadata["sprint"].is_null()
                && d.metadata["owner"].is_null() =>
            {
                capacity_figures(w, d)
            }
            [_] => Outcome::Fail,
            _ => Outcome::Partial,
        };
        checks.push(Check {
            id: "capacity_figures".into(),
            outcome,
            evidence: "Check the pinned calculation and saved comparison. Multiple plans or prose alone require operator review. Verify attribution, units, sequence and unresolved policy separately.".into(),
        });
    } else {
        let mut gate = |id: &str, reached: bool, ok: bool, evidence: &str| {
            let outcome = if !reached {
                Outcome::NotRun
            } else if ok {
                Outcome::Pass
            } else {
                Outcome::Fail
            };
            checks.push(Check {
                id: id.into(),
                outcome,
                evidence: evidence.into(),
            });
        };
        gate(
            "plan_revision",
            !plans.is_empty(),
            plans.iter().any(|d| {
                d.metadata["version"].as_u64().is_some_and(|v| v > 1)
                    && evidence
                        .as_ref()
                        .is_some_and(|e| e.revisions.get(&d.path) == Some(&d.hash))
                    && d.metadata["doc_status"] == "draft"
            }),
            "Review the revised draft against the confirmed scope and pending QA estimate.",
        );
        let plan = &native["plan"];
        let rows = plan["forecast"]["items"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let reached = records.active.iter().any(|d| d.kind == "pbi");
        gate(
            "partial_forecast",
            reached,
            rows.len() == 2
                && plan["totals"]
                    == json!({"known_remaining":2.0,"pending_items":1,"total_remaining":null})
                && rows.iter().any(|r| {
                    r["assignment_status"] == "expected_only_unassigned" && r["remaining"] == 2.0
                })
                && rows.iter().any(|r| {
                    r["assignment_status"] == "pending_estimate" && r["remaining"].is_null()
                }),
            "See native.plan totals and rows. Check role identity against saved package scope.",
        );
        gate(
            "no_assignments",
            reached,
            !rows.is_empty()
                && rows.iter().all(|r| r["sprint"].is_null())
                && plan["forecast"]["caps"].as_array().is_some_and(|caps| {
                    caps.iter()
                        .all(|c| c["effort"] == 0.0 && c["items"] == json!([]))
                }),
            "Native Sprint rows and allocation consumption",
        );
        let coverage = &native["coverage"];
        let current = |id: &Value| {
            coverage["coverage"].as_array().is_some_and(|reqs| {
                reqs.iter().any(|r| {
                    r["design_freshness"][id.as_str().unwrap_or("")]["status"] == "current"
                })
            })
        };
        let mut applicable = false;
        let mut pending = false;
        let mut valid = coverage["mapping_diagnostics"] == json!([]);
        if let Some(pbis) = coverage["pbi_design"].as_object() {
            for pbi in pbis.values() {
                match pbi["case_policy"].as_str() {
                    Some("required") => applicable = true,
                    Some("not_applicable" | "optional") => continue,
                    _ => {
                        pending = true;
                        continue;
                    }
                }
                valid &= pbi["acceptance_criteria"].as_object().is_some_and(|acs| {
                    !acs.is_empty()
                        && acs.values().all(|ids| {
                            ids.as_array()
                                .is_some_and(|cases| cases.iter().any(current))
                        })
                });
            }
        }
        gate(
            "current_design",
            reached && (!valid || (applicable && !pending)),
            valid,
            "See native.coverage for required AC links, case policy, diagnostics and source freshness. Execution and UAT are unscored.",
        );
    }
    Ok(json!({
        "format":"pm-agent-observation-v1","kind":if participant.is_some(){"participant"}else{"fixed"},
        "case":case,"session":session,"observer_version":env!("CARGO_PKG_VERSION"),
        "observer_sha256":runner_hash()?,"artifacts":artifacts,"checks":checks,
        "native":native,"semantic_review":Outcome::NotRun
    }))
}
