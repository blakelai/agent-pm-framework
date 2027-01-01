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
        let mut rows = BTreeMap::new();
        for (path, saves) in self.draft_history(w, 0, &[])? {
            let Some(last) = saves.last() else { continue };
            let result = &last.result;
            let sha = tools::string(result, "sha256")?;
            let proof = crate::claims::handoff(w, &path, sha);
            rows.insert(path,json!({"id":result["document"]["id"],"version":result["document"]["version"],"sha256":sha,"readiness_at_save":result["readiness"],"proof":proof}));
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
        if !unavailable
            && docs.is_empty()
            && self.questions.is_empty()
            && chat.plan.is_empty()
            && chat.declared_outputs.is_empty()
        {
            return None;
        }
        let current = outputs(&chat.plan);
        let expected = &chat.declared_outputs;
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
                d["proof"]["state"] != "current"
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
        "omitted_unverified":if unavailable {Value::Null}else{json!(omitted.into_iter().take(32).collect::<Vec<_>>())},
        "missing_output_count":if unavailable {Value::Null}else{json!(missing.len())},
        "missing_outputs":if unavailable {Value::Null}else{json!(missing.into_iter().take(32).collect::<Vec<_>>())},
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
