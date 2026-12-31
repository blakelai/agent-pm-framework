//! A request-local view. History describes prior calls, never current authority.
use super::*;
use crate::{provider::replay, records};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
enum Exchange {
    Input,
    Proposal,
}

impl Exchange {
    fn record(item: &mut Value, pending: &mut BTreeMap<String, Self>) {
        // Retain protocol pairing and actual outcome. A proposal can
        // quote a reply anywhere, even inside its title or conclusion.
        let calls = if item["type"] == "function_call" {
            std::slice::from_mut(&mut *item)
        } else {
            item.get_mut("tool_calls")
                .and_then(Value::as_array_mut)
                .map(Vec::as_mut_slice)
                .unwrap_or_default()
        };
        for call in calls {
            let Ok(id) = replay::call_id(call).map(str::to_owned) else {
                continue;
            };
            pending.remove(&id);
            let function = if call["type"] == "function_call" {
                call
            } else {
                &mut call["function"]
            };
            let kind = match function["name"].as_str() {
                Some("ask_clarification") => Self::Input,
                Some("propose_decision") => {
                    function["arguments"] = Value::String(json!({"historical_proposal":"Private arguments omitted. See the recorded outcome and current decisions."}).to_string());
                    Self::Proposal
                }
                _ => continue,
            };
            pending.insert(id, kind);
        }
    }
}

impl Session {
    // A checkpoint outlives the current authority. Extract references only
    // from a view with no private captures. Hash the unchanged original.
    pub(crate) fn checkpoint_view<'a>(
        &self,
        history: &'a [Value],
    ) -> std::borrow::Cow<'a, [Value]> {
        if !self.is_chat() {
            return std::borrow::Cow::Borrowed(history);
        }
        let mut view = history.to_vec();
        State::project_answers(&mut view, &mut []);
        std::borrow::Cow::Owned(view)
    }
}

impl State {
    pub(in crate::runtime) fn decision_context(
        &self,
        session: &Session,
        w: &Workspace,
        wire: &mut [Value],
    ) -> Result<String> {
        let receipts = session.display_receipts(w)?;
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
        let questions: BTreeSet<_> = rows
            .iter()
            .filter_map(|r| r["question_ref"].as_str().map(str::to_owned))
            .collect();
        let mut eligible: BTreeMap<_, _> = rows
            .iter_mut()
            .filter_map(|row| Some((row["answer_ref"].as_str()?.to_owned(), row.as_object_mut()?)))
            .collect();
        let mut pending = BTreeMap::new();
        for item in wire {
            Exchange::record(item, &mut pending);
            let Ok(Some(id)) = replay::result_id(item) else {
                continue;
            };
            let Some(kind) = pending.remove(id) else {
                continue;
            };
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
            if matches!(kind, Exchange::Proposal) {
                if let Some(fields) = result.as_object_mut() {
                    fields.remove("answer_refs");
                    // The verified snapshot supplies currently usable open
                    // scopes. Preserve publication identity and outcome.
                    if let Some(open) = fields.remove("unresolved_questions") {
                        fields.insert(
                            "historical_open_count".into(),
                            json!(open.as_array().map(Vec::len)),
                        );
                    }
                    item[field] = json!(result.to_string());
                }
                continue;
            }
            if result["status"] != "answered" {
                continue;
            }
            let Some(answers) = result["answers"].as_object_mut() else {
                continue;
            };
            let mut changed = false;
            for reply in answers.values_mut() {
                if reply["status"] == "denied"
                    || (reply["status"] == "deferred"
                        && reply["question_ref"]
                            .as_str()
                            .is_some_and(|q| questions.contains(q)))
                {
                    continue;
                }
                if let Some(key) = reply["answer_ref"].as_str()
                    && let Some(row) = eligible.get_mut(key)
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
