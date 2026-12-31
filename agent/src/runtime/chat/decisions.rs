//! A request-local view. History describes prior calls, never current authority.
use super::*;
use crate::{provider::replay, records};
use std::collections::BTreeSet;

impl Session {
    // Only presentation may degrade. Mutation and publication use strict
    // Records and never consume these fallback rows.
    pub(in crate::runtime) fn chat_display_receipts(
        &self,
        w: &Workspace,
    ) -> Vec<ClarificationReceipt> {
        self.clarification_receipts(w).unwrap_or_else(|_| {
            self.questions
                .iter()
                .map(|q| ClarificationReceipt::Unavailable {
                    question: q.path.clone(),
                })
                .collect()
        })
    }
}

impl State {
    pub(in crate::runtime) fn decision_context(
        &self,
        session: &Session,
        w: &Workspace,
        wire: &mut [Value],
    ) -> Result<String> {
        let receipts = session.chat_display_receipts(w);
        let mut rows = Vec::new();
        for q in &session.questions {
            let receipt = receipts.iter().find(|r| match r {
                ClarificationReceipt::Unavailable { question }
                | ClarificationReceipt::Published { question, .. }
                | ClarificationReceipt::Held { question, .. }
                | ClarificationReceipt::Unpublished { question }
                | ClarificationReceipt::Unresolved { question }
                | ClarificationReceipt::StaleOrChanged { question, .. } => question == &q.path,
            });
            let row = self
                .decision_row(session, w, q, receipt)
                .unwrap_or_else(|| json!({"path":q.path,"state":"stale_or_changed"}));
            rows.push(row);
        }
        // A missing row (including on a fork) grants no history visibility.
        Self::project_answers(wire, &mut rows);
        if rows.is_empty() {
            return Ok(String::new());
        }
        Ok(format!(
            "\nCurrent session decisions (data)\n{}\n",
            serde_json::to_string(&rows)?
        ))
    }

    fn decision_row(
        &self,
        s: &Session,
        w: &Workspace,
        q: &Question,
        receipt: Option<&ClarificationReceipt>,
    ) -> Option<Value> {
        if let Some(r @ ClarificationReceipt::Unavailable { .. }) = receipt {
            return Some(json!(r));
        }
        let d = records::read(w, &q.path).ok()?;
        if d.metadata["session_id"] != s.id || d.kind != "question" {
            return None;
        }
        if let Some(ClarificationReceipt::Published {
            resolution,
            adoption,
            question_sha256,
            answer_sha256,
            ..
        }) = receipt
        {
            let state = if adoption.iter().any(|a| a["state"] != "reflected") {
                "published_pending_adoption"
            } else if adoption.is_empty() {
                "published"
            } else {
                "reflected"
            };
            let targets = adoption
                .iter()
                .map(|a| json!({"path":a["path"],"state":a["state"]}))
                .collect::<Vec<_>>();
            return Some(json!({
                "path":q.path,"state":state,"resolution":resolution,
                "confirmed":clarification::answer(w,&d).ok()?,
                "question_sha256":question_sha256,"answer_sha256":answer_sha256,
                "partial_of":d.metadata["partial_of"]["path"],"adoption":targets
            }));
        }
        if clarification::withdrawn(&d) {
            return Some(json!({"path":q.path,"state":"withdrawn"}));
        }
        if matches!(receipt, Some(ClarificationReceipt::StaleOrChanged { .. }))
            || d.metadata["workflow_status"] != "open"
            || !q.is_pending()
        {
            return None;
        }
        let mut row =
            json!({"path":q.path,"scope":d.title,"affected":d.metadata["affected_paths"]});
        let Some((key, capture)) = s.private_answer(&d) else {
            if self.answers.values().any(|v| v["path"] == q.path) {
                return None;
            }
            row["state"] = json!(match self.declined.get(&q.path) {
                Some(sha) if *sha == d.hash => "declined",
                Some(_) => return None,
                None => "awaiting_answer",
            });
            return Some(row);
        };
        row["question_ref"] = json!(capture["question_ref"].as_str()?);
        row["affected"] = capture["affected"].clone();
        if let Some(ClarificationReceipt::Held { title, .. }) = receipt {
            row["state"] = json!("held");
            row["scope"] = json!(title);
            if s.held_remainder(&q.path).is_some() {
                row["confirmed_sibling"] = json!(s.verified_sibling(w, &d, |_, _| true)?.path);
            }
        } else if matches!(receipt, Some(ClarificationReceipt::Unresolved { .. }))
            && s.has_held_capture(&d)
        {
            // A different reply was published. This one was left unassessed.
            row["state"] = json!("held");
        } else if capture["kind"] == "deferred" {
            if !s.unanswered(&d) {
                return None;
            }
            row["state"] = json!("deferred");
        } else {
            if !matches!(receipt, Some(ClarificationReceipt::Unpublished { .. })) {
                return None;
            }
            row["state"] = json!("captured_unpublished");
            row["answer_ref"] = json!(key);
            row["kind"] = capture["kind"].clone();
            row["answer"] = capture["answer"].clone();
            if capture["replaces"].is_string() {
                row["supersedes_prior_answer"] = json!(true);
            }
        }
        Some(row)
    }

    // Keep each current answer once. A correction or fork must not replay
    // another capture as live input. Never rewrite the stored tool receipt.
    fn project_answers(wire: &mut [Value], rows: &mut [Value]) {
        let mut eligible: BTreeMap<_, _> = rows
            .iter_mut()
            .filter_map(|row| Some((row["answer_ref"].as_str()?.to_owned(), row.as_object_mut()?)))
            .collect();
        let mut inputs = BTreeSet::new();
        for item in wire {
            for call in replay::calls(item) {
                if let Ok(id) = replay::call_id(call) {
                    inputs.remove(id);
                    if call.get("function").unwrap_or(call)["name"] == "ask_clarification" {
                        inputs.insert(id.to_owned());
                    }
                }
            }
            let Ok(Some(id)) = replay::result_id(item) else {
                continue;
            };
            if !inputs.remove(id) {
                continue;
            }
            let field = if item["type"] == "function_call_output" {
                "output"
            } else if item["role"] == "tool" {
                "content"
            } else {
                continue;
            };
            let Some(raw) = item[field].as_str() else {
                continue;
            };
            let Ok(mut result) = serde_json::from_str::<Value>(raw) else {
                continue;
            };
            if result["status"] != "answered" {
                continue;
            }
            let Some(answers) = result["answers"].as_object_mut() else {
                continue;
            };
            let mut changed = false;
            for reply in answers.values_mut() {
                let Some(key) = reply["answer_ref"].as_str() else {
                    continue;
                };
                if let Some(row) = eligible.get_mut(key)
                    && row.get("answer") == Some(&reply["answer"])
                    && row.get("question_ref") == Some(&reply["question_ref"])
                {
                    // Only the first matching receipt replaces the snapshot copy.
                    row.remove("answer");
                    continue;
                }
                *reply = json!({"status":"no_current_capture"});
                changed = true;
            }
            if changed {
                item[field] = json!(result.to_string());
            }
        }
    }
}
