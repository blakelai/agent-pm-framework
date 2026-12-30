//! A single operator selection, independent of retained Skills and conversation text.
use super::*;
use crate::{
    records::{self, Records},
    workspace,
};
use draft_history::DraftSave;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Action {
    Create,
    Revise,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Selection {
    action: Action,
    pub(super) question_id: String,
    question: String,
    question_sha256: String,
    question_version: Value,
    answer_path: String,
    answer_sha256: String,
    section: String,
    pub(super) target: String,
    pub(super) kind: String,
    target_id: String,
    version: Option<i64>,
    expected_hash: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftChoice {
    session: String,
    pub title: String,
    selection: Selection,
}

impl DraftChoice {
    /// For display only. Dispatch retains the original verified selection.
    pub fn command(&self) -> String {
        let p = &self.selection;
        format!(
            "/decision-draft {} {} {}",
            self.action(),
            p.question_id,
            p.target
        )
    }

    pub fn action(&self) -> &'static str {
        match self.selection.action {
            Action::Create => "create",
            Action::Revise => "revise",
        }
    }

    pub fn question_id(&self) -> &str {
        &self.selection.question_id
    }

    pub fn target(&self) -> &str {
        &self.selection.target
    }
}

#[derive(Default)]
pub struct DraftOptions {
    pub available: Vec<DraftChoice>,
    pub blocked: Vec<String>,
    pub adopted: Vec<String>,
}

impl Session {
    pub(super) fn next_revision(
        &self,
        w: &Workspace,
        start: usize,
        order: &[&str],
        allow_create: bool,
    ) -> Result<Option<Selection>> {
        let receipts = self.clarification_receipts(w)?;
        if order.is_empty() || !receipts.iter().any(ClarificationReceipt::has_pending_draft) {
            return Ok(None);
        }
        let records = Records::load(w)?;
        let mut best = None;
        let mut rank = order.len();
        // Session Question order, then canonical path order. A receipt on
        // another workflow or an unverified predecessor conveys no scope.
        for receipt in &receipts {
            let ClarificationReceipt::Published {
                question_id,
                question,
                ..
            } = receipt
            else {
                continue;
            };
            if self.question_excluded(question) {
                continue;
            }
            for (path, row) in receipt.draft_targets() {
                if row["state"] != "pending" {
                    continue;
                }
                if let Ok(choice) =
                    Selection::from_receipts(w, self, question_id, path, &records, &receipts)
                    && let Some(index) = order[..rank].iter().position(|kind| *kind == choice.kind)
                    && (allow_create || choice.action == Action::Revise)
                    && choice.workflow_revision(w, self, start)?
                {
                    best = Some(choice);
                    if index == 0 {
                        return Ok(best);
                    }
                    rank = index;
                }
            }
        }
        Ok(best)
    }

    fn require_draft_idle(&self) -> Result<()> {
        self.require_withdrawal_recovery()?;
        ensure!(
            self.pending.is_empty()
                && self.draft_preview.is_none()
                && !matches!(
                    self.status,
                    Status::Running
                        | Status::WaitingApproval
                        | Status::WaitingDraftReview
                        | Status::NeedsReconciliation
                ),
            "Finish or discard pending work before selecting a draft"
        );

        Ok(())
    }

    /// Read-only discovery. Use one set of receipts and records for every row.
    pub fn draft_options(&self, w: &Workspace) -> Result<DraftOptions> {
        self.require_draft_idle()?;
        let mut options = DraftOptions::default();
        let receipts = self.clarification_receipts(w)?;
        let records = Records::load(w)?;
        for receipt in &receipts {
            match receipt {
                ClarificationReceipt::StaleOrChanged {
                    question,
                    historical_publication: Some(_),
                    adoption,
                    ..
                } => {
                    options
                        .blocked
                        .push(format!(msg!(fmt recovery.reassess), question = question));
                    let id = question
                        .trim_start_matches("07_Decisions/")
                        .trim_end_matches(".md");
                    for row in adoption.iter().filter(|r| r["state"] == "reflected") {
                        if let Some(path) = row["path"].as_str() {
                            options.adopted.push(format!("{id} · {path}"));
                        }
                    }
                }
                ClarificationReceipt::StaleOrChanged { question, .. } => options
                    .blocked
                    .push(format!("Changed or unverified publication\n{question}")),
                ClarificationReceipt::Published { question_id, .. } => {
                    for (path, row) in receipt.draft_targets() {
                        if row["state"] == "reflected" {
                            options.adopted.push(format!("{question_id} · {path}"));
                            continue;
                        }
                        match Selection::from_receipts(
                            w,
                            self,
                            question_id,
                            path,
                            &records,
                            &receipts,
                        ) {
                            Ok(selection) => options.available.push(DraftChoice {
                                session: self.id.clone(),
                                title: records.by_id(question_id)?.title.clone(),
                                selection,
                            }),
                            Err(e) => options.blocked.push(format!("{e}\n{question_id}\n{path}")),
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(options)
    }
}

impl Runtime {
    pub fn decision_draft(
        &self,
        s: &mut Session,
        action: &str,
        id: &str,
        target: &str,
    ) -> Result<()> {
        self.prepare_decision(s)?;
        let selection = Selection::resolve(&self.workspace, s, id, target)?;
        let standalone = action == "revise-only";
        ensure!(
            matches!(
                (action, &selection.action),
                ("create", Action::Create) | ("revise" | "revise-only", Action::Revise)
            ),
            "Use create for an absent draft or revise for an existing draft"
        );
        self.begin_decision(s, selection, standalone)
    }

    fn prepare_decision(&self, s: &mut Session) -> Result<()> {
        ensure!(self.interactive_chat, "Draft previews are disabled");
        s.require_draft_idle()?;
        self.check_provider(s)?;
        self.refresh_questions(s)
    }

    pub(crate) fn select_decision(&self, s: &mut Session, choice: DraftChoice) -> Result<()> {
        ensure!(s.id == choice.session, "Resume the originating session");
        self.prepare_decision(s)?;
        choice
            .selection
            .verify_selection(&self.workspace, s)
            .context("Selection changed or unavailable. Reopen /decision-draft")?;
        self.begin_decision(s, choice.selection, false)
    }
}

impl Session {
    pub(crate) fn interrupted_decision_draft(&self) -> bool {
        self.status == Status::Running && self.selection().is_some() && !self.pending.is_empty()
    }

    pub(super) fn selection(&self) -> Option<&Selection> {
        self.operation.as_ref()?.selection.as_ref()
    }
}

impl Selection {
    fn resolve(w: &Workspace, s: &Session, id: &str, target: &str) -> Result<Self> {
        Self::from_receipts(
            w,
            s,
            id,
            target,
            &Records::load(w)?,
            &s.clarification_receipts(w)?,
        )
    }

    fn from_receipts(
        w: &Workspace,
        s: &Session,
        id: &str,
        target: &str,
        records: &Records,
        receipts: &[ClarificationReceipt],
    ) -> Result<Self> {
        ensure!(
            !s.goal.as_ref().is_some_and(Goal::is_active),
            "Finish or clear the active Goal before selecting a decision draft"
        );
        let q = records.by_id(id)?;
        for receipt in receipts {
            let ClarificationReceipt::Published {
                question,
                question_id,
                question_sha256,
                answer_path,
                answer_sha256,
                section,
                adoption,
                ..
            } = receipt
            else {
                continue;
            };
            if question_id != id || &q.path != question || &q.hash != question_sha256 {
                continue;
            }
            let anchor = &q.metadata["draft_context"][target];
            ensure!(
                q.metadata.get("draft_context").is_none() || anchor.is_object(),
                "Use --decision-draft list and restore the published draft at its original path"
            );
            let row = adoption
                .iter()
                .find(|r| r["path"] == target && r["state"] == "pending")
                .context("Select a pending affected target of this published decision")?;
            let exists = w.path(target)?.try_exists()?;
            ensure!(
                exists || anchor.is_null(),
                "Published draft is missing. Restore the verified draft"
            );
            let (kind, identity) = records.draft_target(target)?;
            let (action, version, expected_hash) = if exists {
                let d = records
                    .active
                    .iter()
                    .find(|d| d.path == target)
                    .context("Expected an active draft")?;
                ensure!(
                    crate::draft_lifecycle::editable(&d.metadata) && row["sha256"] == d.hash,
                    "Restore the verified editable draft or use the governed change procedure"
                );
                (
                    Action::Revise,
                    Some(records::positive_version(&d.metadata)?),
                    Some(d.hash.clone()),
                )
            } else {
                ensure!(
                    row["sha256"].is_null(),
                    "Expected an absent draft with a new unique ID"
                );
                (Action::Create, None, None)
            };
            let selection = Self {
                action,
                question_id: question_id.clone(),
                question: question.clone(),
                question_sha256: question_sha256.clone(),
                question_version: q.metadata["version"].clone(),
                answer_path: answer_path.clone(),
                answer_sha256: answer_sha256.clone(),
                section: section.clone(),
                target: target.into(),
                kind: kind.into(),
                target_id: identity.into(),
                version,
                expected_hash,
            };
            let at = s
                .phase
                .publication_boundary(&selection.answer_path, &selection.answer_sha256)
                .filter(|at| *at > 0 && *at <= s.history.len())
                .context("Missing or invalid publication boundary for this decision")?;
            selection.verify_tip(w, s, anchor, at)?;
            return Ok(selection);
        }
        bail!("No current published decision for this Question in the session")
    }

    // Start from the immutable publication even when disk matches it. Only
    // compare disk after consuming every confirmed successor in journal order.
    fn verify_tip(&self, w: &Workspace, s: &Session, anchor: &Value, at: usize) -> Result<()> {
        let cursor = if anchor.is_null() {
            // A first write starts from the operator's exact absence pin.
            // Reuse that selection after reopen, even if the file was deleted.
            let Some(create) = s
                .past_decision_drafts
                .iter()
                .map(|op| &op.selection)
                .chain(s.selection())
                .find(|prior| prior.action == Action::Create && self.same_decision(prior))
            else {
                // Legacy Questions can predate draft snapshots.
                return Ok(());
            };
            create.clone()
        } else {
            Self {
                version: Some(records::positive_version(anchor)?),
                expected_hash: Some(tools::string(anchor, "sha256")?.to_owned()),
                target_id: tools::string(anchor, "id")?.to_owned(),
                kind: tools::string(anchor, "kind")?.to_owned(),
                ..self.clone()
            }
        };
        let cursor = s.replay_publication(w, at, cursor)?;
        ensure!(
            self == &cursor,
            "Restore the published draft context or latest selected save before retrying"
        );
        Ok(())
    }

    pub(super) fn same_publication(&self, previous: &Self) -> bool {
        self.question_sha256 == previous.question_sha256
    }

    pub(super) fn advance(&mut self, w: &Workspace, s: &Session, save: &DraftSave) -> Result<()> {
        let (review, version) = self.confirmed_revision(w, s, save)?;
        self.action = Action::Revise;
        self.expected_hash = Some(review.candidate_sha256.clone());
        self.version = Some(version);
        Ok(())
    }

    pub(super) fn matches_draft(&self, meta: &Value) -> bool {
        meta["id"] == self.target_id && meta["type"] == self.kind && meta["doc_status"] == "draft"
    }

    fn current_revision<'a>(
        &self,
        w: &Workspace,
        s: &'a Session,
        save: &DraftSave,
    ) -> Result<(&'a grounding::Observation, i64)> {
        let (review, version) = save.revision(s, self)?;
        ensure!(
            review
                .review
                .as_ref()
                .is_some_and(|r| matches!(r.decision, grounding::Decision::Supported))
                && grilling::adoption::current_pins(w, review),
            "Draft or its reviewed evidence changed since the selected save"
        );
        Ok((review, version))
    }

    fn confirmed_revision<'a>(
        &self,
        w: &Workspace,
        s: &'a Session,
        save: &DraftSave,
    ) -> Result<(&'a grounding::Observation, i64)> {
        let (review, version) = self.current_revision(w, s, save)?;
        ensure!(
            self.proposed_version(&save.args, save.result["native_revision"] == true)? == version,
            "Draft save belongs to a different decision or target"
        );
        ensure!(
            save.confirmed_preview() && review.packet.resolved_answers.contains_key(&self.question),
            "Missing selected draft confirmation or answer"
        );
        Ok((review, version))
    }

    // The native writer may save ordinary drafts directly. A selected revision
    // always needs its own explicit confirmation and pinned selection.
    pub(super) fn archived_revision<'a>(
        &self,
        w: &Workspace,
        s: &'a Session,
        save: &DraftSave,
        prior: &DraftSave,
        selected: bool,
    ) -> Result<&'a grounding::Observation> {
        let meta = save.predecessor(s, prior, self)?;
        if selected {
            ensure!(
                self.version == Some(records::positive_version(&meta)?),
                "Wrong selected predecessor"
            );
            return Ok(self.confirmed_revision(w, s, save)?.0);
        }
        let (review, version) = self.current_revision(w, s, save)?;
        // The reviewed candidate includes native provenance and may include
        // pending decisions. Compare the writer-normalized revision to those
        // verified bytes without re-rendering against today's workspace.
        let mut proposed = parse_note(tools::string(&save.args, "content")?)?.0;
        ensure!(
            (if save.result["native_revision"] == true {
                crate::draft_lifecycle::successor(&meta)?
            } else {
                workspace::normalize_brd_revision(&mut proposed, &meta)?
            }) == version
                && proposed["type"] == self.kind
                && proposed["id"] == self.target_id
                && (save.result.get("applied_preview").is_none() || save.confirmed_preview()),
            "Invalid ordinary draft successor"
        );
        Ok(review)
    }

    pub(super) fn applied_in(&self, w: &Workspace, review: &grounding::Observation) -> bool {
        records::read(w, &self.question).is_ok_and(|q| {
            q.hash == self.question_sha256
                && review
                    .review
                    .as_ref()
                    .and_then(|r| review.packet.applied_unit(r, &q))
                    .is_some()
        })
    }

    fn workflow_revision(&self, w: &Workspace, s: &Session, start: usize) -> Result<bool> {
        let Some(at) = s
            .phase
            .publication_boundary(&self.answer_path, &self.answer_sha256)
        else {
            return Ok(false);
        };
        if self.action == Action::Create {
            return Ok(!s.question_excluded(&self.question)
                && self.belongs_to(s, w, start)?
                && !s.draft_saves(w, start, &[])?.contains_key(&self.target));
        }
        Ok(self.action == Action::Revise
            && !s.question_excluded(&self.question)
            && self.belongs_to(s, w, start)?
            && self.owns_question(s, w, start, at)?
            && s.reviewed_save(w, &self.target).is_some_and(|r| {
                // Publication itself resolves the open Question cited in
                // the predecessor. Selection::resolve pins its new bytes.
                // All other original evidence must still be current.
                r.packet.pins().all(|(path, sha)| {
                    path == &self.question || grilling::adoption::current_pin(w, path, sha)
                })
            }))
    }

    pub(super) fn verify(&self, w: &Workspace, s: &Session) -> Result<()> {
        if s.scheduled_revision() {
            ensure!(
                self.workflow_revision(w, s, s.chat_objective.context("Missing workflow")?)?,
                "Workflow revision evidence changed"
            );
        }
        s.check_revision_pins(w)?;
        self.verify_selection(w, s)
    }

    fn verify_selection(&self, w: &Workspace, s: &Session) -> Result<()> {
        ensure!(
            &Self::resolve(w, s, &self.question_id, &self.target)? == self,
            "Decision or target changed. Discard pending work and select again"
        );
        Ok(())
    }

    pub(super) fn instructions(&self, w: &Workspace, s: &Session) -> Result<String> {
        self.verify(w, s)?;
        let published=s.read_decision(w,&json!({"path":self.answer_path,"expected_sha256":self.answer_sha256,"section":self.section}))?;
        Ok(format!(
            include_str!("../../resources/prompts/task/decision-draft.md"),
            origin = if s.scheduled_revision() {
                "Workflow"
            } else {
                "Operator"
            },
            selection = serde_json::to_string(self)?,
            published = published["content"]
        ))
    }

    pub(super) fn check_write(&self, w: &Workspace, s: &Session, args: &Value) -> Result<()> {
        self.verify(w, s)?;
        self.proposed_version(args, true).map(|_| ())
    }

    // Old receipts used the author-supplied advancing version.
    fn proposed_version(&self, args: &Value, native: bool) -> Result<i64> {
        let m = parse_note(tools::string(args, "content")?)?.0;
        let v = if native {
            if !m["version"].is_null() {
                records::positive_version(&m)?;
            }
            self.version
                .unwrap_or(0)
                .checked_add(1)
                .context("Document version overflow")?
        } else {
            records::positive_version(&m)?
        };
        ensure!(
            args["path"] == self.target
                && args["expected_hash"] == json!(self.expected_hash)
                && m["type"] == self.kind
                && m["id"] == self.target_id
                && self.version.map_or(v == 1, |old| v > old)
                && args["citations"].as_array().is_some_and(|pins| pins
                    .iter()
                    .any(|p| p["path"] == self.question && p["sha256"] == self.question_sha256)),
            "Draft does not match selected draft, version, expected hash or Question citation"
        );
        Ok(v)
    }

    pub(super) fn apply(
        &self,
        rt: &Runtime,
        s: &Session,
        call: &Call,
        args: &Value,
        begin: impl FnOnce() -> Result<()>,
    ) -> Result<Value> {
        let preview = s
            .draft_preview
            .as_ref()
            .filter(|p| p.confirmed_at.is_some())
            .context("Confirm this decision draft preview")?;
        let packet = preview.ensure_current(rt, call, args, s)?;
        let path = rt.workspace.path(&self.target)?;
        let check = |_: &std::fs::File| {
            self.check_write(&rt.workspace, s, args)?;
            ensure!(
                matches!(
                    self.assess(&rt.workspace, args),
                    Readiness::DraftDependenciesChecked
                ),
                "Draft dependencies changed"
            );
            // Rebuild the preview and its guidance with the candidate staged.
            // Register dispatch only after all checks, before the atomic rename.
            preview.ensure_current(rt, call, args, s)?;
            s.check_draft_support(&rt.workspace, call, &packet)?;
            rt.validate_selected_guidance(s)?;
            begin()
        };
        match self.action {
            Action::Create => {
                workspace::atomic_create_with(&path, packet.candidate.as_bytes(), check)?
            }
            Action::Revise => {
                workspace::atomic_write_with(&path, packet.candidate.as_bytes(), |staged| {
                    // A changed ACL is a terminal write rejection, even if
                    // permissions are restored later. Validate the inputs before
                    // recording that outcome, just as for a successful write.
                    let access = crate::vault::preserve_replacement_access(&path, staged);
                    check(staged)?;
                    access?;
                    crate::draft_lifecycle::before_replace(&rt.workspace, &self.target)
                })?
            }
        }
        Ok(
            json!({"status":"draft_saved","sha256":packet.candidate_sha256,"semantic_review":"required"}),
        )
    }

    pub(super) fn same_decision(&self, prior: &Self) -> bool {
        prior.question_sha256 == self.question_sha256
            && prior.answer_sha256 == self.answer_sha256
            && prior.section == self.section
            && prior.target == self.target
    }

    // A create has no predecessor. Require the native Question creation
    // receipt in this task before publication, never a later answer or reuse.
    fn owns_question(&self, s: &Session, w: &Workspace, start: usize, at: usize) -> Result<bool> {
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        for call in store.calls(&s.id)? {
            if call.status != "completed"
                || !matches!(call.name.as_str(), "ask_clarification" | "write_draft")
            {
                continue;
            }
            let Some(raw) = call.result.as_deref() else {
                continue;
            };
            let Ok(receipt) = serde_json::from_str::<Value>(raw) else {
                continue;
            };
            if !matches!(
                receipt["status"].as_str(),
                Some("waiting_for_user" | "deferred_to_affected_gate" | "blocked_by_grounding")
            ) || !receipt["question_paths"]
                .as_array()
                .is_some_and(|v| v.iter().any(|p| p == &self.question))
                || !receipt["already_open"]
                    .as_array()
                    .is_some_and(|v| v.iter().all(|p| p != &self.question))
            {
                continue;
            }
            let Some(index) = s.execution_index(&call.call_id) else {
                return Ok(false);
            };
            if !(start..at).contains(&index) {
                return Ok(false);
            }
            for (i, item) in s.history.iter().enumerate().take(at).skip(index + 1) {
                if replay::result_id(item)?.and_then(|wire| s.tool_execution_at(i, wire))
                    == Some(call.call_id.as_str())
                {
                    return Ok(
                        item["output"].as_str().or_else(|| item["content"].as_str()) == Some(raw)
                    );
                }
            }
            return Ok(false);
        }
        Ok(false)
    }

    pub(super) fn confirmed_create<'a>(
        &self,
        w: &Workspace,
        s: &'a Session,
        start: usize,
        save: &DraftSave,
    ) -> Result<&'a grounding::Observation> {
        ensure!(
            self.action == Action::Create && self.belongs_to(s, w, start)?,
            "Missing originating Question"
        );
        let (review, _) = self.confirmed_revision(w, s, save)?;
        Ok(review)
    }

    // Revisions require the current task’s own save at the exact revision tip.
    pub(super) fn belongs_to(&self, s: &Session, w: &Workspace, start: usize) -> Result<bool> {
        let Some(at) = s
            .phase
            .publication_boundary(&self.answer_path, &self.answer_sha256)
            .filter(|at| *at > start)
        else {
            return Ok(false);
        };
        let Some(expected) = &self.expected_hash else {
            return self.owns_question(s, w, start, at);
        };
        let saves = s.draft_saves(w, start, &[])?;
        let Some((id, sha)) = saves.get(&self.target) else {
            return Ok(false);
        };
        // A confirmed save without an applied unit can require another
        // explicit revision. Keep its parent only for the same decision.
        let retry = s.selection().is_some_and(|prior| self.same_decision(prior));
        Ok(expected == sha
            && (retry
                || s.tool_executions
                    .range(start..at)
                    .any(|(_, calls)| calls.values().any(|execution| execution == id)))
            && s.reviewed_save(w, &self.target)
                .is_some_and(|r| r.execution_id.as_ref() == Some(id) && r.candidate_sha256 == *sha))
    }

    pub(super) fn reflected(
        &self,
        receipts: &[ClarificationReceipt],
        sha: &str,
        packet: &str,
    ) -> bool {
        receipts.iter().any(|receipt| {
            let ClarificationReceipt::Published {
                question,
                question_id,
                question_sha256,
                answer_path,
                answer_sha256,
                section,
                adoption,
                ..
            } = receipt
            else {
                return false;
            };
            question == &self.question
                && question_id == &self.question_id
                && question_sha256 == &self.question_sha256
                && answer_path == &self.answer_path
                && answer_sha256 == &self.answer_sha256
                && section == &self.section
                && adoption.iter().any(|row| {
                    row["path"] == self.target
                        && row["sha256"] == sha
                        && row["state"] == "reflected"
                        && row["review"]["packet_sha256"] == packet
                })
        })
    }
}
