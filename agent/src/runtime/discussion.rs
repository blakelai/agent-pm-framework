//! A joint scope can precede both records. Derive it from this session's
//! verified decisions, never from an author's proposed paths or wording.
use super::{ClarificationReceipt, Runtime, Session};
use crate::records;
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct FirstDiscussion {
    pub target: String,
    pub brd: String,
    pub plan: String,
    pub held: BTreeMap<String, String>,
    pub published: BTreeMap<String, String>,
}

impl Runtime {
    pub(super) fn first_discussions(&self, s: &Session) -> Result<Vec<FirstDiscussion>> {
        let w = &self.workspace;
        if !self.preview_prd_drafts || !w.delivery_focused()? {
            return Ok(vec![]);
        }
        let mut pairs = BTreeMap::new();
        for receipt in s.clarification_receipts(w)? {
            let (path, digest, held) = match receipt {
                ClarificationReceipt::Held {
                    question,
                    question_sha256,
                    disposition,
                    ..
                } if disposition == "Deferred"
                    && s.phase.confirmed_deferred(&question, &question_sha256)
                    && s.questions
                        .iter()
                        .any(|q| q.path == question && q.is_pending()) =>
                {
                    (question, question_sha256, true)
                }
                ClarificationReceipt::Published {
                    question,
                    question_sha256,
                    ..
                } => (question, question_sha256, false),
                _ => continue,
            };
            let q = records::read(w, &path)?;
            let m = &q.metadata;
            let Some(paths) = m["affected_paths"].as_array() else {
                continue;
            };
            if q.hash != digest
                || m["blocking_scope"] != "records"
                || m["affected_ids"] != serde_json::json!([])
                || paths.len() != 2
            {
                continue;
            }
            let lookup = |prefix: &str| {
                paths.iter().filter_map(Value::as_str).find(|p| {
                    p.starts_with(prefix)
                        && p.split_once('/')
                            .and_then(|(_, file)| file.strip_suffix(".md"))
                            .is_some_and(|id| records::identifier(id).is_ok())
                })
            };
            let (Some(brd), Some(plan)) = (
                lookup("04_Requirements/BRD-"),
                lookup("09_Operations/PLAN-"),
            ) else {
                continue;
            };
            let pair = pairs
                .entry((brd.to_owned(), plan.to_owned()))
                .or_insert_with(|| FirstDiscussion {
                    brd: brd.into(),
                    plan: plan.into(),
                    ..Default::default()
                });
            if held {
                pair.held.insert(path, digest);
            } else {
                pair.published.insert(path, digest);
            }
        }
        let mut eligible = vec![];
        for mut pair in pairs.into_values() {
            if pair.held.is_empty() || pair.published.is_empty() || w.path(&pair.plan)?.exists() {
                continue;
            }
            pair.target = pair.brd.clone();
            if w.path(&pair.brd)?.exists() {
                pair.target = pair.plan.clone();
                let brd = records::read(w, &pair.brd)?;
                // A copied pending_decisions row isn't a confirmed parent.
                if !self.store.saved_draft_results(&s.id)?.iter().any(|output| {
                    serde_json::from_str::<Value>(output).is_ok_and(|v| {
                        v["status"] == "draft_saved"
                            && v["sha256"] == brd.hash
                            && v["applied_preview"]["path"] == pair.brd
                            && v["applied_preview"]["confirmed_at"].is_string()
                    })
                }) {
                    continue;
                }
            }
            eligible.push(pair);
        }
        Ok(eligible)
    }
}
