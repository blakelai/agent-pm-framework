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

impl State {
    /// Names persist across plan rewrites. No checklist operation can
    /// authorize dropping scope or mark a document as saved.
    pub(in crate::runtime) fn replace_plan(&mut self, steps: &[Value]) -> Result<()> {
        self.render(steps)?;
        let mut declared = self.declared_outputs.clone();
        declared.extend(outputs(steps).into_iter().map(str::to_owned));
        ensure!(
            declared.len() <= 512 && serde_json::to_vec(&declared)?.len() <= 65536,
            "Keep distinct session output paths within 512 entries and 64 KiB. Reorganize steps without adding new paths."
        );
        self.declared_outputs = declared;
        self.plan = steps.to_vec();
        Ok(())
    }
}

impl Session {
    fn outcomes(&self, w: &Workspace) -> Result<BTreeMap<String, Value>> {
        let mut rows = BTreeMap::<String, Value>::new();
        let ids = self
            .tool_executions
            .values()
            .flat_map(|calls| calls.values().map(String::as_str))
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(rows);
        }
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        for call in store.draft_calls(&self.id, &ids)? {
            if let Some(save) = draft_history::DraftSave::completed(&call)? {
                let result = &save.result;
                let path = tools::string(&result["document"], "path")?;
                rows.insert(path.into(),json!({"id":result["document"]["id"],"version":result["document"]["version"],"sha256":tools::string(result,"sha256")?,"readiness_at_save":result["readiness"],"latest_submission":"saved"}));
                continue;
            }
            let args: Value = serde_json::from_str(&call.arguments)?;
            let result: Value = serde_json::from_str(call.result.as_deref().unwrap_or("null"))?;
            let Some(target) = args["target"].as_str().or(args["path"].as_str()) else {
                continue;
            };
            // An ID revision identifies its physical predecessor through
            // the operation's own base pin. Do not look up a historic ID
            // in today's catalog or attribute a mismatched base to it.
            let Some(chat) = &self.chat else { continue };
            let path = if let Some(pin) = chat.pins.get(target) {
                &pin.path
            } else if target.contains('/') || target.ends_with(".md") {
                target
            } else {
                let Some(base) = args["base_ref"].as_str().and_then(|key| chat.pins.get(key))
                else {
                    continue;
                };
                if rows.get(&base.path).is_none_or(|row| row["id"] != target) {
                    continue;
                }
                &base.path
            };
            if let Some(row) = rows.get_mut(path) {
                row["latest_submission"] = json!(if result["status"] == "unchanged" {
                    "unchanged"
                } else {
                    "not_applied"
                });
            }
        }
        for (path, row) in &mut rows {
            row["proof"] = crate::claims::handoff(w, path, tools::string(row, "sha256")?);
        }
        Ok(rows)
    }

    /// No user text, captures, model replies or proposed changes enter this
    /// receipt. A missing path means no matching save in this session.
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
        let docs = history.unwrap_or_default();
        let current = outputs(&chat.plan);
        let expected = &chat.declared_outputs;
        let unknown = unavailable || expected.is_empty();
        let missing = expected
            .iter()
            .filter(|p| !docs.contains_key(*p))
            .collect::<Vec<_>>();
        let omitted = missing
            .iter()
            .copied()
            .filter(|p| !current.contains(p.as_str()))
            .collect::<Vec<_>>();
        let unfinished = chat
            .plan
            .iter()
            .filter(|s| s["status"] != "completed")
            .count();
        let review = docs
            .values()
            .filter(|d| {
                d["latest_submission"] == "not_applied"
                    || d["proof"]["state"] != "current"
                    || d["readiness_at_save"] != "ready"
                    || d["proof"]["unknown_count"] != 0
            })
            .count();
        let mut states = BTreeMap::<String, usize>::new();
        for row in decisions {
            *states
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
        } else if docs.is_empty() {
            "no_document_receipts"
        } else {
            "receipts_only"
        };
        let mut rows = docs.iter().collect::<Vec<_>>();
        rows.sort_by_key(|(p, _)| !expected.contains(p.as_str()));
        let shown = rows.into_iter().take(32).collect::<BTreeMap<_, _>>();
        Some(
            json!({"user_instruction_count":chat.instructions.len(),"check":state,"acceptance":"not_assessed","pending_operation":pending,"unfinished_steps":unfinished,
        "output_inventory":if expected.is_empty() {"not_enumerated"} else {"declared_paths"},
        "omitted_unverified":if unknown {Value::Null}else{json!(omitted.into_iter().take(32).collect::<Vec<_>>())},
        "missing_output_count":if unknown {Value::Null}else{json!(missing.len())},
        "missing_outputs":if unknown {Value::Null}else{json!(missing.into_iter().take(32).collect::<Vec<_>>())},
        "documents_to_check":review,"document_count":docs.len(),"documents":shown,"decision_adoption":adoption,"questions":states,"open_or_unverified":open}),
        )
    }

    pub fn handoff_summary(&self, w: &Workspace) -> Option<String> {
        let v = self.handoff(w)?;
        Some(format!(
            "Handoff · {} · {} saved documents · {} to check · {} open or unverified questions · {} unfinished steps · acceptance not assessed",
            v["check"].as_str()?,
            v["document_count"],
            v["documents_to_check"],
            v["open_or_unverified"],
            v["unfinished_steps"]
        ))
    }
}
