//! Standalone recovery of an exact question file, independent of its session and scope.
use super::{PROFILE, safe_target, withdrawn, write_version};
use crate::{
    records,
    runtime::{Session, Status},
    store::Store,
    vault_paths,
    workspace::{self, Document, Workspace, WorkspaceLock, hash},
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

pub(super) const REASON: &str = "operator_forced_withdrawal";
const SNAPSHOTS: &str = "07_Decisions/Snapshots/Question-Withdrawals";

pub(crate) fn is_forced(question: &Document) -> bool {
    question.metadata["withdrawal_reason"] == REASON && withdrawn(question)
}

pub(crate) fn snapshot_location(path: &str, version: &str) -> Result<(String, String)> {
    let identity = hash(&serde_json::to_vec(&(path, version))?);
    Ok((format!("{SNAPSHOTS}/{identity}.md"), identity))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Review {
    pub path: String,
    pub title: String,
    pub current_status: Option<String>,
    pub replacement_id: Option<String>,
    pub repair_frontmatter: bool,
    pub backup_path: String,
    pub review_sha256: String,
}

impl Review {
    pub fn open(w: &Workspace, path: &str) -> Result<Self> {
        Ok(load(w, path)?.0)
    }

    pub fn apply(&self, w: &Workspace, lock: &WorkspaceLock) -> Result<()> {
        lock.verify(w)?;
        let (review, mut question, original) = load(w, &self.path)?;
        ensure!(
            review.review_sha256 == self.review_sha256,
            "Question withdrawal review changed. Open a new review."
        );
        if let Some(id) = review.replacement_id {
            question.metadata["id"] = json!(id);
        }
        question.metadata["workflow_status"] = json!("withdrawn");
        question.metadata["withdrawn_by"] = json!("local-user");
        question.metadata["withdrawn_at"] = json!(records::timestamp());
        question.metadata["withdrawal_reason"] = json!(REASON);
        question.metadata["withdrawal_operation_id"] = json!(Uuid::new_v4());
        question.metadata["withdrawal_backup_path"] = json!(&review.backup_path);
        let replacement = workspace::note(question.metadata.clone(), &question.body)?;
        let archived = w.path(&review.backup_path)?;
        if archived.try_exists()? {
            ensure!(
                workspace::hash(w.read(&review.backup_path)?.as_bytes()) == question.hash,
                "The archived original differs from the reviewed question"
            );
        } else {
            workspace::atomic_create(&archived, original.as_bytes())
                .context("Could not preserve the original question")?;
        }
        write_version(w, &question, &replacement)
            .with_context(|| format!("Original question preserved at {}", review.backup_path))
    }
}

/// A batch is limited to open records with an explicit owner. Ambiguous legacy
/// records can still be recovered with the separately reviewed, exact-path command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionReview {
    pub session_id: String,
    saved_version: String,
    pub questions: Vec<(String, Review)>,
}

impl SessionReview {
    pub fn open(w: &Workspace, store: &Store, session_id: &str) -> Result<Self> {
        let session: Session = store.load(session_id)?;
        ensure!(session.id == session_id, "Saved session identity changed");
        session.require_withdrawal_recovery()?;
        ensure!(
            !session.has_pending_round_answer(),
            "Open F12 to recover the pending answer first"
        );
        ensure!(
            session.pending.is_empty()
                && !matches!(
                    session.status,
                    Status::Running
                        | Status::WaitingApproval
                        | Status::WaitingDraftReview
                        | Status::NeedsReconciliation
                ),
            "Finish or reconcile the pending Chat operation before batch withdrawal"
        );
        let mut questions = Vec::new();
        for doc in records::Records::load(w)?.active {
            if super::can_withdraw(&doc, session_id, false) {
                let (review, current, _) = load(w, &doc.path)?;
                ensure!(
                    doc.hash == current.hash,
                    "Question changed during review: {}",
                    doc.path
                );
                questions.push((doc.id.context("Question has no ID")?, review));
            }
        }
        Ok(Self {
            session_id: session.id.clone(),
            saved_version: hash(&serde_json::to_vec(&session)?),
            questions,
        })
    }

    pub fn apply(
        &self,
        w: &Workspace,
        store: &Store,
        lock: &WorkspaceLock,
        active_id: &str,
    ) -> Result<Session> {
        lock.verify(w)?;
        ensure!(
            self.session_id == active_id && !self.questions.is_empty(),
            "Select the originating Chat and review its open questions again"
        );
        ensure!(
            Self::open(w, store, active_id)? == *self,
            "The session or its open questions changed. Run /force-withdraw-question --all to review again."
        );
        for (index, (id, review)) in self.questions.iter().enumerate() {
            review.apply(w, lock).with_context(|| format!(
                "Withdrew {index} of {} reviewed questions before stopping at {id} ({}). Earlier withdrawals retain their backups. Run /force-withdraw-question --all to review the remaining questions.",
                self.questions.len(), review.path
            ))?;
        }
        let mut session: Session = store.load(active_id)?;
        session.refresh_questions(w).and_then(|()| store.save(active_id, &session))
            .context("Reviewed questions withdrawn and backed up; reopen the saved Chat to refresh its question state")?;
        Ok(session)
    }
}

fn load(w: &Workspace, path: &str) -> Result<(Review, Document, String)> {
    safe_target(w, path)?;
    let path = w
        .path(path)?
        .strip_prefix(&w.root)?
        .to_str()
        .context("Question path must be UTF-8")?
        .replace(std::path::MAIN_SEPARATOR, "/");
    ensure!(
        !Path::new(&path)
            .iter()
            .any(vault_paths::excluded_document_component),
        "Expected an active managed question path"
    );
    let original = w.read(&path)?;
    let (question, repair_frontmatter) = match records::parse_document(&path, &original) {
        Ok(d) => (d, false),
        Err(e) => (
            recover_question(&path, &original)
                .with_context(|| format!("Could not identify a question in {path}: {e:#}"))?,
            true,
        ),
    };
    ensure!(question.kind == "question", "Expected a question at {path}");
    ensure!(
        !withdrawn(&question),
        "Question is already withdrawn: {path}"
    );

    let (backup_path, identity) = snapshot_location(&path, &question.hash)?;
    let replacement_id = match &question.id {
        Some(id) if records::identifier(id).is_ok() && !duplicate_id(w, &path, id)? => None,
        _ => Some(format!("Q-WITHDRAWN-{}", &identity[..32])),
    };
    let review = Review {
        backup_path,
        review_sha256: hash(&serde_json::to_vec(&(
            "pm-agent-force-question-withdrawal-v1",
            &identity,
            &replacement_id,
        ))?),
        path,
        title: question.title.clone(),
        current_status: question.metadata["workflow_status"]
            .as_str()
            .map(str::to_owned),
        replacement_id,
        repair_frontmatter,
    };
    Ok((review, question, original))
}

fn duplicate_id(w: &Workspace, path: &str, id: &str) -> Result<bool> {
    let mut duplicate = false;
    w.visit_documents(&[], |other, _| {
        if !duplicate
            && other != path
            && records::MANAGED
                .iter()
                .any(|root| Path::new(&other).starts_with(root))
            && records::read(w, &other).is_ok_and(|doc| doc.id.as_deref() == Some(id))
        {
            duplicate = true;
        }
        Ok(())
    })?;
    Ok(duplicate)
}

fn recover_question(path: &str, original: &str) -> Result<Document> {
    let (mut metadata, body) =
        workspace::parse_note(original).map_or_else(|_| recover_flat_properties(original), Ok)?;
    ensure!(
        metadata["type"] == "question",
        "Expected an identifiable question"
    );
    // Rewrite recoverable properties in the flat format used for managed records.
    metadata.as_object_mut().unwrap().retain(|key, _| {
        key.as_bytes()
            .first()
            .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
            && key
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
    });
    metadata["clarification_schema"] = json!(PROFILE);
    Ok(Document {
        path: path.into(),
        title: metadata["title"].as_str().unwrap_or(path).into(),
        kind: "question".into(),
        id: metadata["id"].as_str().map(str::to_owned),
        hash: hash(original.as_bytes()),
        metadata,
        body,
    })
}

fn recover_flat_properties(original: &str) -> Result<(Value, String)> {
    let normalized = original
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n");
    let rest = normalized
        .strip_prefix("---\n")
        .context("Missing frontmatter")?;
    let (head, body) = rest
        .split_once("\n---\n")
        .or_else(|| rest.strip_suffix("\n---").map(|head| (head, "")))
        .context("Missing frontmatter terminator")?;
    // Inspect only a unique top-level type declaration. A body mentioning a question
    // or conflicting type declarations is insufficient to authorize recovery.
    let types = head
        .lines()
        .filter(|line| {
            line.split_once(':')
                .is_some_and(|(key, _)| key.trim_end().trim_matches(['\'', '"']) == "type")
        })
        .collect::<Vec<_>>();
    let [kind] = types.as_slice() else {
        anyhow::bail!("Expected one unambiguous question type declaration")
    };
    let (mut meta, _) = workspace::parse_note(&format!("---\n{kind}\n---\n"))?;
    for key in ["id", "title", "language", "session_id"]
        .into_iter()
        .chain(super::RESPONSE_FIELDS.iter().copied())
    {
        let mut lines = head
            .lines()
            .filter(|line| line.split_once(':').is_some_and(|(name, _)| name == key));
        if let Some(line) = lines.next()
            && lines.next().is_none()
            && let Ok((property, _)) = workspace::parse_note(&format!("---\n{line}\n---\n"))
        {
            meta[key] = property[key].clone();
        }
    }
    Ok((meta, body.to_owned()))
}
