use super::*;
use crate::records;

impl Execution<'_> {
    pub(super) fn ask(&mut self, a: &Value) -> Result<Option<Value>> {
        ensure!(
            self.s.pending.len() == 1,
            "Finish independent tools before requesting input"
        );
        let questions = a["questions"].as_array().unwrap();
        ensure!(!questions.is_empty(), "Missing questions");
        if self.s.state().waiting.is_none() {
            let mut ids = std::collections::HashSet::new();
            let mut items = vec![];
            for q in questions {
                let key = tools::string(q, "id")?;
                ensure!(ids.insert(key), "Duplicate question id");
                let id = format!("QUESTION-{}", uuid::Uuid::new_v4());
                let path = format!("07_Decisions/{id}.md");
                let mut affected = q["affected"].as_array().cloned().unwrap_or_default();
                // An unscoped conversation question concerns its own note alone.
                if affected.is_empty() {
                    affected.push(json!(path))
                }
                let args = json!({"question":q["question"],"blocking_scope":"records","affected_paths":affected,"decision_impact":"decision"});
                let m = clarification::ask_metadata(&self.rt.workspace, &args, &id, &self.s.id)?;
                let mut body = format!(
                    "# {}\n\n{}",
                    tools::string(q, "header")?,
                    tools::string(q, "question")?
                );
                for (i, opt) in q["options"].as_array().into_iter().flatten().enumerate() {
                    body.push_str(&format!(
                        "\n\n{}. {} — {}",
                        i + 1,
                        tools::string(opt, "label")?,
                        tools::string(opt, "description")?
                    ));
                }
                body.push_str("\n\nChoose an option, enter your own answer, defer or decline.");
                let doc = note(m, &body)?;
                crate::validation::check_planned_question_links(
                    &records::Records::for_edit(&self.rt.workspace)?,
                    &records::parse_document(&path, &doc)?,
                )?;
                let target_hash = match affected.as_slice() {
                    [target] => target
                        .as_str()
                        .and_then(|path| records::read(&self.rt.workspace, path).ok())
                        .filter(|d| d.kind == "pbi")
                        .map(|d| d.hash),
                    _ => None,
                };
                items.push(json!({"id":key,"target_hash":target_hash,"path":path,"document":doc,"sha":hash(doc.as_bytes()),"input":q}));
            }
            self.s.state().waiting = Some(json!({"operation":self.call.local_id(),"items":items}));
            self.rt.save(self.s)?;
        }
        let waiting = self.s.state().waiting.clone().unwrap();
        ensure!(
            waiting["operation"] == self.call.local_id(),
            "Input operation changed"
        );
        self.s.clarification_round.clear();
        for item in waiting["items"].as_array().unwrap() {
            let path = tools::string(item, "path")?;
            let file = self.rt.workspace.path(path)?;
            let doc = tools::string(item, "document")?;
            if !file.try_exists()? {
                crate::workspace::atomic_create(&file, doc.as_bytes())?;
            }
            ensure!(
                self.rt.workspace.read(path)? == doc,
                "Question changed: {path}"
            );
            self.s.clarification_round.push(path.into());
            if !self.s.questions.iter().any(|q| q.path == path) {
                self.s.questions.push(Question {
                    path: path.into(),
                    question: tools::string(&item["input"], "question")?.into(),
                    answer: None,
                    resolved: false,
                    withdrawn: false,
                });
            }
            let _ = self
                .events
                .send(Event::Notice(format!("{doc}\n/answer {path} TEXT")));
        }
        self.s.status = Status::WaitingClarification;
        Ok(None)
    }

    pub(super) fn publish(&mut self, a: &Value) -> Result<Option<Value>> {
        ensure!(
            self.s.pending.len() == 1,
            "Submit one consolidated proposal alone"
        );
        let w = &self.rt.workspace;
        let mut candidate = self.s.clone();
        if self.authorized {
            candidate.phase = candidate
                .state()
                .proposed
                .take()
                .context("Missing preview")?;
        }
        let mut refs = BTreeMap::new();
        let mut affected = std::collections::BTreeSet::new();
        for decision in a["decisions"].as_array().unwrap() {
            let scope = tools::string(decision, "scope")?;
            let conclusion = tools::string(decision, "conclusion")?;
            ensure!(
                ![scope, conclusion]
                    .iter()
                    .any(|v| v.contains("<!--") || v.chars().any(char::is_control)),
                "Supply plain single-line conclusions"
            );
            let keys = decision["answer_refs"].as_array().unwrap();
            ensure!(!keys.is_empty(), "Missing answer_refs");
            for key in keys {
                let key = key.as_str().unwrap();
                let answer = candidate
                    .state()
                    .answers
                    .get(key)
                    .context("Unknown answer reference")?
                    .clone();
                ensure!(
                    refs.insert(key, answer.clone()).is_none(),
                    "Duplicate answer reference"
                );
                let path = tools::string(&answer, "path")?;
                let d = records::read(w, path)?;
                ensure!(
                    answer["sha"] == d.hash
                        && answer["question"] == d.metadata["title"]
                        && d.metadata["session_id"] == candidate.id
                        && candidate.current_reply(&d),
                    "Answer no longer current"
                );
                let targets = decision["affected"].as_array().unwrap();
                ensure!(
                    decision["affected"] == answer["affected"],
                    "Affected paths must match the captured answer"
                );
                for t in targets {
                    affected.insert(t.as_str().unwrap());
                }
                if decision["kind"] == "estimate" {
                    ensure!(
                        targets.len() == 1 && keys.len() == 1,
                        "Estimate requires one PBI and answer"
                    );
                    candidate.stage_expected_only(w, path, &answer, decision)?;
                    continue;
                }
                ensure!(
                    decision.get("expected_days").is_none(),
                    "Expected effort requires kind estimate"
                );
                ensure!(
                    answer["question"] == scope,
                    "Use the exact answered question as scope. Ask separately for additional scope."
                );
                ensure!(
                    answer["answer"] == conclusion || answer["selection"] == conclusion,
                    "Use the captured answer verbatim or its selected description. Ask again for a different conclusion."
                );
                if !self.authorized {
                    let text = format!("{scope} — {}", tools::string(&answer, "answer")?);
                    if let Some(open) = a["unresolved"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|v| v["question_id"] == answer["question_id"])
                    {
                        candidate.stage_partial(w, path, &text, tools::string(open, "scope")?)?;
                    } else {
                        ensure!(
                            candidate.stage_decision(w, path, &text)?,
                            "No current reply"
                        );
                    }
                }
            }
        }
        ensure!(!refs.is_empty(), "Empty proposal");
        let (document, token) = candidate.decision_preview(w, &self.rt.store)?;
        let display = format!(
            "Model proposal\n{}\n\nCaptured answers\n{}\n\nExact publication\n{document}",
            serde_json::to_string_pretty(a)?,
            serde_json::to_string_pretty(&refs)?
        );
        let digest = hash(&serde_json::to_vec(&(&display, &token, self.call))?);
        if !self.authorized {
            self.s.state().proposed = Some(candidate.phase);
            self.s.state().confirmation = Some(digest);
            self.s.state().display = Some(display.clone());
            self.s.status = Status::WaitingApproval;
            let _ = self.events.send(Event::Notice(display));
            let _ = self.events.send(Event::Tool {
                call: self.call.clone(),
                state: ToolState::ApprovalRequired,
                result: None,
            });
            return Ok(None);
        }
        ensure!(
            self.s.state().confirmation.as_ref() == Some(&digest),
            "Proposal changed. Review again."
        );
        self.begin()?;
        let saved = candidate.publish_grilling(w, &self.rt.store, Some(&token), |_| Ok(()));
        *self.s = candidate;
        saved?;
        let file = format!("01_Sources/Assets/CLARIFICATION-{token}.md");

        Ok(Some(
            json!({"status":"published","document":{"id":format!("CLARIFICATION-{token}"),"version":1,"path":file},"affected_documents":affected,"unresolved_questions":a["unresolved"]}),
        ))
    }
}

fn pending_identity(item: &Value, id: &str) -> bool {
    item["path"] == id
        || (id.starts_with("QUESTION-") && item["path"] == format!("07_Decisions/{id}.md"))
}
fn choice_text(option: &Value) -> String {
    format!(
        "{} — {}",
        option["label"].as_str().unwrap_or_default(),
        option["description"].as_str().unwrap_or_default()
    )
}

impl Session {
    pub fn confirmation_text(&self) -> Option<&str> {
        self.chat.as_ref()?.display.as_deref()
    }
    pub fn answer_choices(&self, id: &str) -> Vec<String> {
        self.chat
            .as_ref()
            .and_then(|c| c.waiting.as_ref())
            .and_then(|w| w["items"].as_array())
            .and_then(|items| items.iter().find(|i| pending_identity(i, id)))
            .and_then(|item| item["input"]["options"].as_array())
            .into_iter()
            .flatten()
            .map(choice_text)
            .collect()
    }

    pub fn answer_chat(
        &mut self,
        w: &Workspace,
        store: &Store,
        id: &str,
        input: ChatAnswer<'_>,
    ) -> Result<()> {
        ensure!(
            self.is_chat()
                && self.status == Status::WaitingClarification
                && !matches!(input,ChatAnswer::Text(t) if t.trim().is_empty()),
            "No pending input or empty reply"
        );
        let mut next = self.clone();
        next.capture(w, store, id, input)?;
        *self = next;
        Ok(())
    }
    fn capture(
        &mut self,
        w: &Workspace,
        store: &Store,
        id: &str,
        input: ChatAnswer<'_>,
    ) -> Result<()> {
        let mut waiting = self.state().waiting.clone().context("No pending input")?;
        let call = self.pending.first().context("Missing input call")?.clone();
        ensure!(
            waiting["operation"] == call.local_id(),
            "Input call changed"
        );
        let items = waiting["items"].as_array_mut().unwrap();
        let item = items
            .iter_mut()
            .find(|i| pending_identity(i, id))
            .context("Unknown pending question")?;
        let path = tools::string(item, "path")?.to_string();
        ensure!(
            item["reply"].is_null()
                && (records::read(w, &path)?.hash == item["sha"]
                    || (matches!(input, ChatAnswer::Decline)
                        && clarification::withdrawn(&records::read(w, &path)?))),
            "Question changed or already answered"
        );
        item["reply"] = match input {
            ChatAnswer::Defer => json!({"status":"deferred"}),
            ChatAnswer::Decline => json!({"status":"denied"}),
            ChatAnswer::Text(_) | ChatAnswer::Selection(_) => {
                let (answer, selection, kind) = match input {
                    ChatAnswer::Text(text) => (text.to_owned(), Value::Null, "text"),
                    ChatAnswer::Selection(index) => {
                        let option = item["input"]["options"]
                            .get(index)
                            .context("Invalid question choice")?;
                        (
                            choice_text(option),
                            option["description"].clone(),
                            "selection",
                        )
                    }
                    _ => unreachable!(),
                };
                let key = format!("A-{}", uuid::Uuid::new_v4());
                let question = &item["input"]["question"];
                self.state().answers.insert(key.clone(),json!({
                    "path":path,"kind":kind,"selection":selection,
                    "target_hash":item["target_hash"],"sha":item["sha"],"question_id":item["id"],
                    "question":question,"answer":answer,
                    "affected":item["input"].get("affected").cloned().unwrap_or(json!([]))
                }));
                json!({"answer":answer,"answer_ref":key,"scope":question,"kind":kind})
            }
        };
        self.clarification_round.retain(|p| p != &path);
        if items.iter().any(|i| i["reply"].is_null()) {
            self.state().waiting = Some(waiting);
            return store.save(&self.id, self);
        }
        let mut answers = json!({});
        for i in items.iter() {
            answers[tools::string(i, "id")?] = i["reply"].clone();
        }
        let result=json!({"status":if items.iter().all(|i|i["reply"]["status"]=="denied"){"denied"}else{"answered"},"answers":answers}).to_string();
        crate::approval::append_pending_output(self, &call, &result);
        for i in items {
            let path = tools::string(i, "path")?;
            let doc = records::read(w, path)?;
            if i["reply"]["status"] == "denied" && clarification::withdrawn(&doc) {
                if let Some(q) = self.questions.iter_mut().find(|q| q.path == path) {
                    q.withdrawn = true
                }
                continue;
            }
            ensure!(doc.hash == i["sha"], "Question changed");
            if let Some(answer) = i["reply"]["answer"].as_str() {
                self.remember_reply(
                    w,
                    &doc,
                    crate::chat_images::message(
                        format!(
                            include_str!("../../../resources/prompts/task/reply.md"),
                            input = answer,
                            target = path,
                            descriptors = ""
                        ),
                        &[],
                    ),
                )?;
            }
        }
        self.state().waiting = None;
        self.pending.clear();
        self.status = Status::Ready;
        store.record_local(self, &call, &result)
    }
}
