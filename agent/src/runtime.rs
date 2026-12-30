#[cfg(test)]
mod ask_interruption;
mod continuation;
mod decision_draft;
mod domain_policy;
mod draft_history;
mod draft_write;
mod execution;
mod review_receipt;
pub use continuation::Continuation;
pub use decision_draft::{DraftChoice, DraftOptions};
pub use domain_policy::Readiness;
use execution::{Flow, Step};
mod design_revision;
mod discussion;
pub(crate) use discussion::FirstDiscussion;
mod grilling;
pub use grilling::ClarificationReceipt;
pub(crate) use grilling::{applicability, applicability_for_edit, estimate_command};
mod round;
mod source_refs;
mod step_context;
pub mod task;
use crate::clarification::PlanQuestions;
use crate::{
    approval::{Decision, GlobalApprovals, Grant},
    clarification,
    config::Config,
    execution::{Phase, ToolState},
    goals::Goal,
    grounding,
    mcp::Mcp,
    provider::{Call, Event, Provider, ToolSpec, replay},
    skills::{self, Activation, Catalog},
    steering::{Correction, Feedback, Receipt, Turn},
    store::Store,
    tools,
    workspace::{Workspace, atomic_write, hash, note, parse_note},
};
use anyhow::{Context, Result, bail, ensure};
pub use round::{RoundRecoveryAction, RoundRecoveryReview};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub use task::{Progress, Task, TurnResult};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

pub use crate::draft_preview::Preview as DraftPreview;
pub use crate::execution::Status;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Question {
    pub path: String,
    pub question: String,
    pub answer: Option<String>,
    pub resolved: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withdrawn: bool,
}
// Describe the just-saved review, never authorize a forecast or create
// questions from a table, a role name, or words in a user's reply.
fn sizing_check(packet: &grounding::Packet) -> Option<Value> {
    let (meta, body) = parse_note(&packet.candidate).ok()?;
    if meta["type"] == "pbi" && meta["delivery_status"] == "proposed" {
        let table = match crate::planning::effort(&body, false) {
            Ok(_) => "readable",
            Err(e) if e.is::<crate::planning::MissingEstimate>() => "not_detected",
            Err(_) => "invalid",
        };
        return Some(
            json!({"table":table,"guidance":include_str!("../resources/prompts/task/sizing.md")}),
        );
    }
    if meta["type"] != "delivery_plan"
        || packet.resolved_answers.is_empty()
        || packet.partial_line.is_some()
        || meta.get("pending_decisions").is_some()
        || meta.get("forecast_version").is_some()
        || !meta["baseline_id"].is_null()
        || !meta["sprint"].is_null()
        || !meta["owner"].is_null()
    {
        return None;
    }
    let mut packages = Vec::new();
    for pin in meta["sources"].as_array()? {
        let path = pin["resource"].as_str()?;
        if !path.starts_with("05_Backlog/") {
            continue;
        }
        let src = packet
            .sources
            .iter()
            .find(|s| s.path == path && pin["sha256"] == s.sha256)?;
        let (m, b) = parse_note(&src.content).ok()?;
        if m["type"] != "pbi"
            || m["doc_status"] != "draft"
            || m["delivery_status"] != "proposed"
            || !m["sprint"].is_null()
            || !m["owner"].is_null()
            || !m["baseline_id"].is_null()
        {
            return None;
        }
        packages.push(json!({"affected_paths":[path,packet.path],"table_readable":crate::planning::effort(&b,false).is_ok()}));
    }
    if packages.len() != 2 || packages[0] == packages[1] {
        return None;
    }
    Some(
        json!({"packages":packages,"guidance":include_str!("../resources/prompts/task/packages.md")}),
    )
}

const ESTIMATE_SCOPE: &str = include_str!("../resources/prompts/author/estimate-scope.md");
impl Question {
    pub fn is_pending(&self) -> bool {
        !self.resolved && !self.withdrawn
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct RoundReply {
    pub path: String,
    pub hash: String,
    pub answer: Option<String>,
    pub withdraw: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct RewindOrigin {
    pub session_id: String,
    pub history_index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderTransfer {
    pub previous: Option<String>,
    pub destination: String,
    previous_identity: String,
    destination_identity: String,
}

impl std::fmt::Display for ProviderTransfer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Confirm sending saved conversation context to {}",
            self.destination
        )
    }
}

impl std::error::Error for ProviderTransfer {}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RewindContext {
    // None on older sessions, which encoded answer targets in the capture locator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clarification_answer: Option<bool>,
    skills: Vec<String>,
    goal: Option<crate::goals::Criteria>,
}

impl RewindContext {
    fn capture(session: &Session) -> Self {
        Self {
            clarification_answer: Some(false),
            skills: session.selected_skills.clone(),
            goal: session
                .goal
                .as_ref()
                .and_then(Goal::active_criteria)
                .cloned(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub status: Status,
    pub provider_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_destination: Option<String>,
    #[serde(skip)]
    confirmed_transfer: Option<ProviderTransfer>,
    /// Stored history before this boundary is portable context for the current provider.
    #[serde(default, skip_serializing_if = "is_zero")]
    portable_history: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) rewound_from: Option<RewindOrigin>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    rewind_contexts: std::collections::BTreeMap<usize, RewindContext>,
    pub history: Vec<Value>,
    // Only an accepted ordinary input establishes an unscoped Chat task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat_objective: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delegation: Option<task::delegation::Delegation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    idle_attempt: Option<String>,
    // Operator intent survives continuation even when a Goal owns the objective.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    preview_drafts: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operation: Option<continuation::Operation>,
    // Dispatch permission is consumed once and never survives a restart.
    #[serde(skip)]
    decision_dispatch: bool,
    #[serde(skip)]
    workflow_continue: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    past_decision_drafts: Vec<continuation::ArchivedSelection>,
    /// The model's call IDs are scoped to one response. Keep the local IDs outside wire history.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    tool_executions: std::collections::BTreeMap<usize, std::collections::BTreeMap<String, String>>,
    /// Service-provided compatible-API reasoning, kept outside model wire messages.
    #[serde(default)]
    pub reasoning_summaries: std::collections::BTreeMap<usize, String>,
    pub pending: Vec<Call>,
    pub questions: Vec<Question>,
    #[serde(default)]
    phase: grilling::Phase,
    /// Open scoped records saved for later gates; a matching write promotes
    /// them back to the active round. Other sessions see ordinary blockers.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    later_gate_questions: std::collections::BTreeMap<String, String>,
    /// Operator-only suppression of the answer prompt, pinned to the question bytes.
    /// The Vault question remains open for dependency checks in every session.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    excluded_questions: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub clarification_round: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    round_answer_receipts: Vec<round::AnswerReceipt>,
    // Migrate older partial sessions by asking for confirmation of unpinned answers.
    #[serde(
        default,
        rename = "saved_round_answers",
        skip_serializing_if = "Vec::is_empty"
    )]
    unverified_answer_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_round_answer: Option<round::PendingAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending_withdrawal: Option<clarification::withdrawal::Batch>,
    #[serde(default)]
    pub blocked_questions: Vec<String>,
    pub last_output: String,
    pub error: Option<String>,
    pub stage: String,
    /// Pinned at session creation; legacy sessions retain automatic replies.
    #[serde(default)]
    pub response_language: Option<String>,
    #[serde(default)]
    pub selected_skills: Vec<String>,
    #[serde(default)]
    pub skill_history: Vec<Activation>,
    #[serde(default)]
    pub usage: Option<crate::provider::Usage>,
    /// Absent in legacy sessions; historical request counts must not be inferred.
    #[serde(default)]
    pub request_ledger: Option<crate::budget::Ledger>,
    #[serde(default)]
    pub draft_reviews: Vec<grounding::Observation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    read_pins: Vec<source_refs::ReadPin>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_approvals: Vec<Grant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approval_decisions: Vec<crate::approval::Record>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_approval: Option<Grant>,
    /// Call to reconcile before closing the undispatched queue at the operator's request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_after_reconcile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_preview: Option<DraftPreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Goal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steering: Vec<Receipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_steering: Option<Correction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_checkpoint: Option<crate::compaction::Checkpoint>,
}
pub const STAGES: &[(&str, &str, &str)] = &[
    ("workflow", "pm-workflow", ""),
    ("intake", "pm-intake", "01-Intake"),
    ("system", "pm-system-analysis", "02-System-Analysis"),
    ("language", "pm-language", "03-Language"),
    ("brd", "pm-brd", "04-BRD"),
    ("prd", "pm-prd", "05-PRD"),
    ("backlog", "pm-backlog", "06-Backlog"),
    ("estimate", "pm-estimate", "07-Estimate"),
    ("review", "pm-review", "08-Review"),
];
pub const REQUIRED_GOVERNANCE: &[&str] = &[
    "AGENTS.md",
    "90_Agent/Evidence-and-Clarification-Policy.md",
    "90_Agent/Language-Policy.md",
    "00_Governance/Schema.md",
];
pub fn fingerprint(config: &Config) -> Result<String> {
    Ok(hash(serde_json::to_string(config.active()?)?.as_bytes()))
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}
impl Session {
    /// The same local ownership and state check drives Chat suggestions and submission.
    pub(crate) fn answer_option(
        &self,
        records: &crate::records::Records,
        d: &crate::workspace::Document,
    ) -> Option<bool> {
        if !self.pending.is_empty()
            || self.has_pending_round_answer()
            || self.require_withdrawal_recovery().is_err()
            || matches!(
                self.status,
                Status::Running
                    | Status::WaitingDraftReview
                    | Status::WaitingApproval
                    | Status::NeedsReconciliation
            )
            || d.kind != "question"
            || d.metadata["session_id"]
                .as_str()
                .is_some_and(|id| id != self.id)
        {
            return None;
        }
        let member = self.questions.iter().find(|q| q.path == d.path);
        if member.is_some_and(|q| !q.is_pending()) {
            return None;
        }
        let scoped = d.metadata["clarification_schema"] == clarification::PROFILE;
        if !(d.metadata["workflow_status"] == "open"
            || (!scoped && d.metadata["workflow_status"].is_null()))
            || (member.is_none() && !scoped)
        {
            return None;
        }
        clarification::validate_recipient(records, d, &self.id).ok()?;
        Some(
            scoped
                && d.metadata["answer_path"].is_string()
                && clarification::answer(&records.workspace, d).is_ok(),
        )
    }
    pub(crate) fn refresh_questions(&mut self, w: &Workspace) -> Result<()> {
        self.refresh_phase(w)?;
        let had_blockers = !self.blocked_questions.is_empty();
        let mut withdrawn = Vec::new();
        let mut records = None;
        for q in &mut self.questions {
            let d = crate::records::read(w, &q.path)?;
            if self
                .excluded_questions
                .get(&q.path)
                .is_some_and(|pin| pin != &d.hash)
            {
                self.excluded_questions.remove(&q.path);
            }
            let was_withdrawn = q.withdrawn;
            q.withdrawn = clarification::withdrawn(&d);
            if q.withdrawn {
                q.resolved = false;
                if !was_withdrawn {
                    withdrawn.push(q.path.clone());
                }
            } else if d.metadata.get("clarification_schema").is_some() {
                q.resolved = false;
                if d.metadata["workflow_status"] == "resolved" {
                    if records.is_none() {
                        records = Some(crate::records::Records::load(w)?);
                    }
                    let index = records.as_ref().unwrap();
                    q.resolved = clarification::cleared(index, &d);
                }
            } else {
                q.resolved = d.metadata["workflow_status"] == "resolved" && q.answer.is_some();
            }
            if let Some(index) = self
                .round_answer_receipts
                .iter()
                .position(|r| r.path == q.path)
                && self.round_answer_receipts[index]
                    .verified_answer(w, &d, &self.id)
                    .is_err()
            {
                self.round_answer_receipts.remove(index);
                if q.is_pending() {
                    q.answer = None;
                }
            }
        }
        for path in std::mem::take(&mut self.unverified_answer_paths) {
            if let Some(q) = self
                .questions
                .iter_mut()
                .find(|q| q.path == path && q.is_pending())
            {
                q.answer = None;
            }
        }
        for q in &mut self.questions {
            let d = crate::records::read(w, &q.path)?;
            if q.is_pending() && d.metadata["previous_answers"].is_array() {
                let Ok(current) = clarification::answer(w, &d) else {
                    q.answer = None;
                    continue;
                };
                if q.answer.as_ref() != Some(&current) {
                    self.history.push(json!({"role":"user","content":format!("Correction to {}: {}\n[Application source locator: {}; SHA256: {}. Earlier answers are historical. The question remains open.]",q.path,current,d.metadata["answer_path"],d.metadata["answer_sha256"])}));
                    q.answer = Some(current);
                }
            }
        }
        if !self.blocked_questions.is_empty() {
            let records = match records {
                Some(records) => records,
                None => crate::records::Records::load(w)?,
            };
            self.blocked_questions.retain(|path| {
                let cleared = crate::records::read(w, path).is_ok_and(|d| {
                    if clarification::withdrawn(&d) {
                        withdrawn.push(d.path);
                        true
                    } else {
                        clarification::cleared(&records, &d)
                            || clarification::optional_context(&records, &d)
                    }
                });
                !cleared
            });
        }
        if !withdrawn.is_empty() {
            withdrawn.sort_unstable();
            withdrawn.dedup();
            self.history.push(json!({"role":"user","content":format!(include_str!("../resources/prompts/task/withdraw.md"), withdrawn = serde_json::to_string(&withdrawn)?)}));
        }
        if self.status == Status::WaitingClarification
            && (had_blockers || !self.questions.is_empty())
            && self.pending_withdrawal.is_none()
            && self.pending_round_answer.is_none()
            && self.pending.is_empty()
            && self.blocked_questions.is_empty()
            && !self.has_pending_decision(w)?
        {
            self.status = Status::Ready;
            self.error = None;
        }
        Ok(())
    }

    fn has_pending_decision(&self, w: &Workspace) -> Result<bool> {
        if !self
            .questions
            .iter()
            .any(|q| q.is_pending() && !self.excluded_questions.contains_key(&q.path))
        {
            return Ok(false);
        }
        if !w.delivery_focused()? {
            return Ok(true);
        }
        let records = crate::records::Records::for_edit(w)?;
        for q in self
            .questions
            .iter()
            .filter(|q| q.is_pending() && !self.excluded_questions.contains_key(&q.path))
        {
            if self.later_gate_questions.get(&q.path) != Some(&hash(w.read(&q.path)?.as_bytes()))
                && !clarification::optional_context(&records, &crate::records::read(w, &q.path)?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub fn question_excluded(&self, path: &str) -> bool {
        self.excluded_questions.contains_key(path)
    }

    /// Record a scope choice locally, without creating an answer or clearing a dependency.
    pub fn exclude_question(&mut self, w: &Workspace, store: &Store, id: &str) -> Result<()> {
        self.require_withdrawal_recovery()?;
        ensure!(
            self.status == Status::WaitingClarification
                && self.pending.is_empty()
                && self.pending_round_answer.is_none(),
            "Resume a paused clarification round first"
        );
        let mut next = self.clone();
        next.refresh_questions(w)?;
        let records = crate::records::Records::for_edit(w)?;
        let d = if id.contains('/') {
            crate::records::read(w, id)?
        } else {
            records.by_id(id)?.clone()
        };
        ensure!(
            d.metadata["session_id"] == next.id
                && d.metadata["workflow_status"] == "open"
                && d.kind == "question"
                && !d.metadata["answer_path"].is_string()
                && next
                    .round_questions()
                    .any(|q| q.path == d.path && q.answer.is_none()),
            "Select one unanswered question in this Chat's current round"
        );
        next.excluded_questions
            .insert(d.path.clone(), d.hash.clone());
        next.history.push(json!({"role":"user","content":format!(include_str!("../resources/prompts/task/outside-scope.md"), path = d.path)}));
        store.save(&next.id, &next)?;
        *self = next;
        Ok(())
    }

    pub(crate) fn round_questions(&self) -> impl Iterator<Item = &Question> {
        self.questions
            .iter()
            .filter(move |q| {
                q.is_pending()
                    && (self.clarification_round.is_empty()
                        || self.clarification_round.contains(&q.path))
            })
            .filter(|q| !self.excluded_questions.contains_key(&q.path))
            .filter(|q| !self.phase.has_reply(&q.path))
            .filter(|q| !self.round_answer_receipts.iter().any(|r| r.path == q.path))
    }

    pub fn run_path(&self) -> String {
        format!("90_Agent/Runs/RUN-{}.md", self.id)
    }

    pub(crate) fn needs_project_run(&self, w: &Workspace, store: &Store) -> Result<bool> {
        Ok(w.path(&self.run_path())?.is_file()
            || !self.questions.is_empty()
            || self.status == Status::NeedsReconciliation
            || store.has_project_output(&self.id)?)
    }

    pub fn new(config: &Config, stage: &str) -> Result<Self> {
        ensure!(
            STAGES.iter().any(|(s, _, _)| *s == stage),
            "Unknown workflow stage"
        );
        if let Some(language) = &config.response_language {
            crate::config::validate_response_language(language)?;
        }
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            status: Status::Ready,
            provider_fingerprint: fingerprint(config)?,
            provider_identity: Some(replay::identity(config.active()?)),
            provider_destination: Some(crate::config::canonical_provider_endpoint(
                &config.active()?.base_url,
            )?),
            confirmed_transfer: None,
            portable_history: 0,
            rewound_from: None,
            rewind_contexts: Default::default(),
            history: vec![],
            chat_objective: None,
            delegation: None,
            idle_attempt: None,
            preview_drafts: false,
            operation: None,
            decision_dispatch: false,
            workflow_continue: false,
            past_decision_drafts: vec![],
            tool_executions: Default::default(),
            reasoning_summaries: Default::default(),
            pending: vec![],
            questions: vec![],
            later_gate_questions: Default::default(),
            excluded_questions: Default::default(),
            phase: Default::default(),
            clarification_round: vec![],
            round_answer_receipts: vec![],
            unverified_answer_paths: vec![],
            pending_round_answer: None,
            pending_withdrawal: None,
            blocked_questions: vec![],
            last_output: String::new(),
            error: None,
            stage: stage.into(),
            response_language: config.response_language.clone(),
            selected_skills: vec![],
            skill_history: vec![],
            usage: None,
            request_ledger: Some(crate::budget::Ledger::default()),
            draft_reviews: vec![],
            read_pins: vec![],
            tool_approvals: vec![],
            approval_decisions: vec![],
            pending_approval: None,
            discard_after_reconcile: None,
            draft_preview: None,
            goal: None,
            steering: vec![],
            deferred_steering: None,
            context_checkpoint: None,
        })
    }

    pub(crate) fn can_rewind(&self) -> bool {
        self.check_rewind().is_ok()
    }

    pub(crate) fn check_rewind(&self) -> Result<()> {
        let mut reasons = Vec::new();
        if let Err(error) = self.require_withdrawal_recovery() {
            reasons.push(error.to_string());
        }
        if !self.pending.is_empty() {
            reasons.push(format!(
                "{} queued tool call(s), starting with {}.",
                self.pending.len(),
                self.pending[0].name
            ));
        }
        if self.deferred_steering.is_some() {
            reasons.push("A steering message awaits delivery. Reconcile the interrupted tool if required, then use /continue.".into());
        }
        let open: Vec<_> = self.questions.iter().filter(|q| q.is_pending()).collect();
        if let Some(first) = open.first() {
            reasons.push(format!("{} open question(s), including {}. Switch to Browse (F2), then use F9 for scope and resolution checks. An answer alone leaves the question open.",open.len(),first.path));
        }
        let action = match self.status {
            Status::Running => {
                "The session has a running turn. Wait for it to finish, or inspect /status if it was interrupted."
            }
            Status::WaitingClarification => {
                "Chat is waiting for clarification. Inspect /work-scope and use F12 for the current round."
            }
            Status::WaitingApproval => {
                "A tool needs a decision. Review the approval picker and allow or deny the call."
            }
            Status::WaitingDraftReview => {
                "A draft preview needs a decision. Review the preview in Chat, then confirm it or press Esc to discard."
            }
            Status::NeedsReconciliation => {
                "A dispatched tool has an unknown outcome. Inspect the saved diagnostic. Use /recover-questions for a planned round or /reconcile ACTUAL_OUTCOME for an unknown external outcome."
            }
            _ if !self.pending.is_empty() => {
                "Use /continue to handle the queued work, or review /discard-pending if it should be abandoned."
            }
            _ => "",
        };
        if !action.is_empty() {
            reasons.push(action.to_owned());
        }
        ensure!(
            reasons.is_empty(),
            "Rewind blocked. {}\nTo read earlier messages without branching, scroll up in Chat.",
            reasons.join("\n")
        );
        Ok(())
    }

    pub(crate) fn fork_at(&self, index: usize, config: &Config) -> Result<Self> {
        self.check_rewind()?;
        self.rewind_prompt(index)
            .context("Rewind checkpoint no longer exists")?;
        let mut branch = Self::new(config, &self.stage)?;
        branch.provider_identity = self.provider_identity.clone();
        branch
            .provider_destination
            .clone_from(&self.provider_destination);
        branch
            .provider_fingerprint
            .clone_from(&self.provider_fingerprint);
        branch.portable_history = self.portable_history.min(index);
        branch.history.extend_from_slice(&self.history[..index]);
        branch.tool_executions = self
            .tool_executions
            .range(..index)
            .map(|(item, calls)| (*item, calls.clone()))
            .collect();
        branch.reasoning_summaries = self
            .reasoning_summaries
            .range(..index)
            .map(|(item, text)| (*item, text.clone()))
            .collect();
        branch.response_language.clone_from(&self.response_language);
        if let Some(context) = self.rewind_contexts.get(&index) {
            branch.selected_skills.clone_from(&context.skills);
            branch.goal = context.goal.clone().map(Goal::new);
        } else {
            branch.goal = self
                .goal
                .as_ref()
                .and_then(Goal::active_criteria)
                .cloned()
                .map(Goal::new);
        }
        branch.rewind_contexts = self
            .rewind_contexts
            .range(..index)
            .map(|(item, context)| (*item, context.clone()))
            .collect();
        branch.rewound_from = Some(RewindOrigin {
            session_id: self.id.clone(),
            history_index: index,
        });
        Ok(branch)
    }

    pub(crate) fn tool_execution_at(&self, item: usize, wire_id: &str) -> Option<&str> {
        self.tool_executions
            .range(..=item)
            .next_back()?
            .1
            .get(wire_id)
            .map(String::as_str)
    }

    fn active_task_prompt(&self) -> Option<&str> {
        (0..self.history.len()).rev().find_map(|index| {
            let item = &self.history[index];
            let answer = self
                .rewind_contexts
                .get(&index)
                .and_then(|context| context.clarification_answer)
                .unwrap_or_else(|| {
                    captured_input(item).is_some_and(|(_, target)| target != "none")
                });
            if answer {
                None
            } else {
                self.rewind_prompt(index)
            }
        })
    }

    pub(crate) fn rewind_prompt(&self, index: usize) -> Option<&str> {
        let item = self.history.get(index)?;
        let prompt = captured_user_prompt(item).or_else(|| {
            self.rewind_contexts
                .contains_key(&index)
                .then(|| user_text(item))
                .flatten()
        })?;
        Some(
            prompt
                .strip_prefix(STEERING_HISTORY_INTRO)
                .unwrap_or(prompt),
        )
    }

    pub(crate) fn legacy_rewind_skills(&self, index: usize) -> Option<Vec<String>> {
        if self.rewind_contexts.contains_key(&index) {
            return None;
        }
        let mut candidates = Vec::new();
        for prompt in self
            .history
            .get(..index)?
            .iter()
            .filter_map(captured_user_prompt)
        {
            // Live corrections did not activate Skills in the original session.
            if !prompt.starts_with(STEERING_HISTORY_INTRO)
                && let Ok(names) = skills::requested(prompt)
            {
                for name in names {
                    if !candidates.contains(&name) {
                        candidates.push(name);
                    }
                }
            }
        }
        Some(candidates)
    }

    fn record_tool_executions(&mut self, calls: &mut [Call]) -> Result<()> {
        let mut identities = std::collections::BTreeMap::new();
        for call in calls {
            let id = format!("pm-exec-{}", uuid::Uuid::new_v4());
            ensure!(
                identities.insert(call.id.clone(), id.clone()).is_none(),
                "Provider reused a tool call ID within one response"
            );
            call.execution_id = Some(id);
        }
        if !identities.is_empty() {
            self.tool_executions.insert(self.history.len(), identities);
        }
        Ok(())
    }

    pub fn provider_transfer(&self, config: &Config) -> Result<Option<ProviderTransfer>> {
        if self.history.is_empty() && self.pending.is_empty() && self.rewound_from.is_none() {
            return Ok(None);
        }
        let active = config.active()?;
        let destination = crate::config::canonical_provider_endpoint(&active.base_url)?;
        let previous = match &self.provider_destination {
            Some(endpoint) => Some(endpoint.clone()),
            None => self.find_legacy_destination(config)?,
        };
        if previous.as_deref() == Some(destination.as_str()) {
            return Ok(None);
        }
        Ok(Some(ProviderTransfer {
            previous,
            destination,
            previous_identity: self
                .provider_identity
                .as_ref()
                .unwrap_or(&self.provider_fingerprint)
                .clone(),
            destination_identity: replay::identity(active),
        }))
    }

    fn find_legacy_destination(&self, config: &Config) -> Result<Option<String>> {
        for profile in config.providers.values() {
            let matches = match &self.provider_identity {
                Some(identity) => *identity == replay::identity(profile),
                None => replay::legacy_matches(&self.provider_fingerprint, profile)?,
            };
            if matches {
                return crate::config::canonical_provider_endpoint(&profile.base_url).map(Some);
            }
        }
        Ok(None)
    }

    pub fn confirm_provider_transfer(&mut self, config: &Config, endpoint: &str) -> Result<()> {
        let endpoint = crate::config::canonical_provider_endpoint(endpoint)?;
        let current = crate::config::canonical_provider_endpoint(&config.active()?.base_url)?;
        ensure!(
            endpoint == current,
            "Provider destination changed; review the current endpoint {current}"
        );
        self.confirmed_transfer = self.provider_transfer(config)?;
        Ok(())
    }

    pub fn check_provider_transfer(&self, config: &Config) -> Result<()> {
        if let Some(transfer) = self.provider_transfer(config)?
            && self.confirmed_transfer.as_ref() != Some(&transfer)
        {
            return Err(transfer.into());
        }
        Ok(())
    }
}

const STEERING_HISTORY_INTRO: &str = include_str!("../resources/prompts/task/steering.md");

fn user_text(item: &Value) -> Option<&str> {
    if item["role"] != "user" {
        return None;
    }
    item["content"].as_str().or_else(|| {
        item["content"]
            .as_array()?
            .iter()
            .find(|part| part["type"] == "text")?["text"]
            .as_str()
    })
}

fn captured_user_prompt(item: &Value) -> Option<&str> {
    captured_input(item).map(|(prompt, _)| prompt)
}

fn captured_input(item: &Value) -> Option<(&str, &str)> {
    let content = user_text(item)?;
    let (prompt, locator) = content.rsplit_once("\n\n[Application source locator: ")?;
    let (path, details) = locator.split_once("; SHA256: ")?;
    let (_, target) = details.split_once("; answer target: ")?;
    let target = target.lines().next()?.strip_suffix(']')?;
    clarification::is_captured_input(path).then_some((prompt, target))
}

#[derive(Serialize, Deserialize)]
struct PlannedQuestion {
    path: String,
    question: String,
    document: String,
    sha256: String,
    notice: String,
}
enum QuestionPurpose {
    Publish,
    CheckScope,
}

#[derive(Serialize, Deserialize)]
struct QuestionIntent {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    later_gate: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    already_open: Vec<String>,
    questions: Vec<PlannedQuestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grounding: Option<QuestionGrounding>,
}
#[derive(Serialize, Deserialize)]
struct QuestionGrounding {
    packet_sha256: String,
    findings: Vec<grounding::Finding>,
}

impl Session {
    fn pending_receipt(
        &self,
        store: &Store,
        call: &Call,
    ) -> Result<Option<(String, Option<String>)>> {
        let receipt = store.call_result_for(&self.id, call)?;
        if call.name == "write_draft"
            && let Some((state, result)) = &receipt
        {
            // Older grounding pauses could publish a question (or even its completion
            // receipt) before registering the round. Never infer ownership from disk.
            let detached_completion = state == "completed"
                && result
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .is_some_and(|v| v["status"] == "blocked_by_grounding");
            let unplanned_review = state == "started"
                && result.is_none()
                && self
                    .draft_reviews
                    .iter()
                    .rev()
                    .find(|r| r.call_id == call.id && r.execution_id == call.execution_id)
                    .is_some_and(|r| {
                        r.review.as_ref().is_some_and(|v| {
                            matches!(v.decision, grounding::Decision::NeedsClarification)
                        })
                    });
            ensure!(
                !detached_completion && !unplanned_review,
                "Interrupted legacy grounding round has no recoverable question plan. Preserve the Vault and database and restore a matching backup before continuing this session."
            );
        }
        Ok(receipt)
    }
}

impl QuestionIntent {
    fn from_receipt(call: &Call, state: &str, raw: Option<&str>) -> Result<Option<Self>> {
        if !matches!(call.name.as_str(), "write_draft" | "ask_clarification") || state != "started"
        {
            return Ok(None);
        }
        let Some(raw) = raw else { return Ok(None) };
        let plan: Self = serde_json::from_str(raw)
            .context("Unreadable saved question plan; inspect the private session database before continuing")?;
        ensure!(
            (!plan.questions.is_empty() || !plan.already_open.is_empty())
                && (call.name == "write_draft") == plan.grounding.is_some(),
            "Invalid saved question plan for this tool"
        );
        Ok(Some(plan))
    }
    fn pending(store: &Store, s: &Session) -> Result<Option<Self>> {
        let Some(call) = s.pending.first() else {
            return Ok(None);
        };
        let Some((state, result)) = s.pending_receipt(store, call)? else {
            return Ok(None);
        };
        Self::from_receipt(call, &state, result.as_deref())
    }
    fn finish(
        self,
        workspace: &Workspace,
        store: &Store,
        s: &mut Session,
        events: &UnboundedSender<Event>,
        boundary: impl Fn(usize),
    ) -> Result<()> {
        let call = s
            .pending
            .first()
            .context("No pending question operation")?
            .clone();
        let paths = self
            .questions
            .iter()
            .map(|q| &q.path)
            .chain(&self.already_open)
            .collect::<Vec<_>>();
        let first = paths.first().context("No questions in the saved plan")?;
        let later_gate = self.later_gate;
        let receipt = match &self.grounding {
            Some(grounding) => json!({
                "status": "blocked_by_grounding",
                "question_path": first,
                "question_paths": paths, "already_open": self.already_open,
                "findings": grounding.findings,
                "packet_sha256": grounding.packet_sha256,
            }),
            None => json!({
                "status": if later_gate {"deferred_to_affected_gate"} else if self.questions.is_empty() {"already_open"} else {"waiting_for_user"},
                "question_path": first,
                "question_paths": paths, "already_open": self.already_open,
            }),
        }
        .to_string();
        let mut next = s.clone();
        let mut updates = Vec::new();
        if let Err(error) = self.publish(workspace, &mut next, &mut updates, boundary) {
            let message = format!(
                "Question publication interrupted: {error:#}. Retry the saved round with /recover-questions."
            );
            s.status = Status::NeedsReconciliation;
            s.error = Some(message.clone());
            store.save(&s.id, s)?;
            let _ = events.send(Event::Notice(message));
            return Ok(());
        }
        next.error = None;
        next.discard_after_reconcile = None;
        let consumed = if later_gate { 1 } else { next.pending.len() };
        let calls: Vec<_> = next.pending.drain(..consumed).collect();
        for (index, pending) in calls.into_iter().enumerate() {
            let output = if index == 0 {
                receipt.as_str()
            } else {
                r#"{"status":"blocked_by_clarification"}"#
            };
            crate::approval::append_pending_output(&mut next, &pending, output);
            updates.push(Event::Tool {
                call: pending,
                state: ToolState::ResultRecorded,
                result: Some(output.into()),
            });
        }
        store.finish_call_with_session(&s.id, call.local_id(), "completed", &receipt, &next)?;
        *s = next;
        for event in updates {
            let _ = events.send(event);
        }
        Ok(())
    }
    fn publish(
        self,
        workspace: &Workspace,
        s: &mut Session,
        updates: &mut Vec<Event>,
        boundary: impl Fn(usize),
    ) -> Result<()> {
        for (index, q) in self.questions.iter().enumerate() {
            boundary(index);
            let path = workspace.path(&q.path)?;
            ensure!(
                hash(q.document.as_bytes()) == q.sha256,
                "Invalid planned question hash for {}",
                q.path
            );
            if !path.try_exists()?
                && let Err(error) = crate::workspace::atomic_create(&path, q.document.as_bytes())
                && !path.try_exists()?
            {
                return Err(error);
            }
            ensure!(
                workspace.read(&q.path)?.as_bytes() == q.document.as_bytes(),
                "Question content differs at {}. Preserve the edited file outside the Vault, then move it away from its planned path or restore its exact original bytes. Run /recover-questions to verify or recreate the planned note.",
                q.path
            );
        }
        boundary(self.questions.len());
        if self.later_gate {
            ensure!(
                self.already_open.is_empty() && self.grounding.is_none(),
                "Cannot defer an existing or grounding question"
            );
            for q in self.questions {
                s.later_gate_questions.insert(q.path.clone(), q.sha256);
                s.questions.push(Question {
                    path: q.path,
                    question: q.question,
                    answer: None,
                    resolved: false,
                    withdrawn: false,
                });
            }
            s.status = Status::Running;
            return Ok(());
        }
        for path in &self.already_open {
            s.later_gate_questions.remove(path);
        }
        if self.questions.is_empty() {
            updates.push(Event::Notice(format!(
                msg!(fmt progress.already_open),
                self.already_open.join(", ")
            )));
            if !s.clarification_round.is_empty() {
                for path in self.already_open {
                    if !s.clarification_round.contains(&path) {
                        s.clarification_round.push(path);
                    }
                }
            }
        } else {
            s.round_answer_receipts
                .retain(|r| self.already_open.contains(&r.path));
            s.clarification_round = self.already_open;
        }
        for PlannedQuestion {
            path,
            question,
            notice,
            ..
        } in self.questions
        {
            s.clarification_round.push(path.clone());
            s.questions.push(Question {
                path,
                question,
                answer: None,
                resolved: false,
                withdrawn: false,
            });
            updates.push(Event::Notice(notice));
        }
        s.status = Status::WaitingClarification;
        Ok(())
    }
}

pub(crate) fn protect_question_intent(store: &Store, s: &Session) -> Result<()> {
    ensure!(
        QuestionIntent::pending(store, s)?.is_none(),
        "This operation has a saved question plan. Preserve any conflicting edit and use /recover-questions."
    );
    Ok(())
}
pub fn recover_questions(
    workspace: &Workspace,
    store: &Store,
    s: &mut Session,
    events: &UnboundedSender<Event>,
) -> Result<()> {
    let plan = QuestionIntent::pending(store, s)?.context("No saved question plan to recover")?;
    plan.finish(workspace, store, s, events, |_| {})
}

pub struct Runtime {
    pub workspace: Workspace,
    config: Config,
    pub store: Store,
    provider: Provider,
    mcp: Mcp,
    limits: crate::budget::Limits,
    global_approvals: GlobalApprovals,
    interactive_chat: bool,
    #[cfg(test)]
    interrupt_ask_after_files: Option<usize>,
}
impl Runtime {
    pub async fn open(workspace: Workspace, config: Config) -> Result<Self> {
        let limits = config.interactive_limits();
        Self::open_with_limits(workspace, config, limits).await
    }
    pub async fn open_chat(workspace: Workspace, config: Config) -> Result<Self> {
        let mut runtime = Self::open(workspace, config).await?;
        runtime.interactive_chat = true;
        Ok(runtime)
    }
    pub(crate) async fn open_for_evaluation(
        workspace: Workspace,
        config: Config,
        max_requests: Option<u64>,
    ) -> Result<Self> {
        let mut limits = config.interactive_limits();
        limits.max_requests = max_requests;
        let mut runtime = Self::open_with_limits(workspace, config, limits).await?;
        runtime.global_approvals = GlobalApprovals::disabled();
        Ok(runtime)
    }
    async fn open_with_limits(
        workspace: Workspace,
        config: Config,
        limits: crate::budget::Limits,
    ) -> Result<Self> {
        let database = workspace.path(".pm-agent/runtime.sqlite3")?;
        let store = Store::open(&database).with_context(|| {
            format!("Cannot open session storage\nPath: {}", database.display())
        })?;
        let provider = Provider::new(config.active()?.clone())
            .with_context(|| format!("Cannot initialize provider profile: {}", config.provider))?;
        let mcp = Mcp::connect(&config.mcp)
            .await
            .context("Cannot initialize configured MCP tools")?;
        Ok(Self {
            workspace,
            config,
            store,
            provider,
            mcp,
            limits,
            global_approvals: GlobalApprovals::default(),
            interactive_chat: false,
            #[cfg(test)]
            interrupt_ask_after_files: None,
        })
    }
    pub fn set_global_approval_path(&mut self, path: std::path::PathBuf) {
        self.global_approvals = GlobalApprovals::at(path);
    }
    pub fn save(&self, s: &Session) -> Result<()> {
        self.store.save(&s.id, s).with_context(|| {
            format!(
                "Cannot save session {}\nPath: {}",
                s.id,
                self.workspace
                    .root
                    .join(".pm-agent/runtime.sqlite3")
                    .display()
            )
        })
    }
    fn provider_changed(&self, s: &Session) -> Result<bool> {
        let active = self.config.active()?;
        Ok(match &s.provider_identity {
            Some(identity) => *identity != replay::identity(active),
            None => !replay::legacy_matches(&s.provider_fingerprint, active)?,
        })
    }

    fn check_provider(&self, s: &Session) -> Result<()> {
        s.check_provider_transfer(&self.config)?;
        if self.provider_changed(s)? {
            replay::encode(
                &s.history,
                &self.config.active()?.protocol,
                !s.pending.is_empty(),
            )
            .context("Saved conversation cannot continue with the configured provider")?;
        }
        Ok(())
    }

    pub fn input(&self, s: &mut Session, input: &str) -> Result<()> {
        self.input_with_images(s, input, &[])
    }
    pub fn input_with_images(
        &self,
        s: &mut Session,
        input: &str,
        images: &[crate::chat_images::Image],
    ) -> Result<()> {
        self.input_with_skills(s, input, images, &[])
    }
    pub fn input_with_skills(
        &self,
        s: &mut Session,
        input: &str,
        images: &[crate::chat_images::Image],
        skills: &[String],
    ) -> Result<()> {
        self.refresh_questions(s)?;
        self.accept_input(s, input, None, images, skills)
    }
    pub fn answer(&self, s: &mut Session, id: &str, input: &str) -> Result<()> {
        self.answer_with_images(s, id, input, &[])
    }
    pub fn answer_with_images(
        &self,
        s: &mut Session,
        id: &str,
        input: &str,
        images: &[crate::chat_images::Image],
    ) -> Result<()> {
        self.refresh_questions(s)?;
        ensure!(
            !matches!(
                s.status,
                Status::WaitingApproval | Status::WaitingDraftReview | Status::NeedsReconciliation
            ),
            "Handle the pending tool before answering"
        );
        let records = crate::records::Records::load(&self.workspace)?;
        let d = records
            .active
            .iter()
            .find(|d| d.path == id || d.id.as_deref() == Some(id))
            .context("Question ID or exact path not found")?;
        ensure!(
            s.answer_option(&records, d).is_some(),
            "Question is no longer answerable in this session"
        );
        let path = d.path.clone();
        if !s.questions.iter().any(|q| q.path == path) {
            ensure!(
                d.kind == "question"
                    && d.metadata.get("clarification_schema").is_some()
                    && d.metadata["workflow_status"] == "open",
                "Expected an open scoped question"
            );
            ensure!(
                d.metadata["session_id"].is_null() || d.metadata["session_id"] == s.id,
                "Resume this question's originating session before answering"
            );
            s.questions.push(Question {
                path: path.clone(),
                question: d.title.clone(),
                answer: None,
                resolved: false,
                withdrawn: false,
            });
        }
        ensure!(
            s.questions
                .iter()
                .find(|q| q.path == path)
                .unwrap()
                .is_pending(),
            "Question is no longer open"
        );
        self.accept_input(s, input, Some(&path), images, &[])
    }
    pub(crate) fn chat_instruction(
        &self,
        s: &mut Session,
        input: &str,
        images: &[crate::chat_images::Image],
    ) -> Result<()> {
        self.accept_input(s, input, None, images, &[])
    }
    pub fn continue_independent(&self, s: &mut Session) -> Result<()> {
        s.require_withdrawal_recovery()?;
        s.reconcile_round_answer(&self.workspace, &self.store)?;
        ensure!(
            s.status == Status::WaitingClarification && s.pending.is_empty(),
            "No clarification pause to continue"
        );
        self.check_provider(s)?;
        self.refresh_questions(s)?;
        if s.scheduled_revision() && s.operation.as_ref().is_some_and(|op| op.pause.is_some()) {
            s.decision_dispatch = true;
            s.status = Status::Ready;
            return self.save(s);
        }
        let paths = s
            .questions
            .iter()
            .filter(|q| q.is_pending())
            .map(|q| q.path.as_str())
            .collect();
        let scopes = clarification::execution::current_targets(&self.workspace, &s.id, &paths)?;
        let resume_risk = scopes.is_empty() && s.has_reviewed_risk_update(&self.workspace);
        let sizing = if resume_risk { "" } else { ESTIMATE_SCOPE };
        let instruction = if scopes.iter().any(|s| s["kind"] == "case_design") {
            format!(
                include_str!("../resources/prompts/task/continue-cases.md"),
                scopes = serde_json::to_string(&scopes)?
            )
        } else if resume_risk {
            include_str!("../resources/prompts/task/continue-risk.md").to_owned()
        } else if scopes.is_empty()
            && self.interactive_chat
            && let Some(pair) = self.first_discussions(s)?.first()
        {
            format!(
                include_str!("../resources/prompts/task/continue-discussion.md"),
                target = pair.target,
                brd = pair.brd
            )
        } else if scopes.is_empty() {
            include_str!("../resources/prompts/task/continue-revision.md").to_owned()
        } else {
            format!(
                include_str!("../resources/prompts/task/continue-design.md"),
                scopes = serde_json::to_string(&scopes)?
            )
        };
        s.workflow_continue = self.interactive_chat;
        s.history.push(json!({"role":"user","content":format!(include_str!("../resources/prompts/task/continue.md"), instruction = instruction, sizing = sizing)}));
        s.status = Status::Ready;
        self.save(s)
    }
    fn refresh_questions(&self, s: &mut Session) -> Result<()> {
        s.require_withdrawal_recovery()?;
        s.reconcile_round_answer(&self.workspace, &self.store)?;
        s.refresh_questions(&self.workspace)
    }
    fn accept_input(
        &self,
        s: &mut Session,
        input: &str,
        target: Option<&str>,
        images: &[crate::chat_images::Image],
        explicit: &[String],
    ) -> Result<()> {
        s.require_withdrawal_recovery()?;
        s.reconcile_round_answer(&self.workspace, &self.store)?;
        self.check_provider(s)?;
        ensure!(
            !input.trim().is_empty() || !images.is_empty(),
            "Input cannot be empty"
        );
        ensure!(
            s.status != Status::LimitReached || s.pending.is_empty(),
            "Limit-paused tools are pending; review limits and use /continue before sending another message"
        );
        ensure!(
            !matches!(
                s.status,
                Status::WaitingApproval | Status::WaitingDraftReview | Status::NeedsReconciliation
            ),
            "Handle the pending tool before sending a message"
        );
        // A new objective cannot inherit a pending execution or its authority.
        ensure!(
            target.is_some() || s.pending.is_empty(),
            "Finish or discard pending tools before sending another message"
        );
        let mut rewind_context = RewindContext::capture(s);
        rewind_context.clarification_answer = Some(target.is_some());
        let mut selected = if target.is_some() {
            s.selected_skills.clone()
        } else {
            // Rewind restores the selections in force before the edited text.
            // CLI flags belong to that checkpoint. Leading tokens are re-parsed.
            let restoring = s
                .rewound_from
                .as_ref()
                .is_some_and(|origin| origin.history_index == s.history.len());
            if !restoring && rewind_context.goal.is_none() {
                rewind_context.skills.clear();
            }
            for name in explicit {
                if !rewind_context.skills.contains(name) {
                    rewind_context.skills.push(name.clone());
                }
            }
            rewind_context.skills.clone()
        };
        if target.is_none() {
            for name in skills::requested(input)? {
                if !selected.contains(&name) {
                    selected.push(name);
                }
            }
            if !selected.is_empty() {
                Catalog::activate(&self.workspace, &selected)?;
            }
        }
        let images = crate::chat_images::save(&self.workspace, images)?;
        s.selected_skills = selected;
        let content = if let Some(target) = target {
            let descriptors = crate::chat_images::source_descriptors(&images);
            let captured = format!("{input}{descriptors}");
            let q = s
                .questions
                .iter_mut()
                .find(|q| q.path == target && q.is_pending())
                .context("Missing pending question")?;
            let d = crate::records::read(&self.workspace, &q.path)?;
            if d.metadata["answer_path"].is_string()
                && clarification::answer(&self.workspace, &d).is_ok()
            {
                ensure!(
                    clarification::existing_answer_source(&self.workspace, &d, &s.id, &captured)
                        .is_some(),
                    "Review this correction in Chat with /answer QUESTION-ID TEXT"
                );
            }
            let content = format!(
                include_str!("../resources/prompts/task/reply.md"),
                input = input,
                target = target,
                descriptors = descriptors
            );
            s.remember_reply(
                &self.workspace,
                &d,
                crate::chat_images::message(content, &images),
            )?;
            s.resume_delegation();
            // An answer takes precedence over an idle workflow proposal.
            // No save exists to archive. Recompute scope after publication.
            if s.scheduled_revision()
                && s.pending.is_empty()
                && s.draft_preview.is_none()
                && s.operation.as_ref().is_some_and(|op| op.pause.is_some())
                && s.draft_saves(&self.workspace, s.operation.as_ref().unwrap().start, &[])?
                    .is_empty()
            {
                s.operation = None;
            }
            s.status = Status::Ready;
            s.error = None;
            return self.save(s);
        } else {
            input.to_owned()
        };
        if s.status == Status::Completed {
            s.excluded_questions.clear();
        }
        s.begin_chat_task(input, &self.workspace)?;
        s.rewind_contexts.insert(s.history.len(), rewind_context);
        s.history
            .push(crate::chat_images::message(content, &images));
        s.status = Status::Ready;
        s.error = None;
        self.save(s)
    }
    pub fn decision(&self, s: &mut Session, approve: bool) -> Result<()> {
        let call = s
            .pending
            .first()
            .context("No call awaiting approval")?
            .clone();
        self.decide_approval(
            s,
            &call,
            if approve {
                Decision::Once
            } else {
                Decision::Deny
            },
        )
        .map(|_| ())
    }
    // A clean stop before dispatch returns the selected preview to its
    // operator. Never rearm a started, uncertain or completed write.
    fn restore_unstarted_preview(&self, s: &mut Session) -> Result<()> {
        if (matches!(
            s.status,
            Status::Failed | Status::Cancelled | Status::LimitReached
        ) || (s.status == Status::Ready && !s.decision_dispatch))
            && s.selection().is_some()
            && let Some(preview) = s.draft_preview.as_mut()
            && let [call] = s.pending.as_slice()
            && call.name == "write_draft"
            && self.store.call_result(&s.id, call.local_id())?.is_none()
        {
            preview.confirmed_at = None;
            s.decision_dispatch = false;
            s.status = Status::WaitingDraftReview;
        }
        Ok(())
    }

    pub fn confirm_draft(&self, s: &mut Session, preview_id: &str) -> Result<()> {
        self.check_provider(s)?;
        if s.status == Status::LimitReached {
            self.restore_unstarted_preview(s)?;
        }
        let preview = s
            .draft_preview
            .as_ref()
            .filter(|preview| s.status == Status::WaitingDraftReview && preview.id == preview_id)
            .context("Draft preview changed or is unavailable; review the current preview")?;
        let call = s
            .pending
            .first()
            .context("Missing pending draft tool call")?;
        let args: Value = serde_json::from_str(&call.arguments)?;
        if let Some(selection) = s.selection() {
            selection.check_write(&self.workspace, s, &args)?;
            ensure!(
                matches!(
                    selection.assess(&self.workspace, &args),
                    Readiness::DraftDependenciesChecked
                ),
                "Draft dependencies changed. Discard this preview."
            );
        }
        let observation = s
            .draft_reviews
            .iter()
            .rev()
            .find(|r| r.local_id() == call.local_id())
            .context("Missing draft review")?;
        self.verify_reviewed_draft(s, call, &observation.packet)?;
        if s.selection().is_some()
            || preview.scoped_prd
            || args["content"].as_str().is_some_and(|v| {
                parse_note(v).is_ok_and(|(m, _)| m.get("capacity_source").is_some())
            })
        {
            preview
                .ensure_current(self, call, &args, s)
                .context("Draft preview is stale; discard it and request a new review")?;
        }
        if s.selection().is_some() {
            self.validate_selected_guidance(s)?;
            // The reported-token guard also covers pending tools. Fail before
            // accepting confirmation, even when the write needs no new sample.
            if let Some(reason) = crate::budget::blocked(&self.limits, s.request_ledger.as_ref()) {
                bail!(
                    "{reason} Preview remains unconfirmed. Review the budget and explicitly confirm the same preview after restoring capacity."
                );
            }
        }
        s.decision_dispatch = s.selection().is_some();
        s.draft_preview.as_mut().unwrap().confirmed_at = Some(chrono::Utc::now().to_rfc3339());
        s.status = Status::Ready;
        s.error = None;
        // A selected confirmation belongs to this dispatch only. Until run
        // starts, a restart must still show the unconfirmed preview.
        if s.decision_dispatch {
            Ok(())
        } else {
            self.save(s)
        }
    }
    fn approval_grant(&self, call: &Call) -> Result<Grant> {
        let args: Value = serde_json::from_str(&call.arguments)?;
        ensure!(
            tools::requires_approval(&call.name, &args),
            "This tool does not require approval"
        );
        let builtins = tools::specs();
        let spec = builtins
            .iter()
            .chain(self.mcp.specs())
            .find(|spec| spec.name == call.name)
            .context("Pending tool is no longer available")?;
        tools::validate_arguments(&spec.parameters, &args)?;
        if call.name == "pm" {
            Grant::pm(tools::string(&args, "command")?, spec)
        } else {
            let (server, tool) = self
                .mcp
                .route(&call.name)
                .context("Pending MCP tool is no longer available")?;
            Grant::mcp(&call.name, server, tool, &self.config.mcp[server], spec)
        }
    }
    pub fn decide_approval(
        &self,
        s: &mut Session,
        expected: &Call,
        decision: Decision,
    ) -> Result<Option<String>> {
        if decision == Decision::Deny {
            crate::approval::deny(&self.workspace, &self.store, s, expected)?;
            return Ok(None);
        }
        self.check_provider(s)?;
        ensure!(
            s.status == Status::WaitingApproval,
            "No call awaiting approval"
        );
        ensure!(
            s.pending.first() == Some(expected),
            "Pending tool changed; review the current approval request"
        );
        let grant = self.approval_grant(expected)?;
        if s.pending_approval
            .as_ref()
            .is_some_and(|pending| pending != &grant)
        {
            s.pending_approval = Some(grant);
            s.error =
                Some("Tool configuration or schema changed; review the pending tool again.".into());
            self.save(s)?;
            return Ok(None);
        }
        match decision {
            Decision::Conversation => {
                if !s.tool_approvals.contains(&grant) {
                    s.tool_approvals.push(grant.clone());
                }
            }
            Decision::Always => self.global_approvals.allow(&grant)?,
            Decision::Deny => unreachable!(),
            Decision::Once => {}
        }
        s.approval_decisions.push(crate::approval::Record {
            call_id: expected.id.clone(),
            execution_id: expected.execution_id.clone(),
            decision,
            grant: Some(grant),
            at: chrono::Utc::now().to_rfc3339(),
        });
        s.pending_approval = None;
        s.error = None;
        if decision != Decision::Deny {
            s.status = Status::Ready;
        }
        self.save(s)?;
        self.write_run(s)?;
        Ok((decision != Decision::Deny).then(|| expected.local_id().to_owned()))
    }
    pub fn reconcile(&self, s: &mut Session, observed_result: &str) -> Result<()> {
        protect_question_intent(&self.store, s)?;
        if s.discard_after_reconcile.is_some() {
            return crate::approval::reconcile_before_discard(
                &self.workspace,
                &self.store,
                s,
                observed_result,
            );
        }
        ensure!(
            s.status == Status::NeedsReconciliation,
            "No unknown operation awaiting reconciliation"
        );
        let call = s.pending.first().context("No pending tool to reconcile")?;
        ensure!(
            self.store
                .call_result_for(&s.id, call)?
                .is_some_and(|(state, _)| state == "started"),
            "Missing started tool receipt"
        );
        let result = crate::approval::observed_tool_outcome(&s.id, observed_result)?;
        let mut next = s.clone();
        next.pending.remove(0);
        self.provider.append_tool(&mut next.history, call, &result);
        next.draft_preview = None;
        next.status = Status::Ready;
        self.store.finish_call_with_session(
            &s.id,
            call.local_id(),
            "reconciled",
            &result,
            &next,
        )?;
        *s = next;
        Ok(())
    }
    pub async fn run(
        &self,
        s: &mut Session,
        approved_call: Option<String>,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        self.run_with_turn(s, approved_call, events, cancel, &Turn::default())
            .await
    }

    pub async fn run_with_turn(
        &self,
        s: &mut Session,
        approved_call: Option<String>,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
        turn: &Turn,
    ) -> Result<()> {
        turn.claim()?;
        let result = self
            .run_controlled(s, approved_call, events, cancel, turn)
            .await;
        turn.close();
        result
    }

    async fn run_controlled(
        &self,
        s: &mut Session,
        mut approved_call: Option<String>,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
        turn: &Turn,
    ) -> Result<()> {
        self.check_provider(s)?;
        self.refresh_questions(s)?;
        ensure!(
            matches!(s.status, Status::Ready | Status::Running),
            "This session is paused; answer, approve or reconcile its pending item first"
        );
        // Older limit pauses could persist a confirmation without dispatch.
        // Continue can recover the preview, never the one-shot permission.
        self.restore_unstarted_preview(s)?;
        if s.status == Status::WaitingDraftReview {
            return self.save(s);
        }
        s.workflow_continue &= self.interactive_chat;
        s.start_task_turn(&self.workspace)?;
        s.status = Status::Running;
        s.error = None;
        s.provider_destination = Some(crate::config::canonical_provider_endpoint(
            &self.config.active()?.base_url,
        )?);
        s.confirmed_transfer = None;
        self.save(s)?;
        let _ = events.send(Event::Execution(s.status));
        if let Some(correction) = s.deferred_steering.take() {
            let feedback = self.apply_steering(s, correction, events)?;
            let _ = events.send(Event::Steering(feedback));
            approved_call = None;
        }
        while s.status == Status::Running {
            let steering = turn.signal();
            if let Err(e) = self
                .run_loop(s, approved_call.take(), events, cancel, &steering)
                .await
            {
                let diagnostic = crate::diagnostics::format_error(&e);
                s.error = Some(diagnostic.clone());
                if s.status != Status::NeedsReconciliation {
                    s.status = if cancel.is_cancelled() {
                        if let Some(preview) = &mut s.draft_preview {
                            preview.confirmed_at = None;
                        }
                        Status::Cancelled
                    } else {
                        Status::Failed
                    };
                }
                self.restore_unstarted_preview(s)?;
                if let Some(call) = s.pending.first() {
                    let _ = events.send(Event::Tool {
                        call: call.clone(),
                        state: ToolState::Stopped(s.status),
                        result: None,
                    });
                }
                let _ = events.send(Event::Notice(format!("{:?}: {}", s.status, diagnostic)));
            }
            let Some(correction) = turn.take_or_close() else {
                break;
            };
            let feedback = self.apply_steering(s, correction, events)?;
            if !matches!(
                s.status,
                Status::Running
                    | Status::Completed
                    | Status::WaitingApproval
                    | Status::WaitingDraftReview
            ) {
                turn.close();
                let _ = events.send(Event::Steering(feedback));
                break;
            }
            s.status = Status::Running;
            turn.resume();
            let _ = events.send(Event::Steering(feedback));
        }
        let goal_completed = self.finish_task_turn(s, events);
        self.save(s)?;
        self.write_run(s).with_context(|| {
            format!(
                "Cannot write execution record for session {}\nVault: {}",
                s.id,
                self.workspace.root.display()
            )
        })?;
        if goal_completed {
            let _ = events.send(Event::Notice(msg!(progress.goal_completed).into()));
        }
        // Show verified state after streaming, even if the author described an old stage.
        for notice in s.clarification_notices(&self.workspace) {
            let _ = events.send(Event::Notice(notice));
        }
        let _ = events.send(Event::Execution(s.status));
        Ok(())
    }

    fn apply_steering(
        &self,
        s: &mut Session,
        mut correction: Correction,
        events: &UnboundedSender<Event>,
    ) -> Result<Feedback> {
        // Accepted provider completions need one output per tool call in either protocol.
        let saved = s
            .pending
            .iter()
            .map(|call| s.pending_receipt(&self.store, call))
            .collect::<Result<Vec<_>>>()?;
        if s.status == Status::NeedsReconciliation
            || saved
                .iter()
                .flatten()
                .any(|(state, _)| !matches!(state.as_str(), "completed" | "reconciled"))
        {
            s.status = Status::NeedsReconciliation;
            if let Some(preview) = s.draft_preview.take() {
                correction.superseded_preview = Some(preview.id);
            }
            s.pending_approval = None;
            let event = Feedback::Deferred {
                correction_id: correction.id.clone(),
                turn_id: correction.turn_id.clone(),
            };
            s.deferred_steering = Some(correction);
            self.save(s)?;
            return Ok(event);
        }

        // Superseding a scoped action does not release its parent for authoring.
        if let Some(plan) = &mut s.delegation {
            plan.aside = true;
        }
        let parent = s.chat_objective;
        if s.selection().is_some() {
            s.chat_objective = None;
        }
        s.archive_selection();
        if s.delegation.is_some() {
            s.chat_objective = parent;
        }
        let digest = hash(correction.text.as_bytes());
        let superseded_preview = s
            .draft_preview
            .take()
            .map(|preview| preview.id)
            .or(correction.superseded_preview);
        s.pending_approval = None;
        s.last_output.clear();
        let mut superseded_calls = vec![];
        let mut superseded_execution_ids = vec![];
        let mut updates = vec![];
        for (call, saved) in s.pending.drain(..).zip(saved) {
            let (state, output) = if let Some((_, output)) = saved {
                (ToolState::ResultRecorded, output.unwrap_or_default())
            } else {
                superseded_calls.push(call.id.clone());
                if let Some(id) = &call.execution_id {
                    superseded_execution_ids.push(id.clone());
                }
                (
                    ToolState::Superseded,
                    json!({"status":"superseded_by_correction","correction_id":correction.id})
                        .to_string(),
                )
            };
            self.provider.append_tool(&mut s.history, &call, &output);
            updates.push(Event::Tool {
                call,
                state,
                result: Some(output),
            });
        }
        let history_index = s.history.len();
        s.rewind_contexts
            .insert(history_index, RewindContext::capture(s));
        s.history.push(crate::chat_images::message(
            format!("{STEERING_HISTORY_INTRO}{}", correction.text,),
            &[],
        ));
        let receipt = Receipt {
            correction_id: correction.id,
            turn_id: correction.turn_id,
            received_at: correction.received_at,
            history_index: Some(history_index),
            source: None,
            sha256: digest,
            requests_before_correction: s
                .request_ledger
                .as_ref()
                .map_or(0, |ledger| ledger.requests.len()),
            superseded_calls,
            superseded_execution_ids,
            superseded_preview,
        };
        s.steering.push(receipt.clone());
        if matches!(
            s.status,
            Status::Completed | Status::WaitingApproval | Status::WaitingDraftReview
        ) {
            s.status = Status::Running;
            s.error = None;
        }
        self.save(s)?;
        for event in updates {
            let _ = events.send(event);
        }
        Ok(Feedback::Applied { receipt })
    }
    async fn run_loop(
        &self,
        s: &mut Session,
        mut approved: Option<String>,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
        steering: &CancellationToken,
    ) -> Result<()> {
        if steering.is_cancelled() {
            return Ok(());
        }
        if self.pause_for_limit(s, events)? {
            return Ok(());
        }
        let record_tool = |history: &mut Vec<Value>, call: &Call, result: &str| {
            self.provider.append_tool(history, call, result);
            let _ = events.send(Event::Tool {
                call: call.clone(),
                state: ToolState::ResultRecorded,
                result: Some(result.into()),
            });
        };
        let reject_question_round =
            |s: &mut Session, call: &Call, error: &anyhow::Error| -> Result<()> {
                let message = format!("{error:#}");
                let _ = events.send(Event::Notice(message.clone()));
                let receipt = json!({"status":"invalid_question_scope","error":message});
                record_tool(&mut s.history, call, &receipt.to_string());
                s.pending.remove(0);
                for later in s.pending.drain(..) {
                    record_tool(
                        &mut s.history,
                        &later,
                        r#"{"status":"blocked_by_clarification"}"#,
                    );
                }
                self.save(s)
            };
        let _ = events.send(Event::Progress {
            phase: Phase::PreparingConversation,
            message: msg!(progress.preparing).into(),
        });
        if let Some(selection) = s.selection()
            && s.exhausted()
            && s.pending.is_empty()
        {
            selection.verify(&self.workspace, s)?;
            s.status = Status::Completed;
            return Ok(());
        }
        let mut context = step_context::AuthorContext::default();
        let mut discovery = std::collections::BTreeSet::new();
        let mut plan_attempts = std::collections::BTreeSet::new();
        'author: loop {
            if cancel.is_cancelled() {
                bail!("Cancelled");
            }
            if steering.is_cancelled() {
                return Ok(());
            }
            if self.pause_for_limit(s, events)? {
                return Ok(());
            }
            let pending = if s.pending.is_empty() {
                None
            } else {
                Some(context.guidance(self, s, events)?)
            };
            // Only an existing delegation enters this guard. A duplicate
            // create is rejected by task_control and supplies no new evidence.
            let plan_batch = s.delegation.as_ref().is_some_and(|p| !p.aside)
                && s.selection().is_none()
                && !s.pending.is_empty()
                && s.pending.iter().all(|c| {
                    matches!(c.name.as_str(), "create_task" | "update_task")
                        || Session::task_read(&c.name)
                });
            let mut plan_reads = vec![];
            let batch_start = s.history.len();
            let mut reads = Vec::new();
            let mut attempted_decision_write = false;
            let mut phase_changed = false;
            while !s.pending.is_empty() {
                ensure!(!cancel.is_cancelled(), "Cancelled before the next tool");
                if steering.is_cancelled() {
                    return Ok(());
                }
                if let Some(selection) = s.selection() {
                    selection.verify(&self.workspace, s)?;
                    attempted_decision_write = s.pending[0].name == "write_draft";
                    ensure!(
                        !attempted_decision_write || s.pending.len() == 1,
                        "Submit a single draft write as the final call"
                    );
                }
                let mut call = s.pending[0].clone();
                let _ = events.send(Event::Tool {
                    call: call.clone(),
                    state: ToolState::Requested,
                    result: None,
                });
                ensure!(
                    call.arguments.len() <= 64 * 1024,
                    "Tool arguments exceed 64 KiB; split the operation into reviewable documents"
                );
                let mut args: Value = serde_json::from_str(&call.arguments)
                    .context("Tool arguments are invalid JSON")?;
                if plan_batch && Session::task_read(&call.name) {
                    plan_reads.push((s.history.len(), call.name.clone(), args.clone()));
                }
                let guidance = pending.as_ref().context("Missing pending author context")?;
                if s.scheduled_revision()
                    && call.name == "ask_clarification"
                    && s.pending.iter().any(|c| c.name == "write_draft")
                {
                    let blocker = self.parallel_questions(s, &guidance.tools)?;
                    s.pending.retain(|c| {
                        if c.name != "ask_clarification" {
                            return true;
                        }
                        record_tool(
                            &mut s.history,
                            c,
                            r#"{"status":"outside_selected_operation","question_created":false}"#,
                        );
                        false
                    });
                    if let Some(stop) = blocker {
                        for skipped in s.pending.drain(..) {
                            record_tool(
                                &mut s.history,
                                &skipped,
                                r#"{"status":"blocked_by_clarification"}"#,
                            );
                        }
                        s.pause_for_readiness(stop, events);
                        return Ok(());
                    }
                    self.save(s)?;
                    continue;
                }
                if s.selection().is_some() && !attempted_decision_write {
                    reads.push((call.name.clone(), args.clone()));
                }
                let system = &guidance.review_basis();
                let spec = guidance
                    .tools
                    .iter()
                    .find(|t| t.name == call.name)
                    .with_context(|| format!("Unknown tool requested: {}", call.name))?;
                if let Err(e) = tools::validate_arguments(&spec.parameters, &args) {
                    record_tool(
                        &mut s.history,
                        &call,
                        &json!({"error":e.to_string()}).to_string(),
                    );
                    s.pending.remove(0);
                    self.save(s)?;
                    continue;
                }
                // A crash after dispatch never silently repeats a potentially completed operation.
                if let Some((status, result)) = s.pending_receipt(&self.store, &call)? {
                    if matches!(status.as_str(), "completed" | "reconciled") {
                        record_tool(&mut s.history, &call, &result.unwrap_or_default());
                        s.pending.remove(0);
                        s.draft_preview = None;
                        self.save(s)?;
                        continue;
                    }
                    if let Some(plan) =
                        QuestionIntent::from_receipt(&call, &status, result.as_deref())?
                    {
                        self.finish_questions(s, plan, events)?;
                        if s.status == Status::Running {
                            continue;
                        }
                        return Ok(());
                    }
                    s.status = Status::NeedsReconciliation;
                    self.save(s)?;
                    let _ = events.send(Event::Notice(format!(
                        msg!(fmt progress.reconcile),
                        call.name
                    )));
                    return Ok(());
                }
                // Check the execution ledger first. An aside may read context,
                // but a provider cannot use it to advance or replace the task.
                if !s.available_during_task(&call.name) {
                    record_tool(&mut s.history, &call, r#"{"status":"task_suspended"}"#);
                    s.pending.remove(0);
                    self.save(s)?;
                    continue;
                }
                if call.name == "write_draft"
                    && s.draft_preview.is_none()
                    && let Some(prior) = s
                        .draft_reviews
                        .iter()
                        .rev()
                        .find(|r| r.local_id() == call.local_id())
                {
                    for (path, pin) in prior.packet.pins() {
                        ensure!(
                            crate::sources::citation_digest(&self.workspace, path)? == *pin,
                            "Review source changed. Restore it or discard pending and re-plan."
                        );
                    }
                }
                let mut gate = None;
                let mut revision_feedback = None;
                let mut provisional_identity = None;
                ensure!(
                    !attempted_decision_write || !estimate_command(&args),
                    "A decision draft cannot execute an estimate command"
                );
                if call.name == "write_draft" && estimate_command(&args) {
                    if self.interactive_chat {
                        match s.estimate_packet(&self.workspace, &args) {
                            Ok(packet) => {
                                provisional_identity = Some((packet.path, "delivery_plan".into()))
                            }
                            Err(e) => gate = Some(json!({"error":e.to_string()})),
                        }
                    } else {
                        gate = Some(json!({"error":"Interactive draft review required"}));
                    }
                } else if call.name == "write_draft" {
                    // Freeze the exact expansion before gates, preview or dispatch. Preserve the original wire history.
                    let has_refs = args["citations"]
                        .as_array()
                        .is_some_and(|c| c.iter().any(|pin| pin.get("source_ref").is_some()));
                    if let Err(error) = s.resolve_pins(&self.workspace, &mut args).and_then(|()| {
                        ensure!(
                            !has_refs || serde_json::to_vec(&args)?.len() <= 64 * 1024,
                            "Expanded draft exceeds 64 KiB"
                        );
                        Ok(())
                    }) {
                        record_tool(
                            &mut s.history,
                            &call,
                            &json!({"error":error.to_string()}).to_string(),
                        );
                        s.pending.remove(0);
                        s.draft_preview = None;
                        self.save(s)?;
                        continue;
                    }
                    if has_refs {
                        call.arguments = serde_json::to_string(&args)?;
                        s.pending[0] = call.clone();
                        self.save(s)?;
                    }
                    let path = tools::string(&args, "path")?;
                    if let Some(selection) = s.selection() {
                        selection.check_write(&self.workspace, s, &args)?;
                        let assessment = selection.assess(&self.workspace, &args);
                        if !matches!(assessment, Readiness::DraftDependenciesChecked) {
                            ensure!(
                                s.draft_preview.is_none(),
                                "Draft dependencies changed. Discard this preview."
                            );
                            s.pause_decision(&call, record_tool, assessment, events);
                            return Ok(());
                        }
                    }
                    if s.goal.as_ref().is_some_and(|goal| !goal.allows_draft(path)) {
                        record_tool(&mut s.history, &call, &json!({"status":"blocked_by_goal_scope","error":"Draft path is outside the active task goal","path":path}).to_string());
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    let content = tools::string(&args, "content")?;
                    if !self.interactive_chat
                        && parse_note(content)
                            .is_ok_and(|(m, _)| m.get("capacity_source").is_some())
                    {
                        record_tool(&mut s.history,&call,&json!({"error":"Interactive draft review required for conditional capacity"}).to_string());
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    let citations = args["citations"].as_array().context("Missing citations")?;
                    // Scope and source_ref expansion precede repair hints. Reopening an
                    // existing preview only revalidates its original packet below.
                    let parsed = parse_note(content);
                    if let Ok((meta, _)) = &parsed
                        && s.delegation
                            .as_ref()
                            .is_some_and(|p| p.protects_pbi(path, meta))
                    {
                        record_tool(
                            &mut s.history,
                            &call,
                            r#"{"error":"Coverage inputs are read-only. Keep the task scope."}"#,
                        );
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    if s.selection().is_none()
                        && s.draft_preview.is_none()
                        && let Ok((meta, _)) = &parsed
                        && let Some(feedback) =
                            source_refs::evidence_feedback(&self.workspace, &args, meta, None)
                                .unwrap_or_else(|error| Some(json!({"error":error.to_string()})))
                    {
                        record_tool(&mut s.history, &call, &feedback.to_string());
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    // Test the same persisted provenance as prepare_draft. Leave malformed
                    // input on the original diagnostic path; it cannot pass the writer.
                    let rendered = parsed
                        .and_then(|(m, body)| crate::workspace::sourced_note(m, &body, citations));
                    let blocked = clarification::blockers(
                        &self.workspace,
                        path,
                        Some(rendered.as_deref().unwrap_or(content)),
                        citations,
                    )?;
                    for b in &blocked {
                        if s.later_gate_questions.remove(&b.path).is_some()
                            && !s.clarification_round.contains(&b.path)
                        {
                            s.clarification_round.push(b.path.clone());
                        }
                        if !s.blocked_questions.contains(&b.path) {
                            s.blocked_questions.push(b.path.clone());
                        }
                    }
                    // A foreign hold belongs to its original session and takes
                    // precedence over this candidate's repair suggestions.
                    let local_scope = blocked.iter().all(|b| {
                        s.questions
                            .iter()
                            .any(|q| q.is_pending() && q.path == b.path)
                    });
                    if local_scope
                        && s.selection().is_none()
                        && s.draft_preview.is_none()
                        && let Ok(text) = &rendered
                        && let Some(feedback) =
                            source_refs::metadata_feedback(&self.workspace, &args, text)
                                .unwrap_or_else(|error| Some(json!({"error":error.to_string()})))
                    {
                        // Existing candidates must first pass the normal predecessor,
                        // effective-byte and review receipt checks below.
                        if args["expected_hash"].is_string() {
                            revision_feedback = Some(feedback);
                        } else {
                            record_tool(&mut s.history, &call, &feedback.to_string());
                            s.pending.remove(0);
                            self.save(s)?;
                            continue;
                        }
                    }
                    if !blocked.is_empty() {
                        let first_discussion = self.interactive_chat
                            && !self.workspace.path(path)?.exists()
                            && self
                                .first_discussions(s)?
                                .iter()
                                .any(|pair| pair.target == path);
                        // Re-entry is confined to a previously reviewed draft identity in
                        // this session, and to its own still-open questions.
                        if local_scope
                            && let Some(observation) = s.draft_reviews.iter().rev().find(|r| {
                                r.packet.path == path
                                    && r.outcome == Some(grounding::ReviewOutcome::HumanDecision)
                            })
                            && let Ok((meta, _)) = parse_note(&observation.packet.candidate)
                            && let (Some(id), Some(kind @ ("brd" | "plan"))) =
                                (meta["id"].as_str(), meta["type"].as_str())
                        {
                            provisional_identity = Some((id.to_owned(), kind.to_owned()));
                        }
                        // Review a new design only along a pinned lineage carrying these exact
                        // open decisions.
                        if provisional_identity.is_none()
                            && self.interactive_chat
                            && let Ok((m, _)) = parse_note(tools::string(&args, "content")?)
                            && let Some(kind) = m["type"].as_str()
                            && (first_discussion
                                || grounding::design_parent(kind).is_some()
                                || kind == "plan" && m.get("forecast_version").is_some()
                                || kind == "plan"
                                    && m["advisory_only"] == true
                                    && blocked.len() == 1
                                    && s.questions
                                        .iter()
                                        .any(|q| q.is_pending() && q.path == blocked[0].path)
                                || (grounding::standalone_discussion(&m, path)
                                    || grounding::discussion_pair(&m, path)
                                    || kind == "brd"
                                        && blocked.iter().all(|b| {
                                            crate::records::read(&self.workspace, &b.path)
                                                .is_ok_and(|q| {
                                                    s.pinned_sibling(&self.workspace, &q, citations)
                                                })
                                        })
                                    || (kind == "brd"
                                        && self.workspace.path(path)?.exists()
                                        && blocked.iter().all(|b| {
                                            crate::records::read(&self.workspace, &b.path)
                                                .is_ok_and(|q| {
                                                    q.metadata["affected_ids"]
                                                        .as_array()
                                                        .is_some_and(|ids| {
                                                            ids.len() == 2 && ids.contains(&m["id"])
                                                        })
                                                })
                                        })))
                                    && blocked.iter().all(|b| {
                                        s.questions
                                            .iter()
                                            .any(|q| q.is_pending() && q.path == b.path)
                                            && crate::records::read(&self.workspace, &b.path)
                                                .is_ok_and(|q| match s.held_reply(&q) {
                                                    Some(grilling::Hold::Deferred) => true,
                                                    Some(grilling::Hold::Ambiguous) => {
                                                        !grounding::standalone_discussion(&m, path)
                                                            || s.pinned_sibling(
                                                                &self.workspace,
                                                                &q,
                                                                citations,
                                                            )
                                                    }
                                                    None => {
                                                        grounding::standalone_discussion(&m, path)
                                                            && s.unanswered(&q)
                                                    }
                                                })
                                    }))
                            && let Some(id) = m["id"].as_str()
                        {
                            let identity = (id.to_owned(), kind.to_owned());
                            match self.scoped_packet(s, &args, &identity) {
                                Ok(_) => provisional_identity = Some(identity),
                                Err(error) if error.is::<grounding::MissingScopes>() => {
                                    gate = error
                                        .downcast_ref::<grounding::MissingScopes>()
                                        .map(|e| e.feedback(path));
                                }
                                Err(error) => {
                                    gate = Some(
                                        json!({"status":"blocked_by_clarification","questions":blocked,"reason":error.to_string()}),
                                    )
                                }
                            }
                        }
                        if provisional_identity.is_none() && gate.is_none() {
                            gate = Some(
                                json!({"status":"blocked_by_clarification","questions":blocked}),
                            );
                        }
                    }
                    for q in s.questions.iter().filter(|q| q.is_pending()) {
                        let (meta, _) = parse_note(&self.workspace.read(&q.path)?)?;
                        if meta.get("clarification_schema").is_none() {
                            gate = Some(
                                json!({"error":"Resolve the legacy session question before writing drafts; no explicit independence scope was recorded","path":q.path}),
                            );
                        }
                    }
                }
                if call.name.starts_with("mcp_")
                    && (s.has_pending_decision(&self.workspace)?
                        || clarification::has_open(&self.workspace)?)
                {
                    for entry in clarification::Snapshot::load(&self.workspace).entries {
                        if (!entry.blocked.is_empty() || entry.problem.is_some())
                            && !s.blocked_questions.contains(&entry.document.path)
                        {
                            s.blocked_questions.push(entry.document.path);
                        }
                    }
                    gate = Some(
                        json!({"error":"MCP scope cannot be established while clarification questions remain open. Use local source analysis or answer the questions first."}),
                    );
                }
                if let Some(gate) = gate {
                    ensure!(
                        s.selection().is_none() || s.draft_preview.is_none(),
                        "Selected preview blocked by changed prerequisites: {gate}"
                    );
                    record_tool(&mut s.history, &call, &gate.to_string());
                    s.pending.remove(0);
                    s.draft_preview = None;
                    self.save(s)?;
                    continue;
                }
                let mut grounding_receipt = None;
                let mut reviewed_write = None;
                let mut baseline = None;
                if let Some(preview) = &s.draft_preview {
                    let current = match preview.ensure_current(self, &call, &args, s) {
                        Ok(packet) => packet,
                        Err(error) if s.selection().is_some() => {
                            return Err(error.context("Selected preview inputs changed"));
                        }
                        Err(error) => {
                            let message = format!(
                                "Draft preview is stale. Reread the current inputs and generate a new preview. {}",
                                crate::diagnostics::format_error(&error)
                            );
                            record_tool(
                                &mut s.history,
                                &call,
                                &json!({"status":"draft_preview_stale","error":message})
                                    .to_string(),
                            );
                            s.pending.remove(0);
                            for later in s.pending.drain(..) {
                                record_tool(
                                    &mut s.history,
                                    &later,
                                    "{\"status\":\"blocked_by_stale_draft_preview\"}",
                                );
                            }
                            s.draft_preview = None;
                            s.status = Status::Failed;
                            s.error = Some(message.clone());
                            let _ = events.send(Event::Notice(message));
                            return Ok(());
                        }
                    };
                    reviewed_write = Some(current);
                    if preview.confirmed_at.is_none() {
                        s.status = Status::WaitingDraftReview;
                        return Ok(());
                    }
                    ensure!(!cancel.is_cancelled(), "Cancelled before draft write");
                    grounding_receipt = Some(preview.packet_sha256.clone());
                } else if call.name == "write_draft" {
                    let _ = events.send(Event::Progress {
                        phase: Phase::CheckingDraftEvidence,
                        message: format!(
                            msg!(fmt progress.checking),
                            tools::string(&args, "path")?
                        ),
                    });
                    let prepare = |s: &Session| match &provisional_identity {
                        Some(identity) => self.scoped_packet(s, &args, identity),
                        None => grounding::Packet::prepare(&self.workspace, &args),
                    };
                    let packet = match prepare(s) {
                        Ok(packet) => packet,
                        Err(error)
                            if s.draft_reviews
                                .iter()
                                .any(|r| r.local_id() == call.local_id()) =>
                        {
                            return Err(error.context("Review inputs changed. Restore them or discard pending and re-plan."));
                        }
                        Err(error) => {
                            let feedback = error
                                .downcast_ref::<grounding::MissingScopes>()
                                .map(|e| e.feedback(args["path"].as_str().unwrap_or_default()))
                                .unwrap_or_else(|| json!({"error":error.to_string()}));
                            record_tool(&mut s.history, &call, &feedback.to_string());
                            s.pending.remove(0);
                            self.save(s)?;
                            continue;
                        }
                    };
                    if args["expected_hash"] == packet.candidate_sha256
                        && parse_note(&packet.candidate)?.0["type"]
                            .as_str()
                            .is_some_and(crate::draft_lifecycle::versioned)
                    {
                        let verified =
                            s.reviewed_save(&self.workspace, &packet.path)
                                .is_some_and(|r| {
                                    r.candidate_sha256 == packet.candidate_sha256
                                        && grilling::adoption::current_pins(&self.workspace, r)
                                });
                        let status = if verified {
                            "draft_unchanged"
                        } else {
                            "draft_revalidation_required"
                        };
                        let mut result = json!({"status":status,"path":packet.path,"sha256":packet.candidate_sha256,"instruction":include_str!("../resources/prompts/task/unchanged.md")});
                        source_refs::report_readiness(
                            &self.workspace,
                            &packet,
                            &mut result,
                            revision_feedback,
                        );
                        record_tool(&mut s.history, &call, &result.to_string());
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    if let Some(feedback) = revision_feedback {
                        record_tool(&mut s.history, &call, &feedback.to_string());
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    // A repeated rejected packet is no progress. Keep the original
                    // review and question; do not ask another reviewer to approve
                    // exactly the bytes it already rejected.
                    let fingerprint = packet.fingerprint()?;
                    if let Some(prior) =
                        s.draft_reviews.iter().rev().find(|r| {
                            r.packet_sha256 == fingerprint && r.execution_revision.is_some()
                        })
                        && let Some(scope) = &prior.execution_revision
                        && self.design_bindings(s, &packet, &args)?.contains(scope)
                        && let Some(review) = &prior.review
                    {
                        let plan = QuestionIntent {
                            later_gate: false,
                            already_open: vec![tools::string(scope, "question")?.to_owned()],
                            questions: Vec::new(),
                            grounding: Some(QuestionGrounding {
                                packet_sha256: fingerprint,
                                findings: review.findings.clone(),
                            }),
                        };
                        self.start_questions(s, &call, plan, events)?;
                        return Ok(());
                    }
                    if s.selection().is_some() {
                        let scopes = self.design_bindings(s, &packet, &args)?;
                        if let Some(outcome) =
                            s.unchanged_pause(system, &packet, &fingerprint, &scopes)?
                        {
                            s.pause_decision(&call, record_tool, outcome, events);
                            return Ok(());
                        }
                    } else if let Some(prior) = s.draft_reviews.iter().rev().find(|r| {
                        r.state == "completed"
                            && r.local_id() != call.local_id()
                            && r.packet_sha256 == fingerprint
                            && r.review.as_ref().is_some_and(|review| {
                                matches!(review.decision, grounding::Decision::ReviseDraft)
                            })
                    }) {
                        let instruction =
                            include_str!("../resources/prompts/task/repeat-revision.md");
                        let result = json!({"status":"revision_required","instruction":instruction,"findings":prior.review.as_ref().map(|r| &r.findings)});
                        record_tool(&mut s.history, &call, &result.to_string());
                        s.pending.remove(0);
                        for later in s.pending.drain(..) {
                            record_tool(
                                &mut s.history,
                                &later,
                                r#"{"status":"deferred_until_revision"}"#,
                            );
                        }
                        s.last_output = instruction.into();
                        s.status = if s.has_pending_decision(&self.workspace)?
                            || !s.blocked_questions.is_empty()
                        {
                            Status::WaitingClarification
                        } else {
                            Status::Ready
                        };
                        let _ = events.send(Event::Notice(instruction.into()));
                        self.save(s)?;
                        return Ok(());
                    }
                    baseline = Some(draft_write::baseline(&self.workspace, &packet)?);
                    let first = self
                        .review_draft(s, &call, &packet, events, cancel, steering)
                        .await;
                    let Some(review) = (match first {
                        Err(error) if error.is::<grounding::RejectedWording>() => {
                            ensure!(
                                !cancel.is_cancelled(),
                                "Cancelled before returning revision"
                            );
                            if steering.is_cancelled() {
                                return Ok(());
                            }
                            ensure!(
                                prepare(s)?.fingerprint()? == packet.fingerprint()?,
                                "Changed draft or evidence before returning revision"
                            );
                            let rejected =
                                error.downcast_ref::<grounding::RejectedWording>().unwrap();
                            if s.selection().is_some() {
                                match s.reject_candidate(
                                    system,
                                    &call,
                                    Readiness::revision(&rejected.0),
                                    record_tool,
                                    events,
                                )? {
                                    Flow::Pause => return Ok(()),
                                    Flow::Resample => {
                                        attempted_decision_write = false;
                                        reads.clear();
                                        self.save(s)?;
                                        continue;
                                    }
                                }
                            }
                            record_tool(&mut s.history,&call,&json!({"status":"revision_required","findings":rejected.0,"instruction":include_str!("../resources/prompts/task/blank-rows.md")}).to_string());
                            s.pending.remove(0);
                            for later in s.pending.drain(..) {
                                record_tool(
                                    &mut s.history,
                                    &later,
                                    r#"{"status":"deferred_until_revision"}"#,
                                );
                            }
                            self.save(s)?;
                            continue;
                        }
                        Err(error) if grounding::repairable(&error) => {
                            ensure!(!cancel.is_cancelled(), "Cancelled before review repair");
                            if steering.is_cancelled() {
                                return Ok(());
                            }
                            ensure!(
                                prepare(s)?.fingerprint()? == packet.fingerprint()?,
                                "Draft or evidence changed before review repair"
                            );
                            self.review_draft(s, &call, &packet, events, cancel, steering)
                                .await?
                        }
                        other => other?,
                    }) else {
                        return Ok(());
                    };
                    ensure!(!cancel.is_cancelled(), "Cancelled before draft write");
                    if steering.is_cancelled() {
                        return Ok(());
                    }
                    if self.pause_for_limit(s, events)? {
                        return Ok(());
                    }
                    if let Err(error) = prepare(s).and_then(|current| {
                        ensure!(current.fingerprint()? == packet.fingerprint()?, "Draft, source or language changed during grounding review; reread before writing");
                        Ok(())
                    }) {
                        if s.selection().is_some() {
                            s.pause_decision(&call,record_tool,Readiness::Stale {
                                next: format!("Recheck evidence before selecting again. {error}"),
                            },events);
                            return Ok(());
                        }
                        record_tool(
                            &mut s.history,
                            &call,
                            &json!({"error":error.to_string()}).to_string(),
                        );
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    let observation_index = s
                        .draft_reviews
                        .iter()
                        .rposition(|r| {
                            r.local_id() == call.local_id()
                                && r.packet_sha256 == fingerprint
                                && r.state == "completed"
                        })
                        .context("Missing completed draft review")?;
                    let scopes = self.design_bindings(s, &packet, &args)?;
                    ensure!(
                        s.draft_reviews[observation_index].execution_scopes == scopes,
                        "Execution scope changed during review; discard pending draft and re-plan"
                    );
                    if s.selection().is_some()
                        && !matches!(review.decision, grounding::Decision::Supported)
                    {
                        match s.reject_candidate(
                            system,
                            &call,
                            Readiness::from_review(&review),
                            record_tool,
                            events,
                        )? {
                            Flow::Pause => return Ok(()),
                            Flow::Resample => {
                                attempted_decision_write = false;
                                reads.clear();
                                self.save(s)?;
                                continue;
                            }
                        }
                    }
                    let repair = design_revision::repair_scope(s, &packet, &review, &scopes)
                        .filter(|scope| {
                            !s.draft_reviews
                                .iter()
                                .any(|r| r.execution_revision.as_ref() == Some(scope))
                        });
                    if repair.is_some()
                        || matches!(review.decision, grounding::Decision::ReviseDraft)
                    {
                        let mut output = json!({"status":"revision_required","findings":review.findings,"instruction":include_str!("../resources/prompts/task/revise.md")});
                        output["evidence_diff"] = s.evidence_diff(observation_index);
                        if let Some(scope) = repair {
                            output["instruction"] = json!(include_str!(
                                "../resources/prompts/task/execution-revision.md"
                            ));
                            output["existing_execution_scope"] = scope.clone();
                            s.draft_reviews[observation_index].execution_revision =
                                Some(scope.clone());
                        }
                        record_tool(&mut s.history, &call, &output.to_string());
                        s.pending.remove(0);
                        for later in s.pending.drain(..) {
                            record_tool(
                                &mut s.history,
                                &later,
                                r#"{"status":"deferred_until_revision"}"#,
                            );
                        }
                        self.save(s)?;
                        continue;
                    }
                    if matches!(review.decision, grounding::Decision::NeedsClarification) {
                        if provisional_identity.is_some() {
                            record_tool(&mut s.history,&call,&json!({"status":"revision_required","findings":review.findings,"instruction":include_str!("../resources/prompts/task/provisional-revision.md")}).to_string());
                            s.pending.remove(0);
                            self.save(s)?;
                            continue;
                        }
                        let mut plan =
                            match self.plan_questions(s, &review.question_round(&packet.path)) {
                                Ok(plan) => plan,
                                Err(error) if error.is::<clarification::InvalidQuestionScope>() => {
                                    reject_question_round(s, &call, &error)?;
                                    continue;
                                }
                                Err(error) => return Err(error),
                            };
                        grilling::ReviewedSources::bind(&packet, &mut plan.questions)?;
                        // Reuse verified existing decisions individually. Unmatched
                        // siblings retain normal publication and blocking semantics.
                        plan.questions.retain(|question| {
                            if let Some(path) =
                                design_revision::bound_decision(s, &question.question, &scopes)
                                    .and_then(|scope| scope["question"].as_str())
                            {
                                if !plan.already_open.iter().any(|p| p == path) {
                                    plan.already_open.push(path.to_owned());
                                }
                                false
                            } else {
                                true
                            }
                        });
                        if plan.questions.is_empty() && plan.already_open.is_empty() {
                            record_tool(&mut s.history,&call,&json!({"status":"revision_required","instruction":include_str!("../resources/prompts/task/open-decision.md")}).to_string());
                            s.pending.remove(0);
                            self.save(s)?;
                            continue;
                        }
                        plan.grounding = Some(QuestionGrounding {
                            packet_sha256: packet.fingerprint()?,
                            findings: review.findings,
                        });
                        self.start_questions(s, &call, plan, events)?;
                        return Ok(());
                    }
                    if let Some(selection) = s.selection() {
                        selection.check_write(&self.workspace, s, &args)?;
                    }
                    if let Err(error) =
                        grounding::check_plan_holds(&self.workspace, &packet, &review, |path| {
                            s.held_remainder(path)
                        })
                    {
                        record_tool(
                            &mut s.history,
                            &call,
                            &json!({"status":"revision_required","instruction":error.to_string()})
                                .to_string(),
                        );
                        s.pending.remove(0);
                        self.save(s)?;
                        continue;
                    }
                    if s.requires_draft_preview(&self.workspace, &args, &packet)? {
                        match DraftPreview::new(
                            &self.workspace,
                            &call,
                            &args,
                            &packet,
                            provisional_identity.is_some(),
                        ) {
                            Ok(preview) => {
                                self.check_review_guidance(s, &call)?;
                                self.verify_reviewed_draft(s, &call, &packet)?;
                                s.await_confirmation(preview);
                                return Ok(());
                            }
                            Err(error) => {
                                record_tool(
                                    &mut s.history,
                                    &call,
                                    &json!({"error":crate::diagnostics::format_error(&error)})
                                        .to_string(),
                                );
                                s.pending.remove(0);
                                self.save(s)?;
                                continue;
                            }
                        }
                    }
                    grounding_receipt = Some(packet.fingerprint()?);
                    reviewed_write = Some(packet);
                }
                let needs_approval = if tools::requires_approval(&call.name, &args)
                    && approved.as_deref() != Some(call.local_id())
                {
                    let grant = self.approval_grant(&call)?;
                    if !s.tool_approvals.contains(&grant)
                        && !self.global_approvals.allows(&grant)?
                    {
                        Some(grant)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if steering.is_cancelled() {
                    return Ok(());
                }
                ensure!(!cancel.is_cancelled(), "Cancelled before tool dispatch");
                if let Some(grant) = needs_approval {
                    s.pending_approval = Some(grant);
                    s.status = Status::WaitingApproval;
                    let _ = events.send(Event::Tool {
                        call: call.clone(),
                        state: ToolState::ApprovalRequired,
                        result: None,
                    });
                    self.save(s)?;
                    let _ = events.send(Event::Notice(format!(
                        "Approval required: {}\n{}",
                        call.name,
                        serde_json::to_string_pretty(&args)?
                    )));
                    return Ok(());
                }
                approved = None;
                if call.name == "ask_clarification" {
                    match self.plan_questions(s, &args) {
                        Ok(plan) if plan.questions.is_empty() && plan.already_open.is_empty() => {
                            let receipt = json!({"status":"no_material_question","instruction":include_str!("../resources/prompts/task/no-material-question.md")});
                            record_tool(&mut s.history, &call, &receipt.to_string());
                            s.pending.remove(0);
                            self.save(s)?;
                            continue;
                        }
                        Ok(mut plan) => {
                            plan.later_gate =
                                self.later_gate_round(s, &args, &plan).unwrap_or(false);
                            self.start_questions(s, &call, plan, events)?;
                            if s.status == Status::Running {
                                continue;
                            }
                            return Ok(());
                        }
                        Err(error) if error.is::<clarification::InvalidQuestionScope>() => {
                            reject_question_round(s, &call, &error)?;
                        }
                        Err(error) => return Err(error),
                    }
                    continue;
                }
                if call.name == "delegate_research" {
                    if self.pause_for_limit(s, events)? {
                        return Ok(());
                    }
                    self.store
                        .begin_call(&s.id, call.local_id(), &call.name, &call.arguments)?;
                    let _ = events.send(Event::Tool {
                        call: call.clone(),
                        state: ToolState::Running,
                        result: None,
                    });
                    let value = match self.research(s, &args, events, cancel, steering).await {
                        Ok(value) => value,
                        Err(error) => json!({"error":crate::diagnostics::format_error(&error)}),
                    };
                    let output = serde_json::to_string(&value)?;
                    self.store
                        .finish_call(&s.id, call.local_id(), "completed", &output)?;
                    record_tool(&mut s.history, &call, &output);
                    s.pending.remove(0);
                    self.save(s)?;
                    ensure!(!cancel.is_cancelled(), "Cancelled during research");
                    if steering.is_cancelled() || self.pause_for_limit(s, events)? {
                        return Ok(());
                    }
                    continue;
                }
                let validation_inputs = s
                    .goal
                    .as_ref()
                    .and_then(|goal| goal.validation_inputs(&self.workspace, &call, &args));
                let mut dispatched = false;
                let operation = async {
                    let mut begin = || -> Result<()> {
                        self.store.begin_call(
                            &s.id,
                            call.local_id(),
                            &call.name,
                            &call.arguments,
                        )?;
                        dispatched = true;
                        let _ = events.send(Event::Tool {
                            call: call.clone(),
                            state: ToolState::Running,
                            result: None,
                        });
                        Ok(())
                    };
                    if call.name == "write_draft"
                        && let Some(selection) = s.selection()
                    {
                        let result = selection.apply(self, s, &call, &args, &mut begin);
                        return match result {
                            Err(error) if !dispatched => {
                                Err(error.context("Selected draft stopped before publication"))
                            }
                            outcome => Ok(outcome),
                        };
                    }
                    begin()?;
                    let result = if matches!(call.name.as_str(), "create_task" | "update_task") {
                        s.task_control(&self.workspace, &call.name, &args)
                    } else if let Some(packet) = &reviewed_write {
                        draft_write::Reviewed {
                            packet,
                            identity: provisional_identity.as_ref(),
                            baseline: baseline.as_deref(),
                        }
                        .commit(self, s, &call, &args)
                    } else if call.name == "read_document"
                        && args.get("section").is_some()
                        && args["path"]
                            .as_str()
                            .is_some_and(|p| p.starts_with("01_Sources/Assets/CLARIFICATION-"))
                    {
                        s.read_decision(&self.workspace, &args)
                    } else if call.name == "resolve_clarification" {
                        self.resolve(s, &args)
                    } else if call.name.starts_with("mcp_") {
                        self.mcp.call(&call.name, args.clone()).await
                    } else {
                        tools::execute(&self.workspace, &call.name, &args).await
                    };
                    Ok::<_, anyhow::Error>(result)
                };
                let result = tokio::select! {
                    biased;
                    _=cancel.cancelled()=>{
                        if dispatched {
                            s.status=Status::NeedsReconciliation;
                            bail!("Cancelled during a tool call. Inspect its outcome before continuing");
                        }
                        bail!("Cancelled before tool dispatch");
                    },
                    _=steering.cancelled()=>{
                        if !dispatched { return Ok(()); }
                        s.status=Status::NeedsReconciliation;
                        bail!("Correction arrived after tool dispatch. Reconcile its outcome before continuing");
                    },
                    r=operation=>r?,
                };
                // External/PM errors can occur after side effects. Do not automatically replay.
                if let Err(error) = &result
                    && (call.name.starts_with("mcp_") || call.name == "pm")
                {
                    s.status = Status::NeedsReconciliation;
                    self.save(s)?;
                    bail!("Tool {} has an uncertain outcome: {}", call.name, error);
                }
                let mut value = match result {
                    Ok(v) => v,
                    Err(e) => json!({"error":crate::diagnostics::format_error(&e)}),
                };
                if call.name == "read_document" && value["trust"] == "source_data" {
                    s.offer_pin(&self.workspace, &mut value);
                    if let Some(hint) = s.draft_evidence(&self.workspace, &value) {
                        value["draft_evidence"] = hint;
                    }
                } else if call.name == "pm"
                    && args["command"] == "evidence"
                    && value["successful"] == true
                    && let Some([report]) = value["reports"].as_array().map(Vec::as_slice)
                    && let Some(hint) = s.draft_evidence(&self.workspace, report)
                {
                    value["draft_evidence"] = hint;
                }
                if value["status"] == "draft_saved" {
                    if let Some(check) = s
                        .draft_reviews
                        .iter()
                        .rev()
                        .find(|r| {
                            Some(&r.packet_sha256) == grounding_receipt.as_ref()
                                && value["sha256"] == r.candidate_sha256
                        })
                        .and_then(|r| sizing_check(&r.packet))
                    {
                        value["sizing_check"] = check;
                    }
                    if let Some(packet) = &reviewed_write {
                        source_refs::report_readiness(&self.workspace, packet, &mut value, None);
                    }
                    value["native_revision"] = json!(true);
                    value["arguments_sha256"] = json!(hash(&serde_json::to_vec(&args)?));
                    value["grounding_review"] = json!({"decision":"supported","packet_sha256":grounding_receipt,"kind":"automated_model_review","human_semantic_review":"not_run"});
                    if let Some(preview) = &s.draft_preview {
                        value["applied_preview"] = json!({"id":preview.id,"path":preview.path,"confirmed_at":preview.confirmed_at});
                    }
                }
                let output = serde_json::to_string(&value)?;
                ensure!(
                    output.len() < 4 * 1024 * 1024,
                    "Tool result is too large; inspect the completed action before retrying"
                );
                self.commit_task_result(s, &call, &args, &value, validation_inputs, &output)?;
                record_tool(&mut s.history, &call, &output);
                s.pending.remove(0);
                s.draft_preview = None;
                self.save(s)?;
                phase_changed |= call.name == "resolve_clarification"
                    && matches!(
                        value["status"].as_str(),
                        Some("staged_for_phase_review" | "still_open")
                    );
                if call.name == "write_draft" && s.selection().is_some() {
                    ensure!(
                        value["status"] == "draft_saved",
                        "Decision draft could not be saved: {value}"
                    );
                    self.refresh_questions(s)?;
                    s.status = if s.has_pending_decision(&self.workspace)?
                        || !s.blocked_questions.is_empty()
                    {
                        Status::WaitingClarification
                    } else {
                        Status::Completed
                    };
                    s.last_output.clear();
                    if self.interactive_chat
                        && !steering.is_cancelled()
                        && !cancel.is_cancelled()
                        && s.continue_idle(&self.workspace, events)?
                    {
                        self.save(s)?;
                        continue 'author;
                    }
                    return Ok(());
                }
            }
            if steering.is_cancelled() {
                return Ok(());
            }
            if phase_changed && s.offer_phase(&self.workspace, &self.store)? {
                s.status = Status::WaitingClarification;
                s.last_output = if s.clarification_zh(&self.workspace) {
                    format!(
                        "答覆已暫存，尚未發布。請用 /finish-grilling 或 chat --session {} --finish-grilling 預覽並核對摘要，或用 /continue-independent（CLI --independent）繼續獨立工作。",
                        s.id
                    )
                } else {
                    format!(
                        "Answers staged, unpublished. Preview with /finish-grilling or chat --session {} --finish-grilling and confirm the exact digest, or use /continue-independent (CLI --independent).",
                        s.id
                    )
                };
                let _ = events.send(Event::Text(s.last_output.clone()));
                return Ok(());
            }
            if plan_batch
                && s.repeated_plan(&self.workspace, &mut plan_attempts, &plan_reads, events)?
            {
                return Ok(());
            }
            if attempted_decision_write {
                s.advance(Step::InvalidCandidate, events);
                return Ok(());
            }
            // A selected operation only has reads before its terminal write.
            // Compare completed reads, including errors, independently of wire IDs.
            if !reads.is_empty() {
                let mut progress = false;
                for (request, result) in reads.into_iter().zip(&s.history[batch_start..]) {
                    let output = result.get("output").unwrap_or(&result["content"]);
                    let key = hash(&serde_json::to_vec(&(request, output))?);
                    progress |= discovery.insert(key);
                }
                if !progress {
                    s.advance(Step::RepeatedDiscovery, events);
                    return Ok(());
                }
            }
            let snapshot = context.snapshot(self, s, events)?;
            if steering.is_cancelled() {
                return Ok(());
            }
            if self.begin_model_request(s, events)?.is_none() {
                return Ok(());
            }
            // Dispatch spends capacity, but cannot settle a selected operation.
            if let Err(error) = self.save(s) {
                s.request_ledger.as_mut().unwrap().requests.pop();
                return Err(error);
            }
            let _ = events.send(Event::Progress {
                phase: Phase::WaitingForModel,
                message: msg!(progress.waiting).into(),
            });
            let mut terminal = snapshot.terminal.clone();
            let result = tokio::select! {
                biased;
                _ = steering.cancelled() => {
                    let ledger=s.request_ledger.as_mut().unwrap();
                    terminal.settle(None,false,true);
                    ledger.requests.last_mut().unwrap().terminal=Some(terminal);
                    ledger.finish(crate::budget::State::Cancelled, None);
                    self.save(s)?;
                    return Ok(());
                }
                result = snapshot.complete(self, &mut terminal,events, cancel) => result,
            };
            let state = if result.is_ok() {
                crate::budget::State::Completed
            } else if cancel.is_cancelled() {
                crate::budget::State::Cancelled
            } else {
                crate::budget::State::Failed
            };
            s.request_ledger
                .as_mut()
                .unwrap()
                .finish(state, result.as_ref().ok().and_then(|c| c.usage.clone()));
            let requests = &mut s.request_ledger.as_mut().unwrap().requests;
            terminal.settle(
                requests
                    .iter()
                    .rev()
                    .nth(1)
                    .and_then(|a| a.terminal.as_ref()),
                result.as_ref().is_ok_and(|c| c.text.trim().is_empty()),
                result.is_err() && cancel.is_cancelled(),
            );
            requests.last_mut().unwrap().terminal = Some(terminal);
            match self.accept_author(s, result?, events)? {
                execution::AuthorStep::Tools | execution::AuthorStep::RetryRevision => {
                    self.save(s)?
                }
                execution::AuthorStep::EndTurn => {
                    if !self.interactive_chat
                        || steering.is_cancelled()
                        || cancel.is_cancelled()
                        || !s.continue_idle(&self.workspace, events)?
                    {
                        return Ok(());
                    }
                    self.save(s)?;
                }
            }
        }
    }
    async fn research(
        &self,
        s: &mut Session,
        args: &Value,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
        steering: &CancellationToken,
    ) -> Result<Value> {
        use crate::research;
        let plan: research::Plan = serde_json::from_value(args.clone())?;
        let path = plan.path()?;
        ensure!(
            s.goal.as_ref().is_none_or(|g| g.allows_draft(&path)),
            "Research evidence is outside the active goal scope"
        );
        ensure!(
            self.store.checked_system_documents(
                &s.id,
                &plan.query,
                &plan.repo_id,
                &plan.snapshot_id
            )?,
            "Search documents for '{}' with repo '{}' before delegating. The lookup must cover snapshot '{}'. For source-restricted work, analyze authorized pinned files directly.",
            plan.query,
            plan.repo_id,
            plan.snapshot_id
        );
        let packet = research::packet(&self.workspace, &plan)?;
        let language = packet["document_language"].clone();
        let history = [json!({"role":"user","content":serde_json::to_string(&packet)?})];
        let specs = research::worker_tools();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = events.send(Event::Notice(format!(
            msg!(fmt progress.researching),
            plan.objective, plan.snapshot_id
        )));
        // The tool gate already checked before opening its call receipt.
        self.begin_model_request(s, events)?
            .context("Research paused at the session limit")?;
        self.save(s)?;
        let result = tokio::select! {
            biased;
            _=steering.cancelled()=>Err(anyhow::anyhow!("Research superseded by correction")),
            result=self.provider.complete(research::WORKER_POLICY,&history,&specs,&tx,cancel)=> result,
        };
        drop(tx);
        while let Ok(event) = rx.try_recv() {
            if matches!(event, Event::Usage(_)) {
                let _ = events.send(event);
            }
        }
        let interrupted = cancel.is_cancelled() || steering.is_cancelled();
        let state = if interrupted {
            crate::budget::State::Cancelled
        } else if result.is_ok() {
            crate::budget::State::Completed
        } else {
            crate::budget::State::Failed
        };
        s.usage = result.as_ref().ok().and_then(|r| r.usage.clone());
        s.request_ledger
            .as_mut()
            .unwrap()
            .finish(state, s.usage.clone());
        self.save(s)?;
        ensure!(!interrupted, "Research interrupted before publication");
        let completion = result?;
        let [call] = completion.calls.as_slice() else {
            bail!("Worker must return exactly one finding or gap")
        };
        ensure!(
            call.arguments.len() <= 256 * 1024,
            "Worker finding exceeds 256 KiB"
        );
        let spec = specs
            .iter()
            .find(|t| t.name == call.name)
            .context("Unknown worker response")?;
        let args: Value = serde_json::from_str(&call.arguments)?;
        tools::validate_arguments(&spec.parameters, &args)?;
        if call.name == "report_gap" {
            return Ok(json!({"status":"research_gap","gap":args["gap"]}));
        }
        ensure!(
            args["document_language"] == language,
            "Worker used the wrong project language"
        );
        research::record(&self.workspace, &plan, &serde_json::from_value(args)?)
    }
    async fn review_draft(
        &self,
        s: &mut Session,
        call: &Call,
        packet: &grounding::Packet,
        events: &UnboundedSender<Event>,
        cancel: &CancellationToken,
        steering: &CancellationToken,
    ) -> Result<Option<grounding::Review>> {
        if let Some(selection) = s.selection() {
            selection.check_write(&self.workspace, s, &serde_json::from_str(&call.arguments)?)?;
        }
        self.check_review_guidance(s, call)?;
        let digest = packet.fingerprint()?;
        let scopes = self.design_bindings(s, packet, &serde_json::from_str(&call.arguments)?)?;
        let chain = s.review_chain(call.local_id())?;
        let (context_sha256, authorization_sha256) = self.review_authority(s, call, packet)?;
        let attempt = 1 + chain.len();
        let mut history = vec![];
        match packet.review_step(&chain, &scopes, s.review_boundary())? {
            grounding::ReviewStep::Reuse(review) => return Ok(Some(review.clone())),
            grounding::ReviewStep::Repair(feedback) => {
                history.push(json!({"role":"user","content":feedback}))
            }
            grounding::ReviewStep::Request => {}
        }
        ensure!(!cancel.is_cancelled(), "Cancelled before grounding review");
        let Some(request_number) = self.begin_model_request(s, events)? else {
            return Ok(None);
        };
        let _ = events.send(Event::Notice(format!(
            msg!(fmt progress.reviewing),
            packet.path
        )));
        let _ = events.send(Event::Progress {
            phase: Phase::ReviewingDraftEvidence,
            message: format!(msg!(fmt progress.reviewing), packet.path),
        });

        let _ = events.send(Event::Usage(None));
        let wire_format = grounding::WireFormat::for_profile(self.config.active()?);
        let mut terminal = grounding::ReviewTerminal {
            required: self.provider.require_review_tool(),
            attempt,
            transport: crate::provider::Terminal {
                protocol: self.config.active()?.protocol.name().into(),
                context_sha256,
                ..Default::default()
            },
            failure: None,
        };
        s.draft_reviews.push(grounding::Observation {
            authorization_sha256,
            terminal: Some(terminal.clone()),
            wire_format,
            call_id: call.id.clone(),
            execution_id: call.execution_id.clone(),
            packet_sha256: digest,
            packet: packet.clone(),
            candidate_sha256: packet.candidate_sha256.clone(),
            sources: packet
                .pins()
                .map(|(path, sha)| json!({"path":path,"sha256":sha}))
                .collect(),
            request_number,
            execution_scopes: scopes.clone(),
            execution_revision: None,
            conflicting_units: vec![],
            contract_repair: None,
            state: "started".into(),
            outcome: None,
            review: None,
            response: None,
            error: None,
        });
        s.bind_review_dispatch()?;
        self.save(s)?;
        // Fresh context: no author conversation, custom Skills, MCP or write tools.
        // Review text is private audit data, never streamed into the user's answer.
        history.push(json!({"role":"user","content":serde_json::to_string(&packet.wire()?)?}));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        if !scopes.is_empty() {
            history.push(json!({"role":"user","content":format!(include_str!("../resources/prompts/reviewer/execution-scope.md"), scopes = serde_json::to_string(&scopes)?)}));
        }
        let result = tokio::select! {
            biased;
            _ = steering.cancelled() => {
                s.request_ledger.as_mut().unwrap().finish(crate::budget::State::Cancelled, None);
                let observation=s.draft_reviews.last_mut().unwrap();
                observation.state = "superseded".into();
                observation.terminal.as_mut().unwrap().failure=Some(grounding::ReviewFailure::Cancelled);
                observation.outcome=Some(grounding::ReviewOutcome::Cancelled);
                self.save(s)?;
                return Ok(None);
            }
            result = wire_format.complete(&self.provider,packet,&history,&tx,cancel,&mut terminal.transport) => result,
        };
        drop(tx);
        while let Ok(event) = rx.try_recv() {
            if matches!(event, Event::Usage(_)) {
                let _ = events.send(event);
            }
        }
        let state = if result.is_ok() {
            crate::budget::State::Completed
        } else if cancel.is_cancelled() {
            crate::budget::State::Cancelled
        } else {
            crate::budget::State::Failed
        };
        s.request_ledger
            .as_mut()
            .unwrap()
            .finish(state, result.as_ref().ok().and_then(|c| c.usage.clone()));
        s.usage = result.as_ref().ok().and_then(|c| c.usage.clone());
        use grounding::ReviewOutcome;
        let observation = s.draft_reviews.last_mut().unwrap();
        terminal.failure = terminal.diagnose(&result, cancel.is_cancelled());
        let (reviewed, failure) = match result {
            _ if cancel.is_cancelled() => (
                Err(anyhow::anyhow!("Grounding review cancelled")),
                ReviewOutcome::Cancelled,
            ),
            Err(error) => (Err(error), ReviewOutcome::ProviderFailure),
            Ok(_) if terminal.transport.refusal => (
                Err(anyhow::anyhow!("Reviewer refused")),
                ReviewOutcome::InvalidResponse,
            ),
            Ok(completion) => (
                observation.assess(&completion),
                ReviewOutcome::InvalidResponse,
            ),
        };
        let reviewed = reviewed.map_err(|error| {
            let message = terminal.failure_message(
                &error,
                call.execution_id.is_none() && call.id.starts_with("source-review-"),
            );
            observation.state = if failure == ReviewOutcome::Cancelled {
                "cancelled"
            } else {
                "failed"
            }
            .into();
            observation.outcome = Some(failure);
            observation.error = Some(if failure == ReviewOutcome::InvalidResponse {
                format!("{message} {error:#}")
            } else {
                message.clone()
            });
            // Only typed control flow and local HTTP hints may cross the
            // public diagnostic boundary. Validator chains quote input.
            if error.is::<crate::provider::HttpRejection>()
                || error.is::<grounding::RejectedWording>()
                || (attempt == 1 && grounding::repairable(&error))
            {
                error.context(message)
            } else {
                anyhow::anyhow!(message)
            }
        });
        observation.terminal = Some(terminal);
        self.save(s)?;
        // Account for the completed request even if its guidance went stale.
        // Revalidate successful receipts and automatic repair eligibility before use.
        if !cancel.is_cancelled()
            && !steering.is_cancelled()
            && reviewed.as_ref().err().is_none_or(grounding::repairable)
        {
            self.check_review_guidance(s, call)?;
            self.review_authority(s, call, packet)?;
        }
        Ok(Some(reviewed?))
    }

    // A completed tool can fall through to sampling without another outer
    // iteration. Check the durable budget at reservation time, including
    // reviewer repairs. The caller saves the attempt with its request metadata
    // before dispatch. Receipt reuse never reserves an attempt.
    fn begin_model_request(
        &self,
        s: &mut Session,
        events: &UnboundedSender<Event>,
    ) -> Result<Option<usize>> {
        if self.pause_for_limit(s, events)? {
            return Ok(None);
        }
        s.usage = None;
        let ledger = s
            .request_ledger
            .get_or_insert_with(|| crate::budget::Ledger {
                prior_requests_unknown: true,
                requests: vec![],
            });
        ledger.begin();
        Ok(Some(ledger.requests.len()))
    }

    fn pause_for_limit(&self, s: &mut Session, events: &UnboundedSender<Event>) -> Result<bool> {
        if let Some(reason) = crate::budget::blocked(&self.limits, s.request_ledger.as_ref()) {
            s.status = Status::LimitReached;
            self.restore_unstarted_preview(s)?;
            s.error = Some(reason.clone());
            self.save(s)?;
            let _ = events.send(Event::Notice(format!(
                msg!(fmt progress.session_limit),
                reason = reason
            )));
            return Ok(true);
        }
        Ok(false)
    }
    /// Only defer a wholly new round paired with a concrete independent
    /// provisional write. Ambiguous, mixed or malformed scopes interrupt first.
    fn later_gate_round(&self, s: &Session, args: &Value, plan: &QuestionIntent) -> Result<bool> {
        if !self.workspace.delivery_focused()?
            || !plan.already_open.is_empty()
            || plan.questions.is_empty()
            || s.pending.len() != 2
            || s.pending[1].name != "write_draft"
        {
            return Ok(false);
        }
        let mut draft: Value = serde_json::from_str(&s.pending[1].arguments)?;
        if s.resolve_pins(&self.workspace, &mut draft).is_err() {
            return Ok(false);
        }
        let path = tools::string(&draft, "path")?;
        let content = tools::string(&draft, "content")?;
        let (meta, _) = parse_note(content)?;
        if !((meta["type"] == "brd" && path.starts_with("04_Requirements/"))
            || (meta["type"] == "plan" && path.starts_with("09_Operations/")))
            || meta["doc_status"] != "draft"
        {
            return Ok(false);
        }
        let records = crate::records::Records::for_edit(&self.workspace)?;
        let current = clarification::candidate_scope(
            &records,
            path,
            Some(content),
            draft["citations"].as_array().context("Missing citations")?,
        )?;
        for item in std::iter::once(args).chain(args["related"].as_array().into_iter().flatten()) {
            if item["decision_timing"] != "later_gate"
                || item["decision_impact"] != "decision"
                || item["blocking_scope"] != "records"
                || item["affected_ids"]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty())
            {
                return Ok(false);
            }
            let targets = item["affected_paths"]
                .as_array()
                .context("Missing future targets")?;
            if targets.is_empty() {
                return Ok(false);
            }
            for target in targets {
                let target = target.as_str().context("Invalid future path")?;
                if !(target.starts_with("05_Backlog/")
                    || target.starts_with("06_Delivery/")
                    || target.starts_with("08_Verification/")
                    || target.starts_with("09_Operations/"))
                    || current.contains(&records.scope_path(target)?)
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    fn plan_questions(&self, s: &Session, args: &Value) -> Result<QuestionIntent> {
        self.prepare_questions(s, args, QuestionPurpose::Publish)
    }

    fn prepare_questions(
        &self,
        s: &Session,
        args: &Value,
        purpose: QuestionPurpose,
    ) -> Result<QuestionIntent> {
        // Filtering a question out of a publication round says nothing about
        // its scope. A parallel check must account for every proposed item.
        let publish = matches!(purpose, QuestionPurpose::Publish);
        let focused = self.workspace.delivery_focused()?;
        let mut prepared = Vec::new();
        let mut already_open = Vec::new();
        let mut seen = std::collections::HashSet::new();
        'items: for item in
            std::iter::once(args).chain(args["related"].as_array().into_iter().flatten())
        {
            // A supplied path is a claim about one held question. Never
            // substitute a title match or fall back to a fresh question.
            let reference = item.get("existing_question");
            if focused {
                if item["decision_impact"] == "operator_requested" {
                    let quote = item["request_quote"].as_str().unwrap_or("").trim();
                    let request = s.active_task_prompt();
                    if quote.is_empty() || !request.is_some_and(|text| text.contains(quote)) {
                        return Err(anyhow::anyhow!("Quote the explicit management request from the active operator task in request_quote").context(clarification::InvalidQuestionScope));
                    }
                }
                match item["decision_impact"].as_str() {
                    Some("incidental_management") if publish && reference.is_none() => continue,
                    Some("decision" | "operator_requested" | "incidental_management") if item["blocking_scope"].is_string() => {}
                    _ => return Err(anyhow::anyhow!("Delivery-focused questions need decision_impact, explicit scope and an explanation of what depends on the answer").context(clarification::InvalidQuestionScope)),
                }
            }
            let question = tools::string(item, "question")?;
            let body = tools::string(item, "body")?;
            let id = format!("QUESTION-{}", uuid::Uuid::new_v4());
            let mut meta = clarification::ask_metadata(&self.workspace, item, &id, &s.id)?;
            for prior in s.questions.iter().filter(|q| {
                q.is_pending()
                    && match reference {
                        Some(path) => path == &q.path,
                        None => {
                            q.question.trim() == question.trim()
                                || s.held_remainder(&q.path).as_deref() == Some(question.trim())
                        }
                    }
            }) {
                let existing = crate::records::read(&self.workspace, &prior.path)?;
                if existing.metadata["workflow_status"] == "open"
                    && existing.metadata["title"] == prior.question
                    && clarification::same_question_scope(&existing.metadata, &meta)
                        .context(clarification::InvalidQuestionScope)?
                {
                    if s.held_reply(&existing).is_some() {
                        // An exact held reply can also match a remainder or
                        // explicit existing_question. Check the stored record.
                        if publish {
                            continue 'items;
                        }
                    } else if reference.is_some() || prior.question.trim() != question.trim() {
                        continue;
                    } else if publish
                        && s.excluded_questions.get(&prior.path) == Some(&existing.hash)
                    {
                        continue 'items;
                    }
                    if !already_open.contains(&prior.path) {
                        already_open.push(prior.path.clone());
                    }
                    continue 'items;
                }
            }
            if reference.is_some() {
                return Err(anyhow::anyhow!(
                    "existing_question requires the exact path of a current held question with unchanged scope"
                ).context(clarification::InvalidQuestionScope));
            }
            if !seen.insert(question.trim()) {
                return Err(anyhow::anyhow!(
                    "Combine duplicate questions and their affected scope in one item"
                )
                .context(clarification::InvalidQuestionScope));
            }
            if let Some(proposal) = item["suggestion"].as_str() {
                meta["suggestion"] = json!(proposal);
            }
            let path = format!("07_Decisions/{id}.md");
            let document = note(meta, &format!("# {question}\n\n{body}"))?;
            let proposal = item["suggestion"]
                .as_str()
                .map(|v| format!("\nSuggested answer: {v}"))
                .unwrap_or_default();
            prepared.push(PlannedQuestion { path, question: question.into(), sha256: hash(document.as_bytes()), document, notice: format!("Question: {id}\n{question}\n\n{body}{proposal}\n\nUse /answer {id} TEXT, defer with /continue-independent, or mark outside this task with /exclude-question {id}.") });
        }
        if !prepared.is_empty() {
            let records = crate::records::Records::for_edit(&self.workspace)?;
            for question in &prepared {
                let document = crate::records::parse_document(&question.path, &question.document)?;
                crate::validation::check_planned_question_links(&records, &document)
                    .context(clarification::InvalidQuestionScope)?;
            }
        }
        Ok(QuestionIntent {
            later_gate: false,
            already_open,
            questions: prepared,
            grounding: None,
        })
    }
    #[cfg(test)]
    fn ask(&self, s: &mut Session, args: &Value, events: &UnboundedSender<Event>) -> Result<()> {
        let mut updates = vec![];
        self.plan_questions(s, args)?
            .publish(&self.workspace, s, &mut updates, |_| {})?;
        for update in updates {
            let _ = events.send(update);
        }
        Ok(())
    }
    fn start_questions(
        &self,
        s: &mut Session,
        call: &Call,
        plan: QuestionIntent,
        events: &UnboundedSender<Event>,
    ) -> Result<()> {
        self.store
            .begin_question_round(&s.id, call, &serde_json::to_string(&plan)?)?;
        self.finish_questions(s, plan, events)
    }
    fn finish_questions(
        &self,
        s: &mut Session,
        plan: QuestionIntent,
        events: &UnboundedSender<Event>,
    ) -> Result<()> {
        plan.finish(&self.workspace, &self.store, s, events, |_n| {
            #[cfg(test)]
            self.check_ask_interruption(_n);
        })
    }
    fn resolve(&self, s: &mut Session, args: &Value) -> Result<Value> {
        let path = tools::string(args, "path")?;
        let resolution = tools::string(args, "resolution")?;
        let disposition = tools::string(args, "disposition")?;
        let partial = disposition == "partial_decision";
        ensure!(
            partial || args.get("unresolved").is_none(),
            "Only partial_decision takes unresolved"
        );
        if disposition == "expected_only" {
            return s.stage_remaining(&self.workspace, path, args);
        }
        if disposition == "partial_estimate" {
            return s.stage_estimate(&self.workspace, path, args);
        }
        ensure!(
            args.get("pending_question").is_none()
                && args.get("pbi_path").is_none()
                && args.get("expected_days").is_none(),
            "Use partial_estimate for partial sizing with pbi_path and expected_days"
        );
        if partial {
            s.stage_partial(
                &self.workspace,
                path,
                resolution,
                tools::string(args, "unresolved")?,
            )?;
            return Ok(grilling::staging_notice(path));
        }
        if disposition == "confirm_ranges" {
            return s.confirm_ranges(&self.workspace, path);
        }
        if disposition != "decision" {
            let kind = match disposition {
                "deferred" => grilling::Hold::Deferred,
                "ambiguous" => grilling::Hold::Ambiguous,
                _ => anyhow::bail!("Expected decision, deferred or ambiguous"),
            };
            s.hold_reply(&self.workspace, path, kind)?;
            return Ok(
                json!({"status":"still_open","path":path,"disposition":disposition,"instruction":include_str!("../resources/prompts/task/still-open.md")}),
            );
        }
        if s.stage_decision(&self.workspace, path, resolution)? {
            return Ok(grilling::staging_notice(path));
        }
        let q = s
            .questions
            .iter_mut()
            .find(|q| q.path == path && q.is_pending())
            .context("Open question not in this session")?;
        ensure!(
            q.answer.as_ref().is_some_and(|a| !a.trim().is_empty()),
            "No actual user answer exists"
        );
        let text = self.workspace.read(path)?;
        let (mut meta, mut body) = parse_note(&text)?;
        if meta.get("clarification_schema").is_some() {
            clarification::resolve(&self.workspace, path, &s.id, resolution)?;
            q.resolved = true;
            return Ok(json!({"status":"resolved","path":path,"semantic_review":"required"}));
        }
        meta["workflow_status"] = json!("resolved");
        meta["resolution_at"] = json!(chrono::Utc::now().to_rfc3339());
        body.push_str(&format!(
            "\n\n{}\n\n{resolution}\n",
            if self.workspace.language()? == "zh-TW" {
                "## 釐清結果"
            } else {
                "## Resolution"
            }
        ));
        atomic_write(&self.workspace.path(path)?, note(meta, &body)?.as_bytes())?;
        q.resolved = true;
        Ok(json!({"status":"resolved","path":path,"semantic_review":"required"}))
    }
    fn write_run(&self, s: &Session) -> Result<()> {
        let path = self.workspace.path(&s.run_path())?;
        if !s.needs_project_run(&self.workspace, &self.store)? {
            return Ok(());
        }
        let language = self.workspace.language()?;
        let meta = json!({"type":"agent_run","title":"PM Agent execution record","language":"en","id":format!("RUN-{}",s.id),"workflow_status":s.status.run_workflow_status(),"stage":s.stage});
        let questions = s
            .questions
            .iter()
            .map(|q| {
                format!(
                    "- [{}](../../{}): {}",
                    q.path,
                    q.path,
                    if q.withdrawn {
                        "withdrawn; missing information remains unknown"
                    } else if q.resolved {
                        "resolved from user response"
                    } else {
                        "pending"
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut body = format!(
            "# PM Agent execution record\n\n- Session: {}\n- Project language: {language}\n- Agent language: en\n- Response language: {}\n- Provider profile: {}\n- State: {:?}\n- Recorded at: {}\n\n## Questions and affected work\n\n{}\n\n## Checks and evidence\n\nExact input messages, source hashes, tool arguments and actual outputs are retained in the local runtime database. A completed Agent turn does not establish business approval, semantic correctness, passed tests or a release. Consult generated validation reports and draft provenance.\n\n## Recovery\n\n{}\n",
            s.id,
            s.response_language
                .as_deref()
                .unwrap_or("auto (user preference)"),
            self.config.provider,
            s.status,
            chrono::Utc::now().to_rfc3339(),
            if questions.is_empty() {
                "No questions recorded by this run."
            } else {
                &questions
            },
            if s.error.is_some() {
                "Execution stopped. Inspect the local runtime database for details; raw service errors are not copied into shared records."
            } else {
                "No execution error recorded."
            }
        );
        body.push('\n');
        if let Some(origin) = &s.rewound_from {
            body.push_str(&format!(
                "\n## Conversation branch\n\n- Parent session {}\n- Replaced user input at history index {} (zero-based)\n",
                origin.session_id, origin.history_index
            ));
        }
        body.push_str(
            &crate::budget::Report::new(&self.limits, Some(s))
                .markdown()
                .replacen("# Session limits", "## Session limits", 1),
        );
        if !s.approval_decisions.is_empty() {
            body.push_str("\n## Tool permission decisions\n\nThese user choices authorize tool execution only; they are not project approvals.\n\n");
            for record in &s.approval_decisions {
                body.push_str(&format!(
                    "- {}: {:?}; call {}; scope {}\n",
                    record.at,
                    record.decision,
                    record.execution_id.as_deref().unwrap_or(&record.call_id),
                    record
                        .grant
                        .as_ref()
                        .map(|g| format!("{} {}", g.tool, g.operation))
                        .unwrap_or_else(|| "denied call and remaining response".into())
                ));
            }
        }
        if !s.draft_reviews.is_empty() {
            body.push_str("\n## Automated source-to-claim reviews\n\nThese are model observations, not human semantic acceptance. Exact packets and results remain in the private session record.\n\n");
            for review in &s.draft_reviews {
                body.push_str(&format!(
                    "- Request {}: {}; candidate {}; packet {}; decision {}\n",
                    review.request_number,
                    review.state,
                    review.candidate_sha256,
                    review.packet_sha256,
                    review
                        .review
                        .as_ref()
                        .map(|r| match r.decision {
                            grounding::Decision::Supported => "supported",
                            grounding::Decision::ReviseDraft => "revision required",
                            grounding::Decision::NeedsClarification => "needs clarification",
                        })
                        .or_else(|| review.outcome.map(|o| o.guidance()))
                        .unwrap_or("unavailable")
                ));
            }
        }
        let applied = self
            .store
            .saved_draft_results(&s.id)?
            .iter()
            .filter_map(|output| {
                let value: Value = serde_json::from_str(output).ok()?;
                let preview = &value["applied_preview"];
                Some(format!(
                    "- Preview {} applied to {} at SHA256 {}. Confirmed at {}.\n",
                    preview["id"].as_str()?,
                    preview["path"].as_str()?,
                    value["sha256"].as_str()?,
                    preview["confirmed_at"].as_str()?
                ))
            })
            .collect::<String>();
        if !applied.is_empty() {
            body.push_str("\n## Applied draft previews\n\n");
            body.push_str(&applied);
        }
        if !s.steering.is_empty() || s.deferred_steering.is_some() {
            body.push_str("\n## In-flight corrections\n\n");
            for receipt in &s.steering {
                let location = receipt.source.as_deref().unwrap_or("local session history");
                body.push_str(&format!(
                    "- Correction {} for turn {}. Source {} at SHA256 {}. Superseded calls {}. Superseded preview {}.\n",
                    receipt.correction_id, receipt.turn_id, location, receipt.sha256,
                    receipt.superseded_calls.join(", "),
                    receipt.superseded_preview.as_deref().unwrap_or("none"),
                ));
            }
            if let Some(correction) = &s.deferred_steering {
                body.push_str(&format!(
                    "- Correction {} for turn {} is saved pending tool reconciliation.\n",
                    correction.id, correction.turn_id
                ));
            }
        }
        if let Some(goal) = &s.goal {
            body.push_str("\n## Persistent task goal\n\n");
            body.push_str(&goal.report(&self.workspace).markdown());
        }
        if let Some(checkpoint) = &s.context_checkpoint {
            body.push('\n');
            body.push_str(&checkpoint.markdown());
        }
        body.push_str("\n## Skill activations\n\n");
        for path in &s.blocked_questions {
            body.push_str(&format!(
                "- Dependent work on hold: [{path}](../../{path})\n"
            ));
        }
        for activation in &s.skill_history {
            body.push_str(&format!("- Activated at: {}\n", activation.at));
            for skill in &activation.skills {
                body.push_str(&format!(
                    "  - {} (version: {})\n",
                    skill.name,
                    skill.version.as_deref().unwrap_or("not declared")
                ));
                for file in &skill.files {
                    body.push_str(&format!("    - {} — SHA256 {}\n", file.path, file.sha256));
                }
            }
        }
        atomic_write(&path, note(meta, &body)?.as_bytes())
    }
}

impl Runtime {
    pub(crate) fn scoped_packet(
        &self,
        session: &Session,
        args: &Value,
        identity: &(String, String),
    ) -> Result<grounding::Packet> {
        let w = &self.workspace;
        if estimate_command(args) {
            session.estimate_packet(w, args)
        } else {
            let path = tools::string(args, "path")?;
            let pair = if matches!(identity.1.as_str(), "brd" | "delivery_plan")
                && !w.path(path)?.exists()
            {
                self.first_discussions(session)?
                    .into_iter()
                    .find(|pair| pair.target == path)
            } else {
                None
            };
            let mut packet =
                grounding::Packet::provisional(w, args, identity, pair.as_ref(), session)?;
            if identity.1 == "testcase" {
                session.bind_reviewed_criteria(w, &mut packet)?;
            }
            session.verify_split_dependencies(w, &packet, &args["citations"])?;
            Ok(packet)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_contract::{config, fixture};

    #[test]
    fn sizing_check_is_pinned_per_package_not_an_effort_decision() {
        let plan = "09_Operations/P.md";
        let mut sources = vec![];
        let mut pins = vec![];
        for (id, title) in [
            ("A", "估算"),
            ("B", "Estimates and assumptions｜估算及條件"),
        ] {
            let path = format!("05_Backlog/{id}.md");
            let content=note(json!({"type":"pbi","id":id,"doc_status":"draft","delivery_status":"proposed"}),&format!("# Work\n\n## {title}\n\n| Role | O | M | P |\n|---|---|---|---|\n| Dev | 1 | 2 | 3 |")).unwrap();
            let sha256 = hash(content.as_bytes());
            pins.push(json!({"resource":path,"sha256":sha256}));
            sources.push(grounding::Source {
                path,
                sha256,
                content,
            });
        }
        let candidate = note(json!({"type":"delivery_plan","sources":pins}), "# Plan").unwrap();
        let mut packet:grounding::Packet=serde_json::from_value(json!({"document_language":"zh-TW","path":plan,"candidate":candidate,"candidate_sha256":hash(candidate.as_bytes()),"sources":sources,"resolved_answers":{"q":{"question_sha256":"hash","answer_path":"asset","answer_sha256":"digest","question_id":"q","locator":"asset#q"}}})).unwrap();
        let check = sizing_check(&packet).unwrap();
        assert_eq!(
            check["packages"],
            json!([{"affected_paths":["05_Backlog/A.md",plan],"table_readable":true},{"affected_paths":["05_Backlog/B.md",plan],"table_readable":false}])
        );
        let mut stale = packet.clone();
        stale.sources[0].sha256.clear();
        assert!(sizing_check(&stale).is_none());
        packet.resolved_answers.clear();
        assert!(sizing_check(&packet).is_none());
    }

    #[tokio::test]
    async fn clarification_round_pins_each_question_and_only_captures_explicit_answers() {
        let (_dir, w) = fixture();
        let cfg = config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let mut session = Session::new(&cfg, "workflow").unwrap();
        let rt = Runtime::open(w.clone(), cfg).await.unwrap();
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let mut ask = json!({"question":"Who signs?","body":"The brief omits the signatory.","suggestion":"Team lead","related":[{"question":"When?","body":"The brief omits the deadline."}]});
        let schema = tools::specs()
            .into_iter()
            .find(|t| t.name == "ask_clarification")
            .unwrap()
            .parameters;
        for question in ["Which channel?", "Which regions?"] {
            ask["related"]
                .as_array_mut()
                .unwrap()
                .push(json!({"question":question,"body":"Not specified in the brief."}));
        }
        tools::validate_arguments(&schema, &ask).unwrap();
        rt.ask(&mut session, &ask, &tx).unwrap();
        let mut replies = session
            .clarification_round
            .iter()
            .map(|path| RoundReply {
                path: path.clone(),
                hash: crate::records::read(&w, path).unwrap().hash,
                answer: None,
                withdraw: false,
            })
            .collect::<Vec<_>>();
        assert_eq!(replies.len(), 4);
        assert_eq!(session.round_questions().count(), 4);
        replies[0].answer = Some("Operations lead".into());
        let hash = std::mem::take(&mut replies[1].hash);
        assert!(
            session
                .submit_round(&rt.workspace, &rt.store, &replies)
                .is_err()
        );
        assert!(session.questions[0].answer.is_none());
        replies[1].hash = hash;
        session
            .submit_round(&rt.workspace, &rt.store, &replies)
            .unwrap();
        let saved: Session = rt.store.load(&session.id).unwrap();
        assert_eq!(
            saved
                .history
                .iter()
                .filter(|v| v.to_string().contains("Operations lead"))
                .count(),
            1
        );
        assert!(saved.questions[1].answer.is_none());
        assert!(saved.questions.iter().all(|q| !q.resolved));
        assert!(
            crate::records::read(&w, &replies[1].path).unwrap().metadata["answer_path"].is_null()
        );
        rt.ask(
            &mut session,
            &json!({"question":"Which date?","body":"The schedule lacks a review date."}),
            &tx,
        )
        .unwrap();
        rt.chat_instruction(&mut session, "Review the brief first", &[])
            .unwrap();
        assert!(session.questions.last().unwrap().answer.is_none());
    }

    #[test]
    fn rewind_explains_each_protected_state_and_only_counts_open_questions() {
        let cfg = config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let mut s = Session::new(&cfg, "workflow").unwrap();
        s.history
            .push(json!({"role":"user","content":"Original request\n\n[Application source locator: 01_Sources/Assets/USER-test.md; SHA256: digest; answer target: none]"}));
        for (status, instruction) in [
            (Status::Running, "running turn"),
            (Status::WaitingApproval, "approval picker"),
            (Status::WaitingDraftReview, "draft preview"),
            (Status::WaitingClarification, "F12"),
            (Status::NeedsReconciliation, "/reconcile"),
        ] {
            s.status = status;
            assert!(
                s.fork_at(0, &cfg)
                    .unwrap_err()
                    .to_string()
                    .contains(instruction)
            );
        }
        s.status = Status::Ready;
        s.questions.push(Question {
            path: "07_Decisions/QUESTION-A.md".into(),
            question: "Who approves?".into(),
            answer: Some("Coordinator".into()),
            resolved: false,
            withdrawn: false,
        });
        s.pending.push(Call {
            id: "test".into(),
            execution_id: None,
            name: "read_document".into(),
            arguments: "{}".into(),
        });
        let reason = s.check_rewind().unwrap_err().to_string();
        assert!(
            reason.contains("read_document")
                && reason.contains("QUESTION-A")
                && reason.contains("F9")
        );
        s.questions[0].withdrawn = true;
        s.pending.clear();
        s.deferred_steering = Some(
            serde_json::from_value(
                json!({"id":"c","turn_id":"t","received_at":"now","text":"Change the wording"}),
            )
            .unwrap(),
        );
        assert!(
            s.check_rewind()
                .unwrap_err()
                .to_string()
                .contains("steering message")
        );
        s.deferred_steering = None;
        let branch = s.fork_at(0, &cfg).unwrap();
        assert_ne!(s.id, branch.id);
        assert_eq!(s.history.len(), 1);
        assert!(branch.history.is_empty());
    }

    #[test]
    fn rewind_recovers_submitted_text_without_application_control_messages() {
        let cfg = config(
            "http://127.0.0.1:9".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let mut session = Session::new(&cfg, "workflow").unwrap();
        let captured = |text: &str, target: &str| {
            json!({
                "role":"user","content":format!("{text}\n\n[Application source locator: 01_Sources/Assets/USER-test.md; SHA256: digest; answer target: {target}]")
            })
        };
        session.history = vec![
            captured("Actual answer", "07_Decisions/QUESTION-test.md"),
            captured(&format!("{STEERING_HISTORY_INTRO}User correction"), "none"),
            json!({"role":"user","content":"[Application control: continue independently]"}),
            json!({"role":"user","content":"Ordinary Chat input"}),
        ];
        session
            .rewind_contexts
            .insert(3, RewindContext::capture(&session));
        assert_eq!(session.rewind_prompt(0), Some("Actual answer"));
        assert_eq!(session.rewind_prompt(1), Some("User correction"));
        assert_eq!(session.rewind_prompt(2), None);
        assert_eq!(session.rewind_prompt(3), Some("Ordinary Chat input"));
    }

    #[tokio::test]
    async fn rewind_cannot_carry_task_progress_into_a_new_session() {
        let (_dir, w) = fixture();
        let cfg = config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let rt = Runtime::open(w, cfg.clone()).await.unwrap();
        let mut original = Session::new(&cfg, "workflow").unwrap();
        rt.input(&mut original, "First task").unwrap();
        let first = original.task_status(&rt.workspace).unwrap().unwrap();
        rt.input(&mut original, "Second task").unwrap();
        let mut branch = original.fork_at(1, &cfg).unwrap();
        assert!(branch.task_status(&rt.workspace).unwrap().is_none());
        rt.input(&mut branch, "First task").unwrap();
        let replacement = branch.task_status(&rt.workspace).unwrap().unwrap();
        assert_ne!(replacement.id, first.id);
        assert!(replacement.artifacts.is_empty());
    }

    #[test]
    fn rewinding_the_first_message_still_requires_consent_to_transfer_its_draft() {
        let old = config(
            "http://127.0.0.1:1000/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let new = config(
            "http://127.0.0.1:1001/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let mut session = Session::new(&old, "workflow").unwrap();
        session.history.push(json!({
            "role":"user","content":"Original input\n\n[Application source locator: 01_Sources/Assets/USER-test.md; SHA256: digest; answer target: none]"
        }));
        let branch = session.fork_at(0, &new).unwrap();
        assert!(branch.history.is_empty());
        assert!(branch.check_provider_transfer(&new).is_err());
        assert!(branch.check_provider_transfer(&old).is_ok());
        assert!(
            Session::new(&new, "workflow")
                .unwrap()
                .check_provider_transfer(&new)
                .is_ok()
        );
    }

    #[tokio::test]
    async fn restart_reconciles_only_the_interrupted_execution_with_the_reused_wire_id() {
        let (_dir, workspace) = fixture();
        let cfg = config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let runtime = Runtime::open(workspace, cfg.clone()).await.unwrap();
        let mut session = Session::new(&cfg, "workflow").unwrap();
        assert_eq!(
            runtime
                .reconcile(&mut session, "Observed outcome")
                .unwrap_err()
                .to_string(),
            "No unknown operation awaiting reconciliation"
        );
        let mut calls = ["list_documents", "read_document"].map(|name| Call {
            id: "call_0".into(),
            execution_id: None,
            name: name.into(),
            arguments: if name == "read_document" {
                json!({"path":"00_Governance/Project.md"}).to_string()
            } else {
                "{}".into()
            },
        });
        for (i, call) in calls.iter_mut().enumerate() {
            session
                .record_tool_executions(std::slice::from_mut(call))
                .unwrap();
            session.history.push(json!({"role":"assistant","tool_calls":[{"id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments}}]}));
            runtime
                .store
                .begin_call(&session.id, call.local_id(), &call.name, &call.arguments)
                .unwrap();
            if i == 0 {
                runtime
                    .store
                    .finish_call(&session.id, call.local_id(), "completed", "First result")
                    .unwrap();
                runtime
                    .provider
                    .append_tool(&mut session.history, call, "First result");
            }
        }
        session.pending.push(calls[1].clone());
        session.status = Status::Running;
        runtime.save(&session).unwrap();
        let mut resumed: Session = runtime.store.load(&session.id).unwrap();
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        runtime
            .run(&mut resumed, None, &tx, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(resumed.status, Status::NeedsReconciliation);
        runtime
            .reconcile(&mut resumed, "Observed the second request")
            .unwrap();
        let ledger = runtime.store.calls(&session.id).unwrap();
        assert_eq!(ledger.len(), 2);
        assert_eq!(ledger[0].result.as_deref(), Some("First result"));
        assert_eq!(ledger[1].status, "reconciled");
        assert!(
            ledger[1]
                .result
                .as_ref()
                .unwrap()
                .contains("Observed the second request")
        );
        assert_eq!(resumed.history.last().unwrap()["tool_call_id"], "call_0");
        let durable: Session = runtime.store.load(&session.id).unwrap();
        assert!(durable.pending.is_empty());
    }

    #[tokio::test]
    async fn persisted_session_states_keep_their_run_spelling_and_continuation_rules() {
        let (_dir, w) = fixture();
        let cfg = config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let mut session = Session::new(&cfg, "workflow").unwrap();
        let rt = Runtime::open(w, cfg).await.unwrap();
        // An existing project run is updated for every persisted execution state.
        session.status = Status::NeedsReconciliation;
        rt.write_run(&session).unwrap();
        use Status::*;
        for (state, session_json, run_status, after_continue) in [
            (Ready, "ready", "ready", Ready),
            (Running, "running", "running", Running),
            (
                WaitingClarification,
                "waiting_clarification",
                "waitingclarification",
                WaitingClarification,
            ),
            (
                WaitingApproval,
                "waiting_approval",
                "waitingapproval",
                WaitingApproval,
            ),
            (
                WaitingDraftReview,
                "waiting_draft_review",
                "waitingdraftreview",
                WaitingDraftReview,
            ),
            (
                NeedsReconciliation,
                "needs_reconciliation",
                "needsreconciliation",
                NeedsReconciliation,
            ),
            (Completed, "completed", "completed", Ready),
            (Failed, "failed", "failed", Ready),
            (Cancelled, "cancelled", "cancelled", Ready),
            (LimitReached, "limit_reached", "limitreached", Ready),
        ] {
            session.status = state;
            rt.save(&session).unwrap();
            let payload: Value = rt.store.load(&session.id).unwrap();
            assert_eq!(payload["status"], session_json);
            let mut reloaded: Session = rt.store.load(&session.id).unwrap();
            assert_eq!(reloaded.status, state);
            rt.write_run(&reloaded).unwrap();
            let (frontmatter, _) =
                parse_note(&rt.workspace.read(&session.run_path()).unwrap()).unwrap();
            assert_eq!(frontmatter["workflow_status"], run_status);
            reloaded.request_continue();
            assert_eq!(reloaded.status, after_continue);
        }
    }
}
