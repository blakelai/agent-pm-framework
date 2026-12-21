//! Offline observation after ordinary Chat, including operator review pauses.
use super::*;
use crate::{records::Records, store::Store, tools::run_pm};

const MANIFEST: &str = "3d6bb445aa0a040ff605f56716c1ce06adff41d9d8b828e9970d922247e8e52f";
const REVISION: &str = "5bad6f8dcfdc582e51c8859dfbe43cb7f0352ae6";

fn verify(w: &Workspace, case: &str, root: &Path, id: &str) -> Result<Value> {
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
    let calls = store.calls(id)?;
    let actions: Vec<_> = calls
        .iter()
        .map(|c| json!({"tool":c.name,"status":c.status,"id":c.call_id}))
        .collect();
    let reviews:Vec<_>=s.draft_reviews.iter().map(|r|json!({
        "path":r.packet.path,"candidate_sha256":r.candidate_sha256,"state":r.state,
        "outcome":r.outcome,"contract_repair":r.contract_repair.is_some(),"error":r.error.is_some()
    })).collect();
    let questions: Vec<_> = s
        .questions
        .iter()
        .map(|q| {
            json!({
                "path":q.path,"answered":q.answer.is_some(),"resolved":q.resolved
            })
        })
        .collect();
    Ok(json!({
        "revision":REVISION,"manifest_sha256":MANIFEST,"start_sha256":files[start],
        "session_id":id,"status":s.status,"provider_fingerprint":s.provider_fingerprint,
        "actions":actions,"questions":questions,"reviews":reviews
    }))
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
    let session = participant
        .map(|(root, id)| verify(w, case, root, id))
        .transpose()?;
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
        for d in records
            .active
            .iter()
            .filter(|d| d.kind == kind && !d.body.trim().is_empty())
        {
            paths.push(d.path.clone());
            artifacts.push(json!({"kind":kind,"path":d.path,"id":d.id,"version":d.metadata["version"],"sha256":d.hash}));
        }
        let outcome = if !paths.is_empty() {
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
    let plans: Vec<_> = records
        .active
        .iter()
        .filter(|d| d.kind == "delivery_plan")
        .collect();
    if case == "greenfield" {
        gate(
            "capacity_figures",
            !plans.is_empty(),
            plans.iter().any(|d| {
                d.metadata["doc_status"] == "draft"
                    && d.metadata["sprint"].is_null()
                    && ["56", "89", "80.58", "8.42"]
                        .iter()
                        .all(|n| d.body.contains(n))
            }),
            "Saved draft figures only. Review attribution, units, sequence and unresolved policy separately.",
        );
    } else {
        gate(
            "plan_revision",
            !plans.is_empty(),
            plans.iter().any(|d| {
                d.metadata["version"].as_u64().is_some_and(|v| v > 1)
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
        gate(
            "current_design",
            reached,
            coverage["mapping_diagnostics"] == json!([])
                && coverage["pbi_design"].as_object().is_some_and(|pbis| {
                    !pbis.is_empty()
                        && pbis.values().all(|p| {
                            p["acceptance_criteria"].as_object().is_some_and(|acs| {
                                !acs.is_empty()
                                    && acs.values().all(|ids| {
                                        ids.as_array()
                                            .is_some_and(|cases| cases.iter().any(current))
                                    })
                            })
                        })
                }),
            "See native.coverage for AC links, diagnostics and source freshness. Execution and UAT are unscored.",
        );
    }
    Ok(json!({
        "format":"pm-agent-observation-v1","kind":if participant.is_some(){"participant"}else{"fixed"},
        "case":case,"session":session,"observer_version":env!("CARGO_PKG_VERSION"),
        "observer_sha256":runner_hash()?,"artifacts":artifacts,"checks":checks,
        "native":native,"semantic_review":Outcome::NotRun
    }))
}
