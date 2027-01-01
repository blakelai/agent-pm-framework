//! Observe effects, never infer the user's acceptance from the transcript.
//! A checklist names expected writes. Only the local ledger identifies saves.
use super::*;
use std::collections::BTreeSet;

impl Session {
    fn outcomes(&self, w: &Workspace) -> Result<BTreeMap<String, Value>> {
        let mut rows = BTreeMap::new();
        for (path, saves) in self.draft_history(w, 0, &[])? {
            let Some(last) = saves.last() else { continue };
            let result = &last.result;
            let sha = tools::string(result, "sha256")?;
            let proof = crate::claims::handoff(w, &path, sha);
            rows.insert(path,json!({"version":result["document"]["version"],"sha256":sha,"readiness_at_save":result["readiness"],"proof":proof}));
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
        let history = self.outcomes(w);
        let unavailable = history.is_err();
        let docs = history.unwrap_or_default();
        if !unavailable && docs.is_empty() && self.questions.is_empty() && chat.plan.is_empty() {
            return None;
        }
        let expected = chat
            .plan
            .iter()
            .flat_map(|s| s["outputs"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect::<BTreeSet<_>>();
        let missing = expected
            .iter()
            .filter(|p| !docs.contains_key(**p))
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
        "missing_outputs":if unavailable {Value::Null}else{json!(missing.into_iter().take(32).collect::<Vec<_>>())},
        "documents_to_check":review,"document_count":docs.len(),"documents":shown,"questions":states,"open_or_unverified":open}),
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
