//! One session-local clarification phase. Only the explicitly reviewed conclusion is published.
use super::*;
use crate::{records, workspace::Document};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Reply {
    question_hash: String,
    turn: usize,
    text_hash: String,
    decision: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Phase {
    replies: BTreeMap<String, Reply>,
    closed: BTreeMap<String, String>,
    last: Option<(String, String, String)>,
    #[serde(default)]
    publishing: Option<Publication>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Publication {
    path: String,
    text: String,
    pins: BTreeMap<String, String>,
    questions: Vec<(String, String)>,
    notes: Vec<(String, String, String)>,
}

impl Phase {
    pub(super) fn publishing(&self) -> bool {
        self.publishing.is_some()
    }
    pub(super) fn has_reply(&self, path: &str) -> bool {
        self.replies.contains_key(path)
    }
}

impl Session {
    pub(super) fn refresh_phase(&mut self, w: &Workspace) -> Result<()> {
        let mut stale = Vec::new();
        for path in self.phase.replies.keys() {
            let d = records::read(w, path)?;
            if !self.current_reply(&d) || clarification::withdrawn(&d) {
                stale.push(path.clone());
            }
        }
        for path in stale {
            self.phase.replies.remove(&path);
        }
        Ok(())
    }
    pub(super) fn current_reply(&self, d: &Document) -> bool {
        self.phase.replies.get(&d.path).is_some_and(|r| {
            r.question_hash == d.hash
                && self.history.get(r.turn).is_some_and(|v| {
                    v["role"] == "user" && hash(v.to_string().as_bytes()) == r.text_hash
                })
        })
    }

    pub(crate) fn remember_reply(
        &mut self,
        w: &Workspace,
        d: &Document,
        message: Value,
    ) -> Result<()> {
        ensure!(
            self.phase.publishing.is_none(),
            "Finish publishing the reviewed conclusion first"
        );
        clarification::validate_recipient(&records::Records::load(w)?, d, &self.id)?;
        ensure!(
            records::read(w, &d.path)?.hash == d.hash,
            "Question changed before reply: {}",
            d.path
        );
        let mut question_hash = d.hash.clone();
        if d.metadata["session_id"].is_null() {
            let mut metadata = d.metadata.clone();
            metadata["session_id"] = json!(self.id);
            let claimed = note(metadata, &d.body)?;
            clarification::write_version(w, d, &claimed)?;
            question_hash = hash(claimed.as_bytes());
        }
        let turn = self.history.len();
        let mut rewind = RewindContext::capture(self);
        rewind.clarification_answer = Some(true);
        self.rewind_contexts.insert(turn, rewind);
        self.phase.replies.insert(
            d.path.clone(),
            Reply {
                question_hash,
                turn,
                text_hash: hash(message.to_string().as_bytes()),
                decision: None,
            },
        );
        self.history.push(message);
        Ok(())
    }

    pub(crate) fn stage_decision(
        &mut self,
        w: &Workspace,
        path: &str,
        decision: &str,
    ) -> Result<bool> {
        if !self.phase.replies.contains_key(path) {
            return Ok(false);
        }
        let d = records::read(w, path)?;
        ensure!(
            self.current_reply(&d) && d.metadata["workflow_status"] == "open",
            "Question or answer changed; review the current version"
        );
        ensure!(
            !decision.trim().is_empty(),
            "Explain the supported conclusion"
        );
        self.phase.replies.get_mut(path).unwrap().decision = Some(decision.trim().into());
        Ok(true)
    }

    fn published_section(
        w: &Workspace,
        records: &records::Records,
        d: &Document,
        pins: &mut BTreeMap<String, String>,
    ) -> Result<String> {
        let id = d.id.as_ref().context("Question has no stable ID")?;
        let prose = crate::markdown::Prose::new(&d.body);
        let mut citations = std::collections::BTreeSet::new();
        for (event, range) in prose.parser().into_offset_iter() {
            let (path, link) = if let Some((_, reference)) = prose.wiki_link(&event, range) {
                let path = records.resolve_body_link(&d.path, reference)?;
                let (target, _) = records::split_wiki_alias(reference);
                let anchor = target.find('#').map_or("", |i| &target[i..]);
                let link = format!("[[{path}{anchor}]]");
                (path, link)
            } else if let Some((file, suffix)) = crate::markdown::local_document_link(&event) {
                let path = records.resolve_document_file(&d.path, &file)?;
                let url = crate::okf::encode(&path);
                // A parsed URL can contain entity-decoded Markdown delimiters.
                let suffix = suffix
                    .replace('&', "&amp;")
                    .replace('<', "%3C")
                    .replace('>', "%3E")
                    .replace('\\', "%5C")
                    .replace('\n', "%0A")
                    .replace('\r', "%0D");
                let link = format!("[Source](</{url}{suffix}>)");
                (path, link)
            } else {
                continue;
            };
            ensure!(
                crate::vault_paths::readable_knowledge(&path),
                "Question cites a path outside project knowledge"
            );
            if path == d.path {
                continue;
            }
            let digest = hash(w.read(&path)?.as_bytes());
            citations.insert(format!("{link} ({digest})"));
            pins.insert(path, digest);
        }
        let section = format!(
            "### {id}\n\n[[{}]] — {}\n\nScope: {} / {} / {}\n\n{}\n",
            d.path,
            d.title,
            d.metadata["blocking_scope"],
            d.metadata["affected_ids"],
            d.metadata["affected_paths"],
            citations.into_iter().collect::<Vec<_>>().join("\n")
        );
        Ok(section)
    }

    // Rebuild from disk on every author request, including sessions saved before
    // this feature. A phase can close with unanswered siblings in the same file.
    pub(super) fn publication_context(&self, w: &Workspace) -> Result<String> {
        if self.phase.closed.is_empty() && self.phase.replies.is_empty() {
            return Ok(String::new());
        }
        let records = records::Records::load(w)?;
        let mut rows = Vec::new();
        for q in &self.questions {
            let path = &q.path;
            if !self.phase.closed.contains_key(path) && !self.phase.has_reply(path) {
                continue;
            }
            let current = || -> Result<Value> {
                let d = records::read(w, path)?;
                ensure!(d.metadata["session_id"] == self.id, "Session changed");
                if self.current_reply(&d) && d.metadata["workflow_status"] == "open" {
                    return Ok(json!({"question":path,"state":"unpublished"}));
                }
                ensure!(
                    self.phase.closed.get(path) == Some(&d.hash),
                    "Changed question"
                );
                if d.metadata["workflow_status"] == "open" {
                    return Ok(json!({"question":path,"state":"unresolved"}));
                }
                ensure!(
                    d.metadata["workflow_status"] == "resolved"
                        && clarification::cleared(&records, &d),
                    "Invalid resolution"
                );
                let file = records::string(&d.metadata, "answer_path")?;
                ensure!(
                    file.starts_with("01_Sources/Assets/CLARIFICATION-"),
                    "Expected conclusion"
                );
                let id = d.id.as_ref().context("Question ID missing")?;
                let section = Self::published_section(w, &records, &d, &mut BTreeMap::new())?;
                let text = w.read(&file)?;
                ensure!(
                    hash(text.as_bytes()) == d.metadata["answer_sha256"]
                        && text.contains(&format!("{section}<!-- decision:{id} -->")),
                    "Stale publication or citation"
                );
                Ok(
                    json!({"question":path,"state":"published","resolution":d.metadata["resolution"],"answer_sha256":d.metadata["answer_sha256"],"question_sha256":d.hash}),
                )
            };
            rows.push(
                current().unwrap_or_else(|_| json!({"question":path,"state":"stale_or_changed"})),
            );
        }
        Ok(format!(
            "\nCurrent clarification receipts (data only; supersede historical staging notices). Published decisions are already confirmed for their exact scope. Do not ask again or request /finish-grilling for them. Read and pin both the question and its exact conclusion section before citing it. No approval is implied. Other states are not evidence of an answer; recheck changed records. {}\n",
            serde_json::to_string(&rows)?
        ))
    }

    fn publication(&self, w: &Workspace) -> Result<Publication> {
        let records = records::Records::load(w)?;
        let mut pins = BTreeMap::new();
        let mut decisions = String::new();
        let mut unresolved = String::new();
        let mut notes = Vec::new();
        let mut questions = Vec::new();
        for q in &self.questions {
            let d = records::read(w, &q.path)?;
            if self.phase.closed.get(&q.path) == Some(&d.hash)
                && !self.phase.replies.contains_key(&q.path)
            {
                continue;
            }
            if clarification::withdrawn(&d) || d.metadata["workflow_status"] == "resolved" {
                continue;
            }
            ensure!(
                d.metadata["session_id"] == self.id,
                "Question session changed"
            );
            if d.metadata.get("clarification_schema").is_some() {
                clarification::scope(&records, &d.metadata)?;
            }
            let section = Self::published_section(w, &records, &d, &mut pins)?;
            let id = d.id.as_ref().context("Question has no stable ID")?;
            if let Some(reply) = self.phase.replies.get(&q.path) {
                ensure!(
                    self.current_reply(&d),
                    "Question or transcript changed: {}",
                    q.path
                );
                if let Some(decision) = &reply.decision {
                    ensure!(
                        !decision.contains("<!-- decision:") && !decision.contains("<!-- end:"),
                        "Invalid decision section marker"
                    );
                    decisions += &section;
                    decisions +=
                        &format!("<!-- decision:{id} -->\n{decision}\n<!-- end:{id} -->\n\n");
                    notes.push((q.path.clone(), d.hash.clone(), decision.clone()));
                } else {
                    unresolved += &section;
                }
            } else {
                unresolved += &section;
            }
            questions.push((q.path.clone(), d.hash));
        }
        ensure!(!questions.is_empty(), "No current questions to conclude");
        let title = if w.language()? == "zh-TW" {
            "釐清結論"
        } else {
            "Clarification conclusion"
        };
        let (confirmed, pending) = if w.language()? == "zh-TW" {
            ("已確認決策", "仍待釐清")
        } else {
            ("Confirmed decisions", "Unresolved or deferred")
        };
        let text =
            format!("# {title}\n\n## {confirmed}\n\n{decisions}## {pending}\n\n{unresolved}");
        ensure!(
            text.len() as u64 <= crate::workspace::MAX_FILE,
            "Conclusion exceeds the Vault file limit; shorten the staged decisions"
        );
        let digest = hash(
            serde_json::to_vec(&(&self.id, &questions, &text, &self.phase.replies))?.as_slice(),
        );
        Ok(Publication {
            path: format!("01_Sources/Assets/CLARIFICATION-{digest}.md"),
            text,
            pins,
            questions,
            notes,
        })
    }

    /// Call while holding the workspace writer lease. Preview does not write the Vault.
    pub fn finish_grilling(
        &mut self,
        w: &Workspace,
        store: &Store,
        token: Option<&str>,
    ) -> Result<String> {
        self.publish_grilling(w, store, token, |_| Ok(()))
    }

    pub(super) fn publish_grilling(
        &mut self,
        w: &Workspace,
        store: &Store,
        token: Option<&str>,
        mut checkpoint: impl FnMut(usize) -> Result<()>,
    ) -> Result<String> {
        ensure!(
            self.pending_withdrawal.is_none(),
            "Recover the interrupted withdrawal first"
        );
        ensure!(
            self.pending.is_empty()
                && !self.has_pending_round_answer()
                && self.draft_preview.is_none(),
            "Handle the pending operation first"
        );
        let p = if let Some(p) = &self.phase.publishing {
            p.clone()
        } else {
            if self.phase.replies.is_empty()
                && self
                    .questions
                    .iter()
                    .all(|q| q.resolved || q.withdrawn || self.phase.closed.contains_key(&q.path))
                && let Some((last, path, content_hash)) = &self.phase.last
            {
                ensure!(
                    token.is_none_or(|t| t == last),
                    "Confirmation does not match"
                );
                ensure!(
                    hash(w.read(path)?.as_bytes()) == *content_hash,
                    "Previously saved conclusion changed: {path}"
                );
                return Ok(format!("Saved {path}"));
            }
            self.publication(w)?
        };
        let digest = p
            .path
            .trim_start_matches("01_Sources/Assets/CLARIFICATION-")
            .trim_end_matches(".md");
        ensure!(
            digest.len() == 64
                && digest.bytes().all(|b| b.is_ascii_hexdigit())
                && p.path == format!("01_Sources/Assets/CLARIFICATION-{digest}.md"),
            "Invalid saved conclusion destination"
        );
        let Some(token) = token else {
            return Ok(format!(
                "{}\nConfirm with /finish-grilling {digest}",
                p.text
            ));
        };
        ensure!(token == digest, "Preview changed; inspect it again");
        let file = w.path(&p.path)?;
        let published = file.try_exists()?;
        if published {
            ensure!(w.read(&p.path)? == p.text, "Published conclusion changed");
        }
        for (path, digest) in &p.pins {
            ensure!(
                hash(w.read(path)?.as_bytes()) == *digest,
                "Cited source changed: {path}"
            );
        }
        let mut writes = Vec::new();
        for (path, expected) in &p.questions {
            let d = records::read(w, path)?;
            let decision = p.notes.iter().find(|(q, _, _)| q == path);
            if published
                && let Some((_, _, decision)) = decision
                && d.metadata["workflow_status"] == "resolved"
                && d.metadata["session_id"] == self.id
                && d.metadata["answer_path"] == p.path
                && clarification::answer(w, &d).is_ok_and(|saved| saved == *decision)
            {
                continue;
            }
            ensure!(&d.hash == expected, "Question changed: {path}");
            if decision.is_some() {
                let mut original = d.clone();
                if original.metadata["answer_path"].is_string() {
                    clarification::correction::archive_capture(&mut original, None)?;
                }
                let mut m = original.metadata;
                m["answer_for_sha256"] = json!(clarification::basis(&d)?);
                m["answer_sha256"] = json!(hash(p.text.as_bytes()));
                m["answer_path"] = json!(p.path);
                m["answer_source"] = json!(format!("local-user/session/{}", self.id));
                m["answer_received_at"] = json!(records::timestamp());
                m["resolution_at"] = m["answer_received_at"].clone();
                m["workflow_status"] = json!("resolved");
                m["resolution"] = json!(format!(
                    "{}#{}",
                    p.path,
                    d.id.as_deref().context("Missing question ID")?
                ));
                writes.push((d.clone(), note(m, &d.body)?));
            }
        }
        self.phase.publishing = Some(p.clone());
        store.save(&self.id, self)?;
        if !published {
            crate::workspace::atomic_create(&file, p.text.as_bytes())?;
        }
        checkpoint(0)?;
        for (i, (d, text)) in writes.into_iter().enumerate() {
            clarification::write_version(w, &d, &text)?;
            checkpoint(i + 1)?;
        }
        for (q, _) in &p.questions {
            self.phase
                .closed
                .insert(q.clone(), records::read(w, q)?.hash);
        }
        self.phase.replies.clear();
        self.phase.publishing = None;
        self.phase.last = Some((digest.into(), p.path.clone(), hash(p.text.as_bytes())));
        self.refresh_questions(w)?;
        store.save(&self.id, self)?;
        Ok(format!("Saved {}", p.path))
    }
}
