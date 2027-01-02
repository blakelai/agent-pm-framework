//! Observe effects, never infer the user's acceptance from the transcript.
//! A checklist names expected writes. Only the local ledger identifies saves.
use super::*;
use std::collections::BTreeSet;

fn outputs(steps: &[Value]) -> BTreeSet<&str> {
    steps
        .iter()
        .flat_map(|s| s["outputs"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect()
}

// The boundary identifies operations after a user input. It says nothing
// about whether that input starts a different task. Steering, clarification,
// confirmation and context compaction keep the same observation window.
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub(super) struct Window {
    start: usize,
    previous: BTreeSet<String>,
    pub(super) planned: bool,
}

impl State {
    /// Resolve attribution once before dispatch. This is never an edit grant.
    /// A base that has since gone stale can still identify the attempted
    /// revision. Normal preparation and commit independently check freshness.
    pub(super) fn attempted_path(&self, call: &Call) -> Option<String> {
        if call.name != "write_draft" {
            return None;
        }
        let args: Value = serde_json::from_str(&call.arguments).ok()?;
        let target = args["target"].as_str()?;
        if let Some(pin) = self.pins.get(target) {
            return Some(pin.path.clone());
        }
        if target.contains('/') || target.ends_with(".md") {
            return Some(target.to_owned());
        }
        let pin = self.pins.get(args["base_ref"].as_str()?)?;
        (pin.document_id.as_deref() == Some(target)).then(|| pin.path.clone())
    }
    pub(in crate::runtime) fn begin_observation(&mut self, start: usize, questions: &[Question]) {
        self.window = Window {
            start,
            previous: questions.iter().map(|q| q.path.clone()).collect(),
            planned: false,
        };
    }
    pub(in crate::runtime) fn replace_plan(&mut self, steps: &[Value]) -> Result<()> {
        self.render(steps)?;
        ensure!(
            outputs(steps).len() <= 512,
            "Keep the current plan within 512 output paths."
        );
        self.plan = steps.to_vec();
        self.window.planned = true;
        Ok(())
    }
}

impl Session {
    fn outcomes(&self, w: &Workspace) -> Result<BTreeMap<String, Value>> {
        let mut rows = BTreeMap::<String, Value>::new();
        let chat = self.chat.as_ref().context("Missing chat")?;
        let executions = self
            .tool_executions
            .iter()
            .flat_map(|(&at, calls)| calls.values().map(move |id| (id.as_str(), at)))
            .collect::<BTreeMap<_, _>>();
        let ids = executions.keys().copied().collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(rows);
        }
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        for call in store.draft_calls(&self.id, &ids)? {
            let active = executions[call.call_id.as_str()] >= chat.window.start;
            let result: Value = serde_json::from_str(call.result.as_deref().unwrap_or("null"))?;
            let saved = matches!(result["status"].as_str(), Some("saved" | "draft_saved"));
            if saved || result["status"] == "unchanged" {
                let doc = &result["document"];
                let path = tools::string(doc, "path")?;
                let sha = tools::string(if saved { &result } else { doc }, "sha256")?;
                let row = rows.entry(path.into()).or_insert_with(|| json!({}));
                if saved {
                    row["last_save"] = json!({"sha256":sha,"version":doc["version"],"readiness":result["readiness"],"this_turn":active});
                }
                row["id"] = doc["id"].clone();
                row["version"] = doc["version"].clone();
                row["sha256"] = json!(sha);
                row["readiness"] = result["readiness"].clone();
                row["latest_submission"] = json!(if saved { "saved" } else { "unchanged" });
                row["this_turn"] = json!(active);
                row["review_at_submission"] = json!(
                    saved || (result["review"] == "supported" && result["claim_proof"].is_object())
                );
                continue;
            }
            // Only the recorded operation may identify a rejected target.
            // Neither later pins nor a current catalog can reconstruct it.
            let Some(path) = result["attempted_path"].as_str() else {
                continue;
            };
            if active || rows.contains_key(path) {
                let row = rows.entry(path.into()).or_insert_with(|| json!({}));
                row["latest_submission"] = json!("not_applied");
                row["this_turn"] = json!(active);
            }
        }
        for (path, row) in &mut rows {
            row["proof"] = match row["sha256"].as_str() {
                Some(sha) => crate::claims::handoff(w, path, sha),
                None => json!({"state":"no_receipt"}),
            };
            row["effect"] = json!(if row["this_turn"] != true {
                "prior"
            } else if row["latest_submission"] == "not_applied" {
                "not_applied"
            } else if row["proof"]["state"] != "current" || row["review_at_submission"] != true {
                "unverified"
            } else if row["last_save"]["this_turn"] == true
                && row["last_save"]["sha256"] == row["sha256"]
            {
                "saved"
            } else {
                "verified_existing"
            });
        }
        Ok(rows)
    }

    /// No user text, captures, model replies or proposed changes enter this
    /// receipt. Verification alone never establishes a new revision.
    pub fn handoff(&self, w: &Workspace) -> Option<Value> {
        let chat = self.chat.as_ref()?;
        self.handoff_from(w, &chat.decision_rows(self, w).ok()?)
    }
    pub(super) fn handoff_from(&self, w: &Workspace, decisions: &[Value]) -> Option<Value> {
        let chat = self.chat.as_ref()?;
        let adoption = decisions
            .iter()
            .filter(|d| d["adoption"].is_array())
            .map(|d| json!({"question":d["path"],"targets":d["adoption"]}))
            .take(32)
            .collect::<Vec<_>>();
        let history = self.outcomes(w);
        let unavailable = history.is_err();
        let mut docs = history.unwrap_or_default();
        let expected = if chat.window.planned {
            outputs(&chat.plan)
        } else {
            BTreeSet::new()
        };
        let unknown = unavailable || expected.is_empty();
        let missing = expected
            .iter()
            .copied()
            .filter(|p| docs.get(*p).is_none_or(|r| r["effect"] != "saved"))
            .collect::<Vec<_>>();
        let unfinished = chat
            .plan
            .iter()
            .filter(|s| chat.window.planned && s["status"] != "completed")
            .count();
        let mut related = expected
            .iter()
            .copied()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        related.extend(
            docs.iter()
                .filter(|(_, r)| r["this_turn"] == true)
                .map(|(p, _)| p.clone()),
        );
        // Follow recorded inputs, never an affected-file suggestion or prose.
        let mut dependencies = BTreeSet::new();
        for path in &related {
            if docs.contains_key(path)
                && let Ok(d) = crate::records::read(w, path)
            {
                dependencies
                    .extend(crate::traceability::recorded_paths(&d.metadata).map(str::to_owned));
            }
        }
        for (path, row) in &mut docs {
            row["relation"] = json!(if related.contains(path) {
                "target"
            } else if dependencies.contains(path) {
                "input"
            } else {
                "history"
            });
        }
        let relevant = |p: &str| related.contains(p) || dependencies.contains(p);
        let active = docs.keys().filter(|p| relevant(p)).count();
        let saves = docs.values().filter(|r| r["effect"] == "saved").count();
        let review = docs
            .iter()
            .filter(|(p, d)| {
                relevant(p)
                    && (d["latest_submission"] == "not_applied"
                        || d["review_at_submission"] != true
                        || d["proof"]["state"] != "current"
                        || d["readiness"] != "ready"
                        || d["proof"]["unknown_count"] != 0)
            })
            .count();
        let mut states = BTreeMap::<String, usize>::new();
        let mut historical = BTreeMap::<String, usize>::new();
        for row in decisions {
            let path = row["path"].as_str().unwrap_or_default();
            let prior = chat.window.previous.contains(path)
                && !dependencies.contains(path)
                && !row["adoption"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|a| a["path"].as_str().is_some_and(relevant));
            let target = if prior { &mut historical } else { &mut states };
            *target
                .entry(row["state"].as_str().unwrap_or("unavailable").into())
                .or_default() += 1;
        }
        let open = states
            .iter()
            .filter(|(s, _)| !matches!(s.as_str(), "withdrawn" | "published" | "reflected"))
            .map(|(_, n)| n)
            .sum::<usize>();
        let pending = self.interaction().is_some() || !self.pending.is_empty();
        let state = if unavailable {
            "unavailable"
        } else if open + review + unfinished + missing.len() > 0 || pending {
            "gaps"
        } else if active == 0 {
            "no_document_receipts"
        } else {
            "receipts_only"
        };
        let mut rows = docs.iter().collect::<Vec<_>>();
        rows.sort_by_key(|(p, _)| (!related.contains(p.as_str()), !relevant(p)));
        let shown = rows.into_iter().take(32).collect::<BTreeMap<_, _>>();
        Some(
            json!({"user_instruction_count":chat.instructions.len(),"check":state,"acceptance":"not_assessed","pending_operation":pending,"unfinished_steps":unfinished,
        "output_inventory":if expected.is_empty() {"not_enumerated"} else {"declared_paths"},
        "prior_questions":historical,"new_save_count":saves,"related_document_count":active,
        "missing_output_count":if unknown {Value::Null}else{json!(missing.len())},
        "missing_outputs":if unknown {Value::Null}else{json!(missing.into_iter().take(32).collect::<Vec<_>>())},
        "documents_to_check":review,"document_count":docs.len(),"documents":shown,"decision_adoption":adoption,"questions":states,"open_or_unverified":open}),
        )
    }

    pub fn handoff_summary(&self, w: &Workspace) -> Option<String> {
        let v = self.handoff(w)?;
        Some(format!(
            "Handoff · {} · {} current saves · {} to check · {} open or unverified questions · {} unfinished steps · acceptance not assessed",
            v["check"].as_str()?,
            v["new_save_count"],
            v["documents_to_check"],
            v["open_or_unverified"],
            v["unfinished_steps"]
        ))
    }
}
