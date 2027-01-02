//! A response belongs to exactly the interaction that was shown. The
//! adapters validate against the saved session under the workspace lock.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionKind {
    RequestInput,
    RequestConfirmation,
    Recovery,
}

#[derive(Debug, Serialize)]
pub struct Interaction {
    pub version: u8,
    pub id: String,
    pub session_id: String,
    pub operation_id: String,
    pub call_id: String,
    pub kind: InteractionKind,
    pub details: Value,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub id: String,
    pub response: Action,
}
#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Text { question: String, text: String },
    Selection { question: String, index: usize },
    Defer { question: String },
    Decline { question: String },
    Approve {},
    Deny {},
    Discard {},
    Reconcile { outcome: String },
}
impl Session {
    /// Only on reopen under the workspace writer lock. A lost process may
    /// have saved Running before an operation was journalled or dispatched.
    pub fn inspect_interruption(&mut self, store: &Store) -> Result<()> {
        if !self.is_chat() {
            return Ok(());
        }
        if let Some(call) = self.pending.first() {
            if let Some((state, result)) = self.pending_receipt(store, call)? {
                self.status =
                    if matches!(state.as_str(), "completed" | "reconciled") && result.is_some() {
                        Status::Ready
                    } else {
                        Status::NeedsReconciliation
                    };
            } else if self.status == Status::Running {
                self.status = Status::Ready;
            }
        }
        Ok(())
    }
    pub fn advisory_plan(&self) -> &[Value] {
        self.chat.as_ref().map_or(&[], |c| &c.plan)
    }
    pub fn interaction(&self) -> Option<Interaction> {
        let chat = self.chat.as_ref()?;
        let call = self.pending.first()?;
        use InteractionKind::*;
        let (kind, details) = match self.status {
            Status::WaitingClarification => {
                let items = chat.waiting.as_ref()?["items"]
                    .as_array()?
                    .iter()
                    .filter(|item| item["reply"].is_null())
                    .map(
                        |item| json!({"path":item["path"],"sha":item["sha"],"input":item["input"]}),
                    )
                    .collect::<Vec<_>>();
                (RequestInput, json!({"items":items}))
            }
            Status::WaitingApproval | Status::WaitingDraftReview => (
                RequestConfirmation,
                json!({"tool":call.name,"preview":chat.display,"draft":self.draft_preview}),
            ),
            Status::NeedsReconciliation
            | Status::Failed
            | Status::Cancelled
            | Status::LimitReached
            | Status::Ready => (
                Recovery,
                json!({"operation":call,"requires_observation":self.status==Status::NeedsReconciliation,"discard_requested":self.discard_after_reconcile}),
            ),
            _ => return None,
        };
        let version = 1;
        let id = hash(
            &serde_json::to_vec(&(
                version,
                &self.id,
                kind,
                &self.pending,
                &details,
                &chat.confirmation,
                &chat.waiting,
                &self.pending_approval,
            ))
            .ok()?,
        );
        Some(Interaction {
            version,
            id,
            kind,
            session_id: self.id.clone(),
            operation_id: call.local_id().into(),
            call_id: call.id.clone(),
            details,
        })
    }
    pub fn verify_interaction(&self, id: &str, kind: InteractionKind) -> Result<()> {
        ensure!(
            self.interaction()
                .is_some_and(|i| i.id == id && i.kind == kind),
            "Stale interaction. Inspect this session again."
        );
        Ok(())
    }
    pub fn check_response(&self, response: Response) -> Result<Action> {
        use InteractionKind::*;
        let kind = match response.response {
            Action::Text { .. }
            | Action::Selection { .. }
            | Action::Defer { .. }
            | Action::Decline { .. } => RequestInput,
            Action::Approve {} | Action::Deny {} => RequestConfirmation,
            Action::Discard {}
                if matches!(
                    self.status,
                    Status::WaitingApproval | Status::WaitingDraftReview
                ) =>
            {
                RequestConfirmation
            }
            Action::Discard {} => {
                ensure!(
                    self.status != Status::NeedsReconciliation,
                    "Inspect the dispatched operation first"
                );
                Recovery
            }
            Action::Reconcile { .. } => {
                ensure!(
                    self.status == Status::NeedsReconciliation,
                    "No unknown operation"
                );
                Recovery
            }
        };
        self.verify_interaction(&response.id, kind)?;
        Ok(response.response)
    }
}
