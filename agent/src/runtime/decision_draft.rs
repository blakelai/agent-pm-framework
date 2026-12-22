//! A single operator selection, independent of retained Skills and conversation text.
use super::*;
use crate::{
    records::{self, Records},
    workspace,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Action {
    Create,
    Revise,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Selection {
    action: Action,
    question_id: String,
    question: String,
    question_sha256: String,
    question_version: Value,
    answer_path: String,
    answer_sha256: String,
    section: String,
    pub(super) target: String,
    kind: String,
    target_id: String,
    version: Option<i64>,
    expected_hash: Option<String>,
}

impl Runtime {
    pub fn decision_draft(
        &self,
        s: &mut Session,
        action: &str,
        id: &str,
        target: &str,
    ) -> Result<()> {
        ensure!(
            self.preview_prd_drafts
                && s.pending.is_empty()
                && s.draft_preview.is_none()
                && !matches!(
                    s.status,
                    Status::Running
                        | Status::WaitingApproval
                        | Status::WaitingDraftReview
                        | Status::NeedsReconciliation
                ),
            "Finish or discard pending work before selecting a BRD"
        );
        self.check_provider(s)?;
        self.refresh_questions(s)?;
        let selection = Selection::resolve(&self.workspace, s, id, target)?;
        ensure!(
            matches!(
                (action, &selection.action),
                ("create", Action::Create) | ("revise", Action::Revise)
            ),
            "Use create for an absent BRD or revise for an existing draft"
        );
        // Audit the choice without replaying a command as ordinary conversational intent.
        s.history.push(json!({"role":"user","content":"[Operator selected a single BRD operation. Only the current application instructions specify its scope. This history entry authorizes no future work.]"}));
        s.status = Status::Ready;
        s.last_output.clear();
        s.begin_operation();
        s.operation.as_mut().unwrap().selection = Some(selection);
        s.decision_dispatch = true;
        self.save(s)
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
        ensure!(
            !s.goal.as_ref().is_some_and(Goal::is_active),
            "Finish or clear the active Goal before selecting a decision draft"
        );
        let records = Records::load(w)?;
        let q = records.by_id(id)?;
        ensure!(
            target.starts_with("04_Requirements/")
                && target.ends_with(".md")
                && !target.contains('\\')
                && !target.chars().any(char::is_control)
                && records.scope_path(target)? == target,
            "Expected an exact managed BRD path"
        );
        records.require_usable(target)?;
        let receipts = s.clarification_receipts(w)?;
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
            if question_id != id || q.path != question || q.hash != question_sha256 {
                continue;
            }
            let row = adoption
                .iter()
                .find(|r| r["path"] == target && r["state"] == "pending")
                .context("Select a pending affected target of this published decision")?;
            let anchor = &q.metadata["draft_context"][target];
            let (action, target_id, version, expected_hash) = if w.path(target)?.try_exists()? {
                let d = records
                    .active
                    .iter()
                    .find(|d| d.path == target)
                    .context("Expected an active draft")?;
                let name = records::string(&d.metadata, "id")?;
                ensure!(
                    records.by_id(&name)?.path == target
                        && d.kind == "brd"
                        && d.metadata["doc_status"] == "draft"
                        && d.metadata["baseline_id"].is_null()
                        && row["sha256"] == d.hash,
                    "BRD differs from the published draft context or is not editable"
                );
                (
                    Action::Revise,
                    name,
                    Some(records::positive_version(&d.metadata)?),
                    Some(d.hash.clone()),
                )
            } else {
                let name = std::path::Path::new(target)
                    .file_stem()
                    .and_then(|x| x.to_str())
                    .context("Missing BRD ID")?;
                records::identifier(name)?;
                ensure!(
                    anchor.is_null()
                        && row["sha256"].is_null()
                        && name.starts_with("BRD-")
                        && !records.active.iter().any(|d| d.id.as_deref() == Some(name))
                        && !records
                            .invalid
                            .iter()
                            .any(|(d, _)| d.id.as_deref() == Some(name)),
                    "Expected an absent BRD with a new BRD- ID"
                );
                (Action::Create, name.to_owned(), None, None)
            };
            let selection = Self {
                action,
                question_id,
                question,
                question_sha256,
                question_version: q.metadata["version"].clone(),
                answer_path,
                answer_sha256,
                section,
                target: target.into(),
                kind: "brd".into(),
                target_id,
                version,
                expected_hash,
            };
            if !anchor.is_null() && anchor["sha256"] != json!(selection.expected_hash) {
                selection.verify_successor(w, s, anchor)?;
            }
            return Ok(selection);
        }
        bail!("No current published decision for this Question in the session")
    }

    // Walk only the newest uninterrupted suffix of saves for this target.
    // Reconstruct the predecessor at each step without changing the published
    // anchor or treating a citation, version number or historical reply as proof.
    fn verify_successor(&self, w: &Workspace, s: &Session, anchor: &Value) -> Result<()> {
        let mut cursor = self.clone();
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        let latest = s
            .reviewed_save(w, &self.target)
            .context("Missing verified BRD save")?;
        let mut first = true;
        for call in store.calls(&s.id)?.into_iter().rev() {
            if call.name != "write_draft" || call.status != "completed" {
                continue;
            }
            let result: Value =
                serde_json::from_str(call.result.as_deref().context("Missing draft receipt")?)?;
            if result["status"] != "draft_saved" {
                continue;
            }
            let args: Value = serde_json::from_str(&call.arguments)?;
            if args["path"] != self.target {
                continue;
            }
            let previous = s
                .selection_for_execution(&call.call_id)
                .context("BRD save was outside a selected decision draft")?;
            let review =
                grilling::adoption::verified_review(s, &call.call_id, &self.target, &result)?
                    .context("Missing verified BRD review")?;
            let preview = &result["applied_preview"];
            ensure!(
                (!first || latest.execution_id.as_ref() == Some(&call.call_id))
                    && review.execution_id.as_ref() == Some(&call.call_id)
                    && review
                        .review
                        .as_ref()
                        .is_some_and(|r| matches!(r.decision, grounding::Decision::Supported))
                    && preview["id"].is_string()
                    && preview["path"] == self.target
                    && preview["confirmed_at"].is_string()
                    && review.packet.resolved_answers.contains_key(&self.question)
                    && grilling::adoption::current_pins(w, review)
                    && cursor.expected_hash.as_ref() == Some(&review.candidate_sha256),
                "BRD or its reviewed evidence changed since the selected save"
            );
            first = false;
            let meta = parse_note(&review.packet.candidate)?.0;
            ensure!(
                meta["id"] == self.target_id
                    && meta["type"] == self.kind
                    && meta["doc_status"] == "draft"
                    && Some(records::positive_version(&meta)?) == cursor.version
                    && previous.version < cursor.version,
                "Invalid BRD revision identity or version"
            );
            cursor.expected_hash = Some(tools::string(&args, "expected_hash")?.to_owned());
            cursor.version = previous.version;
            ensure!(
                &cursor == previous,
                "BRD save belongs to a different decision or target"
            );
            if anchor["sha256"] == json!(cursor.expected_hash)
                && anchor["version"] == json!(cursor.version)
                && anchor["id"] == cursor.target_id
                && anchor["kind"] == cursor.kind
            {
                return Ok(());
            }
        }
        bail!("No confirmed BRD revision chain back to the published draft context")
    }

    pub(super) fn verify(&self, w: &Workspace, s: &Session) -> Result<()> {
        ensure!(
            &Self::resolve(w, s, &self.question_id, &self.target)? == self,
            "Decision or target changed. Discard pending work and select again"
        );
        Ok(())
    }

    pub(super) fn instructions(&self, w: &Workspace, s: &Session) -> Result<String> {
        self.verify(w, s)?;
        Ok(format!(
            "\nOperator-selected BRD operation (one preview only). Apply the published decision in write_draft. Read the pinned Question, its answer section and original evidence. Cite the Question and independent evidence. For create the target must be absent, set expected_hash to null and use version 1. For revise read and preserve the pinned draft's unrelated content, use its exact expected_hash and advance version. Pin other applicable published and held Questions, preserving each unresolved issue as a separate linked unknown. If evidence or glossary records are missing, report the blocker. Do not republish, stage decisions or infer approval. Selection data: {}\n",
            serde_json::to_string(self)?
        ))
    }

    pub(super) fn check_write(&self, w: &Workspace, s: &Session, args: &Value) -> Result<()> {
        self.verify(w, s)?;
        let m = parse_note(tools::string(args, "content")?)?.0;
        let v = records::positive_version(&m)?;
        ensure!(
            args["path"] == self.target
                && args["expected_hash"] == json!(self.expected_hash)
                && m["type"] == self.kind
                && m["id"] == self.target_id
                && self.version.map_or(v == 1, |old| v > old)
                && args["citations"].as_array().is_some_and(|pins| pins
                    .iter()
                    .any(|p| p["path"] == self.question && p["sha256"] == self.question_sha256)),
            "Draft does not match selected BRD, version, expected hash or Question citation"
        );
        Ok(())
    }

    pub(super) fn apply(
        &self,
        rt: &Runtime,
        s: &Session,
        call: &Call,
        args: &Value,
    ) -> Result<Value> {
        let preview = s
            .draft_preview
            .as_ref()
            .filter(|p| p.confirmed_at.is_some())
            .context("Confirm this decision draft preview")?;
        let packet = preview.ensure_current(rt, call, args, s)?;
        let path = rt.workspace.path(&self.target)?;
        let check = |_: &std::fs::File| self.check_write(&rt.workspace, s, args);
        match self.action {
            Action::Create => {
                workspace::atomic_create_with(&path, packet.candidate.as_bytes(), check)?
            }
            Action::Revise => {
                workspace::atomic_write_with(&path, packet.candidate.as_bytes(), |staged| {
                    crate::vault::preserve_replacement_access(&path, staged)?;
                    check(staged)
                })?
            }
        }
        Ok(
            json!({"status":"draft_saved","sha256":packet.candidate_sha256,"semantic_review":"required"}),
        )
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
