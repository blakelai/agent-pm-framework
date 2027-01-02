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
                let records = records::Records::for_edit(&self.rt.workspace)?;
                let mut q = q.clone();
                let premise = if q.get("premise").is_some() {
                    ensure!(
                        q["premise"] == "allocation_capacity"
                            && !affected.is_empty()
                            && affected
                                .iter()
                                .all(|p| p.as_str().is_some_and(|path| matches!(
                                    records.draft_target(path),
                                    Ok(("plan" | "delivery_plan", _))
                                ))),
                        "Specify exact plan targets for the allocation premise"
                    );
                    let grant = crate::grounding::AllocationPremise::current(&self.rt.workspace)?;
                    q["question"] = json!(format!(
                        "{} [Nominal capacity inputs only. No assignment or delivery commitment. See the Question for exact inputs.]",
                        tools::string(&q, "question")?
                    ));
                    q["input_details"] = json!(grant.description);
                    Some(grant)
                } else {
                    None
                };
                let args = json!({"question":q["question"],"blocking_scope":"records","affected_paths":affected,"decision_impact":"decision"});
                let mut m =
                    clarification::ask_metadata(&self.rt.workspace, &args, &id, &self.s.id)?;
                if let Some(grant) = &premise {
                    m["allocation_request"] = grant.request();
                }
                let mut body = format!(
                    "# {}\n\n{}",
                    tools::string(&q, "header")?,
                    tools::string(&q, "question")?
                );
                if let Some(grant) = premise {
                    body.push_str(&format!("\n\n{}", grant.description));
                }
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
                    &records,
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
                let pins = affected
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|p| *p != path)
                    .map(|p| {
                        Ok((
                            p.to_owned(),
                            self.rt
                                .workspace
                                .path(p)?
                                .try_exists()?
                                .then(|| self.rt.workspace.read(p).map(|s| hash(s.as_bytes())))
                                .transpose()?,
                        ))
                    })
                    .collect::<Result<BTreeMap<_, _>>>()?;
                items.push(json!({"id":key,"pins":pins,"target_hash":target_hash,"path":path,"document":doc,"sha":hash(doc.as_bytes()),"input":q}));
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
            let _ = self.events.send(Event::Notice(doc.into()));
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
        candidate.bind_open_captures(w, &self.rt.store)?;
        let mut open = BTreeMap::new();
        for item in a["unresolved"].as_array().unwrap() {
            let reference = tools::string(item, "question_ref")?;
            let mut matches = candidate
                .state()
                .answers
                .values()
                .filter(|v| v["question_ref"] == reference && v["superseded_by"].is_null());
            let capture = matches
                .next()
                .context("Use the current question_ref returned by ask_clarification")?;
            let path = tools::string(capture, "path")?.to_owned();
            let d = records::read(w, &path)?;
            ensure!(
                matches.next().is_none()
                    && d.hash == capture["sha"]
                    && d.metadata["workflow_status"] == "open"
                    && d.metadata["session_id"] == candidate.id
                    && open.insert(path, tools::string(item, "scope")?).is_none(),
                "Ambiguous, repeated or stale unresolved question"
            );
        }
        let mut refs = BTreeMap::new();
        let mut allocation_inputs = String::new();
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
            let mut captured = std::collections::BTreeSet::new();
            let targets = decision["affected"].as_array().unwrap();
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
                    answer["kind"] != "deferred"
                        && answer["superseded_by"].is_null()
                        && answer["sha"] == d.hash
                        && answer["question"] == d.metadata["title"]
                        && d.metadata["session_id"] == candidate.id
                        && candidate.current_reply(&d),
                    "Answer no longer current"
                );
                captured.extend(verified_targets(w, &answer)?);
                if decision["kind"] == "allocation_capacity" {
                    ensure!(
                        keys.len() == 1
                            && !open.contains_key(path)
                            && decision.get("expected_days").is_none(),
                        "Use one explicit, complete allocation answer. Keep other decisions separate."
                    );
                    let grant = crate::grounding::AllocationPremise::verify(w, &d.metadata)?;
                    allocation_inputs.push_str(&format!(
                        "{}\nTargets: {}\n",
                        grant.description, d.metadata["affected_paths"]
                    ));
                    if !self.authorized {
                        candidate.stage_allocation(
                            w,
                            path,
                            &format!("{scope} — {conclusion}"),
                            grant,
                        )?;
                    }
                    continue;
                }
                ensure!(
                    d.metadata.get("allocation_request").is_none(),
                    "Use kind allocation_capacity for an explicit premise or leave it open"
                );
                if decision["kind"] == "estimate" {
                    ensure!(
                        targets.len() == 1 && keys.len() == 1,
                        "Estimate requires one PBI and answer"
                    );
                    if !self.authorized {
                        candidate.stage_expected_only(
                            w,
                            path,
                            &answer,
                            decision,
                            open.get(path).copied(),
                        )?;
                    }
                    continue;
                }
                ensure!(
                    decision.get("expected_days").is_none(),
                    "Expected effort requires kind estimate"
                );
                if !self.authorized {
                    let text = format!("{scope} — {conclusion}");
                    if let Some(remainder) = open.get(path) {
                        candidate.stage_partial(w, path, &text, remainder)?;
                    } else {
                        ensure!(
                            candidate.stage_decision(w, path, &text)?,
                            "No current reply"
                        );
                    }
                }
            }
            ensure!(
                targets.len() == captured.len()
                    && targets
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<std::collections::BTreeSet<_>>()
                        .into_iter()
                        .eq(captured.iter().map(String::as_str)),
                "Affected paths must match exactly the union of the cited answers"
            );
            affected.extend(captured);
        }
        ensure!(
            !refs.is_empty() || !open.is_empty(),
            "Supply decisions or unresolved question references"
        );
        let (document, token, unresolved) = match candidate.decision_preview(w, &self.rt.store)? {
            grilling::DecisionPreview::Unresolved(pending) => {
                ensure!(
                    !self.authorized && refs.is_empty() && !pending.is_empty(),
                    "No current decision to publish"
                );
                let mut stamps = BTreeMap::new();
                for path in open.keys() {
                    let d = records::read(w, path)?;
                    if let Some((key, _)) = self.s.private_answer(&d)
                        && let Some(stamp) = self.s.capture_digest(key)
                        && self.s.held_remainder(path).is_none()
                    {
                        stamps.insert(path.clone(), stamp);
                    }
                }
                self.s.state().open_captures.extend(stamps);
                return Ok(Some(
                    json!({"status":"unresolved","published":false,"unresolved_questions":pending}),
                ));
            }
            grilling::DecisionPreview::Publish {
                text,
                token,
                unresolved,
            } => {
                ensure!(!refs.is_empty(), "Missing confirmation sources");
                (text, token, unresolved)
            }
        };
        let display = format!(
            "{allocation_inputs}Review this interpretation. Approve only the supported scope. Deny to revise.\nModel proposal\n{}\n\nCaptured answers\n{}\n\nExact publication\n{document}",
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

        let session = self.s.id.clone();
        let decisions = crate::claims::decisions(
            w,
            &session,
            &mut self.s.state().references,
            &file,
            1,
            u64::MAX,
            Some(&file),
        )
        .unwrap_or_default();
        Ok(Some(
            json!({"status":"published","decisions":decisions,"answer_refs":refs.keys().collect::<Vec<_>>(),"document":{"id":format!("CLARIFICATION-{token}"),"version":1,"path":file},"affected_documents":affected,"unresolved_questions":unresolved}),
        ))
    }
}

pub(super) fn verified_targets(
    w: &Workspace,
    answer: &Value,
) -> Result<std::collections::BTreeSet<String>> {
    let mut captured = std::collections::BTreeSet::new();
    for t in answer["affected"]
        .as_array()
        .context("Missing captured targets")?
    {
        let p = t.as_str().context("Invalid affected path")?;
        captured.insert(p.to_owned());
        // Older captures pinned only a single PBI. Never substitute
        // today's bytes for absent historical evidence.
        let pin = answer["pins"]
            .get(p)
            .or_else(|| {
                (answer["pins"].is_null()
                    && answer["affected"] == json!([p])
                    && answer["target_hash"].is_string()
                    && p.starts_with("05_Backlog/"))
                .then_some(&answer["target_hash"])
            })
            .with_context(|| {
                format!("Missing original target pin for {p}. Ask again before publication.")
            })?;
        let current = w
            .path(p)?
            .try_exists()?
            .then(|| w.read(p).map(|s| hash(s.as_bytes())))
            .transpose()?;
        ensure!(pin == &json!(current), "Affected target changed: {p}");
    }
    Ok(captured)
}

fn question_ref(session: &str, execution: &str, path: &str, sha: &str) -> Result<String> {
    Ok(format!(
        "Q-{}",
        hash(&serde_json::to_vec(&(session, execution, path, sha))?)
    ))
}

// A legacy local ID only indexes one call. Require a unique completed input
// with the original question, target list and matching answer or deferral.
fn original_execution<'a>(
    calls: &'a [crate::store::CallRecord],
    key: &str,
    record: &Value,
) -> Result<&'a str> {
    let mut found = None;
    for call in calls
        .iter()
        .filter(|c| c.name == "ask_clarification" && c.status == "completed")
    {
        let Some(raw) = call.result.as_deref() else {
            continue;
        };
        let result: Value = serde_json::from_str(raw)?;
        if result["status"] != "answered" {
            continue;
        }
        let args: Value = serde_json::from_str(&call.arguments)?;
        for q in args["questions"].as_array().into_iter().flatten() {
            let id = tools::string(q, "id")?;
            let reply = &result["answers"][id];
            if !record["question_id"].is_null() && record["question_id"] != id {
                continue;
            }
            let matches = if record["kind"] == "deferred" {
                record["question_id"] == id
                    && reply["status"] == "deferred"
                    && reply["question_ref"].is_null()
            } else {
                reply["answer_ref"] == key
                    && reply["answer"] == record["answer"]
                    && reply["kind"] == record["kind"]
            };
            if matches
                && q["question"] == record["question"]
                && q.get("affected").unwrap_or(&json!([])) == &record["affected"]
            {
                ensure!(
                    found.is_none(),
                    "Ambiguous original input. Renew clarification"
                );
                found = Some(call.call_id.as_str());
            }
        }
    }
    found.context("Cannot verify original input. Renew clarification")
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
    // Resolve identity before preview and again before dispatch. Build the
    // receipt without fallible reads after the publication has committed.
    fn bind_open_captures(&mut self, w: &Workspace, store: &Store) -> Result<()> {
        let members = self
            .publication_members(&records::Records::load(w)?)?
            .context("Missing publication scope")?;
        let mut calls = None;
        let answers = &mut self.chat.as_mut().context("Missing Chat")?.answers;
        for q in self
            .questions
            .iter()
            .filter(|q| q.is_pending() && members.contains(&q.path))
        {
            let d = records::read(w, &q.path)?;
            if d.metadata["workflow_status"] != "open" {
                continue;
            }
            let Some((key, record)) = answers
                .iter()
                .find(|(_, v)| v["path"] == q.path && v["superseded_by"].is_null())
            else {
                continue;
            };
            ensure!(
                d.hash == record["sha"]
                    && d.metadata["session_id"] == self.id
                    && d.title == record["question"],
                "Question changed. Renew clarification for {}",
                d.path
            );
            if !record["question_ref"].is_string() {
                let calls = match &calls {
                    Some(calls) => calls,
                    None => calls.insert(store.calls(&self.id)?),
                };
                let (mut original, mut entry) = (key, record);
                while let Some(previous) = entry["replaces"].as_str() {
                    let (k, v) = answers
                        .get_key_value(previous)
                        .context("Missing original capture")?;
                    ensure!(
                        v["superseded_by"] == *original
                            && v["path"] == d.path
                            && v["sha"] == d.hash,
                        "Invalid correction chain"
                    );
                    (original, entry) = (k, v);
                }
                let execution = original_execution(calls, original, entry)?;
                let reference = question_ref(&self.id, execution, &d.path, &d.hash)?;
                let key = key.clone();
                answers.get_mut(&key).context("Missing capture")?["question_ref"] =
                    json!(reference);
            }
        }
        Ok(())
    }

    pub(in crate::runtime) fn recorded_open(&self, d: &crate::workspace::Document) -> bool {
        self.private_answer(d).is_some_and(|(key, _)| {
            self.capture_digest(key).is_some_and(|stamp| {
                self.chat
                    .as_ref()
                    .and_then(|s| s.open_captures.get(&d.path))
                    == Some(&stamp)
            })
        })
    }
    pub(in crate::runtime) fn capture_digest(&self, key: &str) -> Option<String> {
        let record = self.chat.as_ref()?.answers.get(key)?;
        if !record["superseded_by"].is_null()
            || !record["answer"].is_string()
            || !record["question_ref"].is_string()
        {
            return None;
        }
        Some(hash(&serde_json::to_vec(&(&self.id, key, record)).ok()?))
    }
    pub(in crate::runtime) fn verify_unpublished_capture(
        &self,
        w: &Workspace,
        d: &crate::workspace::Document,
    ) -> Result<()> {
        let (_, capture) = self.private_answer(d).context("Answer changed")?;
        verified_targets(w, capture)?;
        Ok(())
    }
    pub(crate) fn private_answer(&self, d: &crate::workspace::Document) -> Option<(&str, &Value)> {
        if d.metadata["session_id"] != self.id {
            return None;
        }
        let mut captures = self
            .chat
            .as_ref()?
            .answers
            .iter()
            .filter(|(_, a)| a["path"] == d.path && a["superseded_by"].is_null());
        let (key, a) = captures.next()?;
        let reference = question_ref(&self.id, a["operation"].as_str()?, &d.path, &d.hash).ok()?;
        (captures.next().is_none()
            && a["sha"] == d.hash
            && a["question"] == d.title
            && a["question_ref"] == reference)
            .then_some((key.as_str(), a))
    }
    pub(crate) fn correct_capture(
        &mut self,
        w: &Workspace,
        d: &crate::workspace::Document,
        text: &str,
    ) -> Result<()> {
        let (key, record) = self.private_answer(d).context("Answer changed")?;
        let (key, mut replacement) = (key.to_owned(), record.clone());
        let new_key = format!("A-{}", uuid::Uuid::new_v4());
        replacement["answer"] = json!(text);
        replacement["kind"] = json!("text");
        replacement["selection"] = Value::Null;
        replacement["replaces"] = json!(key);
        self.state().answers.get_mut(&key).unwrap()["superseded_by"] = json!(new_key);
        self.state().answers.insert(new_key.clone(), replacement);
        self.remember_capture(w, d, &new_key)
    }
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
        next.verify_pending_methods(w)?;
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
                let d = records::read(w, &path)?;
                if d.metadata.get("allocation_request").is_some() {
                    crate::grounding::AllocationPremise::verify(w, &d.metadata)?;
                }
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
                self.state().answers.insert(
                    key.clone(),
                    json!({
                        "path":path,"kind":kind,"selection":selection,
                        "pins":item["pins"],"target_hash":item["target_hash"],"sha":item["sha"],
                        "question":question,"answer":answer,
                        "affected":item["input"].get("affected").cloned().unwrap_or(json!([]))
                    }),
                );
                json!({"answer":answer,"answer_ref":key,"scope":question,"kind":kind})
            }
        };
        if item["reply"]["status"] == "deferred" {
            self.state().answers.insert(format!("deferred-{}",uuid::Uuid::new_v4()),json!({
                "path":path,"kind":"deferred","pins":item["pins"],"target_hash":item["target_hash"],"sha":item["sha"],"question":item["input"]["question"],"affected":item["input"].get("affected").cloned().unwrap_or(json!([]))
            }));
        }
        self.clarification_round.retain(|p| p != &path);
        if items.iter().any(|i| i["reply"].is_null()) {
            self.state().waiting = Some(waiting);
            return store.save(&self.id, self);
        }
        let mut answers = json!({});
        for i in items.iter_mut() {
            // Bind the entire batch at completion, including any responses
            // captured before an upgrade under this same pending execution.
            if i["reply"]["status"] != "denied" {
                let path = tools::string(i, "path")?;
                let sha = tools::string(i, "sha")?;
                let reference = question_ref(&self.id, call.local_id(), path, sha)?;
                let capture = self
                    .state()
                    .answers
                    .values_mut()
                    .find(|v| v["path"] == path && v["sha"] == sha && v["superseded_by"].is_null())
                    .context("Missing pending capture")?;
                capture["question_ref"] = json!(reference);
                capture["question_id"] = i["id"].clone();
                capture["operation"] = json!(call.local_id());
                i["reply"]["question_ref"] = json!(reference);
            }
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
            if let Some(key) = i["reply"]["answer_ref"].as_str() {
                self.remember_capture(w, &doc, key)?;
            } else if i["reply"]["status"] == "denied" {
                self.state().declined.insert(path.to_owned(), doc.hash);
            }
        }
        self.state().waiting = None;
        self.pending.clear();
        self.status = Status::Ready;
        store.record_local(self, &call, &result)
    }
}
