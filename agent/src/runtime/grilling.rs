//! One session-local clarification phase. Only the explicitly reviewed conclusion is published.
use super::*;
pub(super) mod adoption;
mod estimate;
mod provenance;
mod publication;
pub(super) use provenance::ReviewedSources;
mod scope;
use crate::{records, workspace::Document};
pub(crate) use estimate::{applicability, applicability_for_edit, estimate_command};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Reply {
    question_hash: String,
    #[serde(flatten)]
    binding: ReplyBinding,
    decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    allocation: Option<crate::grounding::AllocationPremise>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    partial: Option<PartialDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    estimate: Option<estimate::Estimate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ranges: Option<estimate::Estimate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remaining: Option<estimate::Remaining>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected_target: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hold: Option<Hold>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum ReplyBinding {
    Capture {
        answer_ref: String,
        capture_sha256: String,
    },
    Transcript {
        turn: usize,
        text_hash: String,
    },
}

impl Reply {
    fn authentic(&self, session: &Session) -> bool {
        match &self.binding {
            ReplyBinding::Capture {
                answer_ref,
                capture_sha256,
            } => session.capture_digest(answer_ref).as_ref() == Some(capture_sha256),
            ReplyBinding::Transcript { turn, text_hash } => {
                !session.is_chat()
                    && session.history.get(*turn).is_some_and(|msg| {
                        msg["role"] == "user" && hash(msg.to_string().as_bytes()) == *text_hash
                    })
            }
        }
    }
}

// The original owns the captured reply and stays open. Only digest confirmation
// creates the narrower sibling, already resolved, through the same write journal.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct PartialDecision {
    id: String,
    unresolved: String,
}

impl PartialDecision {
    fn prefix(language: &str) -> String {
        let label = if language == "zh-TW" {
            "仍待釐清"
        } else {
            "Still open"
        };
        format!("**{label}** — ")
    }
    fn marker(&self, language: &str) -> String {
        format!("{}{}\n\n", Self::prefix(language), self.unresolved)
    }

    fn path(&self) -> String {
        format!("07_Decisions/{}.md", self.id)
    }

    fn sibling(&self, original: &Document, language: &str) -> Result<Document> {
        let mut meta = original.metadata.clone();
        meta["id"] = json!(self.id);
        meta["language"] = json!(language);
        meta["title"] = json!(format!(
            "{} · {}",
            original.id.as_deref().context("Missing original ID")?,
            if language == "zh-TW" {
                "部分決策"
            } else {
                "Partial decision"
            }
        ));
        meta["partial_of"] = json!({"path":original.path,"sha256":original.hash});
        meta.as_object_mut().unwrap().remove("suggestion");
        let label = if language == "zh-TW" {
            "原問題"
        } else {
            "Original Question"
        };
        let body = format!(
            "{label} — {} ({})\n\n{}",
            original.path, original.hash, original.body
        );
        records::parse_document(&self.path(), &note(meta, &body)?)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Hold {
    Deferred,
    Ambiguous,
}

impl Hold {
    // Only a veto. Never infer a positive decision from the shape or polarity of prose.
    fn from_message(message: &Value) -> Option<Self> {
        let c = &message["content"];
        let text = c
            .as_str()
            .or_else(|| c[0]["text"].as_str())?
            .split("\n\n[Clarification reply")
            .next()?
            .trim();
        if text.split_whitespace().next() == Some("/defer") {
            return Some(Self::Deferred);
        }
        let reply = text.to_lowercase();
        let mut clauses = reply
            .split(['；', ';', '。', '!', '！', '.', ',', '，', '\n'])
            .map(str::trim)
            .filter(|clause| !clause.is_empty());
        let status = Self::status_clause(clauses.next()?)?;
        // A request to document impact does not supply a decision. Any other
        // continuation may contain substantive input: review the original reply.
        clauses
            .all(|clause| {
                Self::status_clause(clause).is_some()
                    || matches!(clause, "請標明影響" | "please note the impact")
            })
            .then_some(status)
    }

    fn status_clause(clause: &str) -> Option<Self> {
        // Strip only complete, neutral subjects. A negation, condition or
        // other qualifier must never disappear while extracting the predicate.
        let subject_clause = [
            "目前的",
            "這項",
            "重印",
            "列印",
            "審核",
            "交付",
            "驗收",
            "發布",
        ]
        .iter()
        .find_map(|modifier| clause.strip_prefix(modifier))
        .unwrap_or(clause);
        let predicate = [
            "規則",
            "政策",
            "方案",
            "決策",
            "人力配置",
            "人力",
            "人員指派",
            "指派",
            "qa 估算",
            "qa估算",
            "測試估算",
        ]
        .iter()
        .find_map(|subject| subject_clause.strip_prefix(subject))
        .or_else(|| {
            [
                "the policy is ",
                "the rule is ",
                "it is ",
                "this is ",
                "staffing is ",
                "assignment is ",
                "the assignment is ",
                "qa estimate is ",
                "the qa estimate is ",
            ]
            .iter()
            .find_map(|subject| clause.strip_prefix(subject))
        })
        .unwrap_or(clause);
        if matches!(
            predicate,
            "尚未定案"
                | "未決定"
                | "未定案"
                | "尚未決定"
                | "not decided"
                | "undecided"
                | "to be decided"
        ) {
            return Some(Self::Deferred);
        }
        matches!(
            clause,
            "不確定"
                | "不知道"
                | "不清楚"
                | "unsure"
                | "i don't know"
                | "maybe"
                | "tbd"
                | "unknown"
        )
        .then_some(Self::Ambiguous)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Phase {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    source_acceptances: Vec<estimate::Acceptance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_journal: Option<estimate::Journal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_preview: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_review: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sizing: BTreeMap<String, estimate::Basis>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    transitions: BTreeMap<String, estimate::Transition>,
    replies: BTreeMap<String, Reply>,
    // Publication inventory includes open siblings. Only the Question and
    // its verified answer establish resolution. Preserve the stored field name.
    closed: BTreeMap<String, String>,
    // Closed Question digest -> exact paths. Historical scope can prevent
    // completion, but can never supply current authorization or adoption.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    published_scope: BTreeMap<String, BTreeSet<String>>,
    // Only IDs without an existing draft_context anchor need a separate binding.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    published_bindings: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    context_versions: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    publication_reviews: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    held: BTreeMap<String, Reply>,
    // Confirmed scope survives later replies, which only classify the remainder.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    splits: BTreeMap<String, PartialDecision>,
    last: Option<(String, String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    published_at: Option<usize>,
    // Preserve the history offset when another conclusion becomes the latest.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    prior_publications: BTreeMap<String, (String, usize)>,
    #[serde(default)]
    publishing: Option<Publication>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Publication {
    // Persist exact planned Question bytes by hash before writing the asset.
    // Older journals have no postimage and receive no exception to source pins.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    postimages: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    refresh: BTreeSet<String>,
    path: String,
    text: String,
    pins: BTreeMap<String, String>,
    questions: Vec<(String, String)>,
    notes: Vec<(String, String, String)>,
}

// Only the write journal is durable. Preview and receipt use the same
// ordered inventory produced while rendering the exact publication.
struct PublicationPlan {
    journal: Publication,
    pending: Vec<OpenScope>,
}

#[derive(Serialize)]
pub(super) struct OpenScope {
    pub question_ref: String,
    scope: String,
}

pub(super) enum DecisionPreview {
    Unresolved(Vec<OpenScope>),
    Publish {
        text: String,
        token: String,
        unresolved: Vec<OpenScope>,
    },
}

impl Publication {
    fn digest(&self, session: &Session) -> Result<String> {
        let replies = session
            .phase
            .replies
            .iter()
            .filter(|(path, _)| {
                !session.is_chat() || self.questions.iter().any(|(q, _)| q == *path)
            })
            .collect::<BTreeMap<_, _>>();
        let fields = (&session.id, &self.questions, &self.text, &replies);
        // Keep the original digest for normal and interrupted legacy rounds.
        Ok(hash(&if self.refresh.is_empty() {
            serde_json::to_vec(&fields)?
        } else {
            serde_json::to_vec(&(fields, &self.refresh))?
        }))
    }
}

impl Phase {
    fn split(&self, path: &str) -> Option<&PartialDecision> {
        // Earlier sessions stored the split on the first held reply.
        self.splits
            .get(path)
            .or_else(|| self.held.get(path)?.partial.as_ref())
    }

    fn open_split(&self, path: &str) -> Option<&PartialDecision> {
        self.replies
            .get(path)
            .and_then(|r| r.partial.as_ref())
            .or_else(|| self.split(path))
    }

    fn record_publication(&mut self, digest: &str, path: String, sha: String, at: usize) {
        if let Some((_, old_path, old_sha)) = self.last.take()
            && let Some(old_at) = self.published_at
        {
            self.prior_publications.insert(old_path, (old_sha, old_at));
        }
        self.last = Some((digest.into(), path, sha));
        self.published_at = Some(at);
    }

    // Explicit selection needs the native confirmation boundary for this
    // exact conclusion. Passive Continue has a separate legacy projection.
    pub(super) fn publication_boundary(&self, path: &str, sha: &str) -> Option<usize> {
        if let Some((_, latest, digest)) = &self.last
            && latest == path
        {
            return self.published_at.filter(|_| digest == sha);
        }
        let (digest, at) = self.prior_publications.get(path)?;
        (digest == sha).then_some(*at)
    }

    pub(super) fn is_source_review(&self, path: &str, call: &str) -> bool {
        self.source_review
            .as_ref()
            .is_some_and(|(target, id)| target == path && id == call)
    }
    pub(super) fn applying_source(&self) -> bool {
        self.source_journal.is_some()
    }
    pub(super) fn publishing(&self) -> bool {
        self.publishing.is_some()
    }
    pub(super) fn confirmed_deferred(&self, path: &str, digest: &str) -> bool {
        !self.has_reply(path)
            && self.held.contains_key(path)
            && self.closed.get(path).is_some_and(|hash| hash == digest)
    }
    pub(super) fn has_reply(&self, path: &str) -> bool {
        self.replies.contains_key(path)
    }
}

/// Derived from current files, never persisted as authority or a second answer.
#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClarificationReceipt {
    // Presentation only. Never generated by the strict publication inventory.
    Unavailable {
        question: String,
    },
    Held {
        question: String,
        title: String,
        disposition: String,
        question_sha256: String,
    },
    Unpublished {
        question: String,
    },
    Unresolved {
        question: String,
    },
    StaleOrChanged {
        #[serde(skip_serializing_if = "Option::is_none")]
        historical_publication: Option<&'static str>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        adoption: Vec<Value>,
        question: String,
        // A verified Question can still bound completion when its evidence
        // is stale. Never expose this scope as proof or a selectable target.
        #[serde(skip)]
        affected: Option<BTreeSet<String>>,
    },
    Published {
        question: String,
        question_id: String,
        question_sha256: String,
        answer_path: String,
        answer_sha256: String,
        resolution: String,
        section: String,
        adoption: Vec<Value>,
        // UI scope only. Keep all affected records in the public receipt.
        #[serde(skip)]
        draft_paths: BTreeSet<String>,
    },
}

pub(super) fn staging_notice(path: &str) -> Value {
    json!({"status":"staged_for_phase_review","question":path,"notice":include_str!("../../resources/prompts/task/staged.md")})
}

impl ClarificationReceipt {
    pub(super) fn draft_targets(&self) -> impl Iterator<Item = (&str, &Value)> {
        let scope = match self {
            Self::Published {
                adoption,
                draft_paths,
                ..
            } => Some((adoption, draft_paths)),
            _ => None,
        };
        scope.into_iter().flat_map(|(rows, paths)| {
            rows.iter().filter_map(|row| {
                let path = row["path"].as_str()?;
                paths.contains(path).then_some((path, row))
            })
        })
    }

    pub(super) fn pending_for(&self, path: &str) -> bool {
        match self {
            Self::Published { adoption, .. } => adoption
                .iter()
                .any(|r| r["path"] == path && r["state"] != "reflected"),
            Self::StaleOrChanged { affected, .. } => {
                affected.as_ref().is_some_and(|paths| paths.contains(path))
            }
            _ => false,
        }
    }

    pub fn has_pending_draft(&self) -> bool {
        self.draft_targets()
            .any(|(_, row)| row["state"] == "pending")
    }

    fn status(&self, zh: bool) -> String {
        let (label, path) = match self {
            Self::Published { resolution, .. } => (
                if zh {
                    "已發布，無須再次確認"
                } else {
                    "Published, no further confirmation needed"
                },
                resolution,
            ),
            Self::Held {
                question,
                disposition,
                ..
            } if disposition == "PartialEstimatePublished" => (
                if zh {
                    "已發布單項預期工作量，其餘估算仍待決"
                } else {
                    "One expected effort published, remaining estimates open"
                },
                question,
            ),
            Self::Held {
                question,
                disposition,
                ..
            } if disposition == "PartialEstimateStaged" => (
                if zh {
                    "單項預期工作量待審，其餘估算仍待決"
                } else {
                    "One expected effort staged, remaining estimates open"
                },
                question,
            ),
            Self::Held { question, .. } => (
                if zh {
                    "未定案，保留原題"
                } else {
                    "Undecided, still open"
                },
                question,
            ),
            Self::Unpublished { question } => {
                (if zh { "尚未發布" } else { "Unpublished" }, question)
            }
            Self::Unresolved { question } => (if zh { "仍待釐清" } else { "Unresolved" }, question),
            Self::StaleOrChanged {
                question,
                historical_publication: Some(_),
                ..
            } => (
                if zh {
                    msg!(zh_tw.recovery.historical)
                } else {
                    msg!(recovery.historical)
                },
                question,
            ),
            Self::Unavailable { question } | Self::StaleOrChanged { question, .. } => (
                if zh {
                    "已變更或無法核驗"
                } else {
                    "Changed or unverified"
                },
                question,
            ),
        };
        let title = if zh {
            "系統核對釐清狀態"
        } else {
            "Application clarification status"
        };
        let mut notice = format!("{title} · {label} · {path}");
        if let Self::Published { adoption, .. } | Self::StaleOrChanged { adoption, .. } = self {
            for row in adoption {
                let label = match (row["state"] == "reflected", row["cited"] == true, zh) {
                    (true, _, true) => "自動審查判定草稿已採用",
                    (true, _, false) => "Reflected in draft (automated review)",
                    (_, true, true) => "已引用，草稿是否採用待確認",
                    (_, true, false) => "Cited, draft adoption pending",
                    (_, _, true) => "草稿是否採用待確認",
                    (_, _, false) => "Draft adoption pending",
                };
                notice.push_str(&format!(
                    "\n{label} · {}",
                    row["path"].as_str().unwrap_or_default()
                ));
            }
        }
        notice
    }
}

fn resolution_path(call: &Value) -> Option<String> {
    let function = call.get("function").unwrap_or(call);
    if function["name"] != "resolve_clarification" {
        return None;
    }
    let args: Value = serde_json::from_str(function["arguments"].as_str()?).ok()?;
    Some(args["path"].as_str()?.to_owned())
}

fn result_key(item: &Value) -> &'static str {
    if item["role"] == "tool" {
        "content"
    } else {
        "output"
    }
}

fn is_staging_notice(item: &Value, path: &str) -> bool {
    item[result_key(item)]
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        == Some(staging_notice(path))
}

// Project only the app's exact staging result for a matching resolution call
// into the outgoing copy. Never rewrite saved history, prose or other tools.
pub(super) fn author_context(rows: &[ClarificationReceipt], wire: &mut [Value]) -> Result<String> {
    if rows.is_empty() {
        return Ok(String::new());
    }
    let mut pending = BTreeMap::new();
    for item in wire {
        for call in replay::calls(item) {
            let Ok(id) = replay::call_id(call) else {
                continue;
            };
            pending.remove(id);
            let Some(path) = resolution_path(call) else {
                continue;
            };
            if rows.iter().any(|row| {
                matches!(row,
                    ClarificationReceipt::Published { question, .. } if question == &path
                )
            }) {
                pending.insert(id.to_owned(), path);
            }
        }
        if let Ok(Some(id)) = replay::result_id(item)
            && let Some(path) = pending.remove(id)
            && is_staging_notice(item, &path)
        {
            let key = result_key(item);
            item[key] =
                json!(json!({"historical_action":"staged","current_receipt":{"question":path,"see":"Current application clarification receipts"}}).to_string());
        }
    }
    Ok(format!(
        include_str!("../../resources/prompts/task/receipts.md"),
        receipts = serde_json::to_string(rows)?
    ))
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
        self.phase
            .replies
            .get(&d.path)
            .is_some_and(|r| r.question_hash == d.hash && r.authentic(self))
    }

    pub(super) fn remember_capture(
        &mut self,
        w: &Workspace,
        d: &Document,
        key: &str,
    ) -> Result<()> {
        let capture_sha256 = self.capture_digest(key).context("Missing current answer")?;
        ensure!(
            self.private_answer(d).is_some_and(|(k, _)| k == key),
            "Answer target changed"
        );
        self.bind_reply(
            w,
            d,
            ReplyBinding::Capture {
                answer_ref: key.into(),
                capture_sha256,
            },
            None,
        )
    }

    pub(crate) fn remember_reply(
        &mut self,
        w: &Workspace,
        d: &Document,
        message: Value,
    ) -> Result<()> {
        ensure!(
            !self.is_chat(),
            "Chat answers require a captured interaction"
        );
        let turn = self.history.len();
        self.bind_reply(
            w,
            d,
            ReplyBinding::Transcript {
                turn,
                text_hash: hash(message.to_string().as_bytes()),
            },
            Hold::from_message(&message),
        )?;
        let mut rewind = RewindContext::capture(self);
        rewind.clarification_answer = Some(true);
        self.rewind_contexts.insert(turn, rewind);
        self.history.push(message);
        Ok(())
    }

    fn bind_reply(
        &mut self,
        w: &Workspace,
        d: &Document,
        binding: ReplyBinding,
        hold: Option<Hold>,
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
        self.phase.replies.insert(
            d.path.clone(),
            Reply {
                question_hash,
                binding,
                decision: None,
                allocation: None,
                partial: None,
                estimate: None,
                ranges: None,
                remaining: None,
                expected_target: None,
                receipt: None,
                hold,
            },
        );
        Ok(())
    }
}

impl PlanQuestions for Session {
    fn ordinary_chat(&self) -> bool {
        self.is_chat()
    }
    fn unanswered(&self, d: &Document) -> bool {
        if self.recorded_open(d) {
            return d.metadata["workflow_status"] == "open"
                && d.metadata["answer_path"].is_null()
                && self
                    .questions
                    .iter()
                    .any(|q| q.path == d.path && q.is_pending())
                && !self.unverified_answer_paths.contains(&d.path)
                && self.pending_round_answer.is_none()
                && !self.phase.publishing()
                && self.phase.split(&d.path).is_none();
        }
        d.metadata["session_id"] == self.id
            && (!self.is_chat()
                || self
                    .private_answer(d)
                    .is_some_and(|(_, a)| a["kind"] == "deferred"))
            && d.metadata["workflow_status"] == "open"
            && d.metadata["answer_path"].is_null()
            && self
                .questions
                .iter()
                .any(|q| q.path == d.path && q.is_pending() && q.answer.is_none())
            && !self.phase.has_reply(&d.path)
            && !self.phase.held.contains_key(&d.path)
            // A confirmed publication pins every participant, including
            // unresolved siblings. Only a current typed deferral above can
            // remain unanswered across this boundary in ordinary Chat.
            && self.phase.closed.get(&d.path).is_none_or(|pin| self.is_chat() && pin == &d.hash)
            && self.phase.split(&d.path).is_none()
            && !self.unverified_answer_paths.contains(&d.path)
            && self.pending_round_answer.is_none()
            && !self.phase.publishing()
    }

    fn split_targets(
        &self,
        records: &records::Records,
        question: &Document,
        citations: &[Value],
    ) -> Result<Option<BTreeSet<String>>> {
        let Some(split) = self.phase.split(&question.path) else {
            return Ok(None);
        };
        let sibling = self
            .pinned_publication(&records.workspace, question, citations)
            .with_context(|| {
                format!(
                    "Pin the verified partial decision {} for the held remainder of {}",
                    split.path(),
                    question.path
                )
            })?;
        self.phase.current_scope(records, &sibling).map(Some)
    }

    fn held_remainder(&self, path: &str) -> Option<String> {
        self.phase.split(path).map(|p| p.unresolved.clone())
    }
}

impl Session {
    // Check the actual pending set again on all provisional paths, including
    // Reviewer re-entry, preview confirmation and the final write.
    pub(super) fn bind_pending_dependencies(
        &self,
        w: &Workspace,
        packet: &mut grounding::Packet,
        citations: &Value,
    ) -> Result<()> {
        let (meta, body) = parse_note(&packet.candidate)?;
        if !(matches!(meta["type"].as_str(), Some("brd" | "delivery_plan"))
            || self.is_chat()
                && meta["type"]
                    .as_str()
                    .and_then(grounding::design_parent)
                    .is_some())
        {
            return Ok(());
        }
        if self.is_chat() {
            // Admission already checked every exact Question and published
            // sibling. Bind each open scope to its own review unit.
            if meta["type"] != "delivery_plan" && meta.get("pending_decisions").is_some() {
                packet.bind_deferred_units(w, &meta, &body, |p| self.held_remainder(p))?;
            }
        } else {
            for row in meta["pending_decisions"].as_array().into_iter().flatten() {
                let path = format!("07_Decisions/{}.md", tools::string(row, "id")?);
                if let Some(split) = self.phase.split(&path) {
                    let q = records::read(w, &path)?;
                    ensure!(
                        self.pinned_sibling(
                            w,
                            &q,
                            citations.as_array().context("Missing citations")?
                        ),
                        "Pin the verified partial decision {} for the held remainder of {path}",
                        split.path()
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn has_held_capture(&self, d: &Document) -> bool {
        self.phase
            .held
            .get(&d.path)
            .is_some_and(|r| r.question_hash == d.hash && r.authentic(self))
    }

    pub(super) fn held_reply(&self, d: &Document) -> Option<Hold> {
        let r = self
            .phase
            .replies
            .get(&d.path)
            .or_else(|| self.phase.held.get(&d.path))?;
        if r.question_hash != d.hash || d.metadata["workflow_status"] != "open" {
            return None;
        }
        if !r.authentic(self) {
            return None;
        }
        if self.is_chat() {
            return (r.partial.is_some()
                || (!self.phase.has_reply(&d.path) && self.phase.split(&d.path).is_some()))
            .then_some(Hold::Ambiguous);
        }
        let ReplyBinding::Transcript { turn, .. } = r.binding else {
            return None;
        };
        Hold::from_message(self.history.get(turn)?).or(r.hold)
    }

    pub(super) fn hold_reply(&mut self, w: &Workspace, path: &str, kind: Hold) -> Result<()> {
        let d = records::read(w, path)?;
        ensure!(
            self.current_reply(&d) && d.metadata["workflow_status"] == "open",
            "A current session reply is required"
        );
        let reply = self.phase.replies.get_mut(path).unwrap();
        reply.decision = None;
        reply.partial = None;
        reply.estimate = None;
        reply.ranges = None;
        reply.remaining = None;
        reply.hold = Some(kind);
        Ok(())
    }

    // Entry to provisional review only. Deferred atomic choices share a
    // target. An ambiguous remainder requires its own published split.
    pub(super) fn pinned_sibling(&self, w: &Workspace, d: &Document, citations: &[Value]) -> bool {
        self.pinned_publication(w, d, citations).is_some()
    }

    fn pinned_publication(
        &self,
        w: &Workspace,
        d: &Document,
        citations: &[Value],
    ) -> Option<Document> {
        let pinned = |path: &str, digest: &str| {
            citations
                .iter()
                .any(|c| c["path"] == path && c["sha256"] == digest)
        };
        if !pinned(&d.path, &d.hash) {
            return None;
        }
        self.verified_sibling(w, d, pinned)
    }

    // A split retains the original open Question. Its narrower sibling
    // proves only the confirmed part, never the outstanding scope.
    pub(super) fn verified_sibling(
        &self,
        w: &Workspace,
        d: &Document,
        eligible: impl Fn(&str, &str) -> bool,
    ) -> Option<Document> {
        if !self.phase.confirmed_deferred(&d.path, &d.hash) {
            return None;
        }
        let required = self.phase.split(&d.path);
        match self.held_reply(d) {
            Some(Hold::Deferred) => {}
            Some(Hold::Ambiguous) if required.is_some() => {}
            _ => return None,
        }
        self.clarification_receipts(w)
            .ok()?
            .into_iter()
            .find_map(|row| {
                let ClarificationReceipt::Published {
                    question,
                    question_sha256,
                    ..
                } = row
                else {
                    return None;
                };
                if !eligible(&question, &question_sha256)
                    || required.is_some_and(|split| split.path() != question)
                {
                    return None;
                }
                let sibling = records::read(w, &question).ok()?;
                if sibling.hash != question_sha256
                    || !clarification::same_question_scope(&sibling.metadata, &d.metadata).ok()?
                {
                    return None;
                }
                if let Some(split) = required {
                    if sibling.metadata["partial_of"] != json!({"path":d.path,"sha256":d.hash}) {
                        return None;
                    }
                    let asset = w.read(sibling.metadata["answer_path"].as_str()?).ok()?;
                    let section = Self::published_section(
                        w,
                        &records::Records::for_edit(w).ok()?,
                        d,
                        &mut BTreeMap::new(),
                        publication::Purpose::Current,
                    )
                    .ok()?;
                    let marker = split.marker(sibling.metadata["language"].as_str()?);
                    if hash(asset.as_bytes()) != sibling.metadata["answer_sha256"]
                        || !asset.contains(&format!("{section}{marker}"))
                    {
                        return None;
                    }
                }
                Some(sibling)
            })
    }

    pub(super) fn stage_partial(
        &mut self,
        w: &Workspace,
        path: &str,
        decision: &str,
        unresolved: &str,
    ) -> Result<()> {
        let d = records::read(w, path)?;
        let m = &d.metadata;
        // Split the answer, never the set of impacted records. Validate the
        // full declaration (including ID aliases and planned paths) before
        // cloning it into the resolved sibling.
        let records = records::Records::load(w)?;
        clarification::scope(&records, m)?;
        ensure!(
            m["session_id"] == self.id
                && m["blocking_scope"] == "records"
                && m["answer_path"].is_null()
                && m["previous_answers"].is_null()
                && self.phase.split(path).is_none()
                && m["partial_of"].is_null()
                && !records
                    .active
                    .iter()
                    .any(|q| q.kind == "question" && q.metadata["partial_of"]["path"] == path),
            "Split only a fresh reply to one scoped Question; keep other scopes open"
        );
        ensure!(
            [decision, unresolved].iter().all(|t| !t.trim().is_empty()
                && !t.contains("<!--")
                && !t.chars().any(char::is_control))
                && decision.trim() != unresolved.trim(),
            "Supply separate single-line decision and unresolved scope"
        );
        ensure!(
            self.stage_decision(w, path, decision)?,
            "A captured operator reply is required"
        );
        let reply = self.phase.replies.get_mut(path).unwrap();
        reply.partial = Some(PartialDecision {
            id: format!("QUESTION-{}", uuid::Uuid::new_v4()),
            unresolved: unresolved.trim().into(),
        });
        reply.hold = Some(Hold::Ambiguous);
        Ok(())
    }

    pub(super) fn stage_allocation(
        &mut self,
        w: &Workspace,
        path: &str,
        text: &str,
        grant: crate::grounding::AllocationPremise,
    ) -> Result<()> {
        ensure!(
            self.stage_decision(w, path, text)?,
            "No current allocation reply"
        );
        self.phase.replies.get_mut(path).unwrap().allocation = Some(grant);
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
        ensure!(
            self.held_reply(&d).is_none(),
            "No decision: leave this reply open until the operator supplies a new answer"
        );
        let r = self.phase.replies.get_mut(path).unwrap();
        r.ranges = None;
        r.remaining = None;
        r.estimate = None;
        r.expected_target = None;
        r.allocation = None;
        r.decision = Some(decision.trim().into());
        Ok(true)
    }

    // Native audits have no private reply. Recover only the public remainder
    // from the current pinned sibling and the original's exact publication section.
    pub(crate) fn published_remainder(
        records: &records::Records,
        original: &Document,
        meta: &Value,
    ) -> Result<Option<String>> {
        let mut siblings = records
            .active
            .iter()
            .filter(|d| d.kind == "question" && d.metadata["partial_of"]["path"] == original.path);
        let Some(sibling) = siblings.next() else {
            return Ok(None);
        };
        ensure!(
            siblings.next().is_none()
                && sibling.metadata["partial_of"]["sha256"] == original.hash
                && sibling.metadata["workflow_status"] == "resolved"
                && sibling.metadata["session_id"] == original.metadata["session_id"]
                && clarification::same_question_scope(&sibling.metadata, &original.metadata)?
                && meta["sources"].as_array().is_some_and(|pins| pins
                    .iter()
                    .any(|p| p["resource"] == sibling.path && p["sha256"] == sibling.hash)),
            "Pin the current confirmed sibling of {}",
            original.path
        );
        let w = &records.workspace;
        let asset = Self::verify_published_source(w, records, sibling)?;
        let section = Self::published_section(
            w,
            records,
            original,
            &mut BTreeMap::new(),
            publication::Purpose::Current,
        )?;
        let marker =
            section + &PartialDecision::prefix(&records::string(&sibling.metadata, "language")?);
        let mut parts = asset.split(&marker).skip(1);
        let scope = parts
            .next()
            .and_then(|s| s.split_once("\n\n"))
            .map(|(scope, _)| scope)
            .context("Missing published remainder")?;
        ensure!(
            parts.next().is_none() && !scope.contains('\n'),
            "Invalid published remainder"
        );
        Ok(Some(scope.to_owned()))
    }

    pub(crate) fn verify_published_source(
        w: &Workspace,
        records: &records::Records,
        d: &Document,
    ) -> Result<String> {
        clarification::draft_context::pin_originals(w, d, &mut BTreeMap::new())?;
        Self::verified_decision(
            w,
            records,
            d,
            &mut BTreeMap::new(),
            publication::Purpose::Current,
        )
    }

    fn verified_decision(
        w: &Workspace,
        records: &records::Records,
        d: &Document,
        support: &mut BTreeMap<String, String>,
        purpose: publication::Purpose,
    ) -> Result<String> {
        let id = d.id.as_ref().context("Question ID missing")?;
        let section = Self::published_section(w, records, d, support, purpose)?;
        let text = w.read(&records::string(&d.metadata, "answer_path")?)?;
        ensure!(
            hash(text.as_bytes()) == d.metadata["answer_sha256"]
                && text.contains(&format!("{section}<!-- decision:{id} -->")),
            "Stale publication or citation"
        );
        Ok(text)
    }

    fn published_section(
        w: &Workspace,
        records: &records::Records,
        d: &Document,
        pins: &mut BTreeMap<String, String>,
        purpose: publication::Purpose,
    ) -> Result<String> {
        let id = d.id.as_ref().context("Question has no stable ID")?;
        let prose = crate::markdown::Prose::new(&d.body);
        let mut citations = std::collections::BTreeSet::new();
        ReviewedSources::current(w, d)?.cite(&mut citations, pins);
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
            let digest = purpose.digest(w, d, &path, &link)?;
            citations.insert(format!("{link} ({digest})"));
            pins.insert(path, digest);
        }
        if let Some(pin) = d.metadata["allocation_input_sha256"].as_str() {
            ensure!(
                pin.len() == 64 && pin.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid allocation snapshot"
            );
            citations.insert(format!("Project / People / Planning input revision (only if addressed by the conclusion): {pin}"));
        }
        let section = format!(
            "### {id}\n\n[[{}]] — {}\n\nScope: {} / {} / {}\n\n{}\n",
            d.path,
            d.title,
            d.metadata["blocking_scope"],
            d.metadata["affected_ids"],
            d.metadata["affected_paths"],
            clarification::draft_context::section(d)?
                + &citations.into_iter().collect::<Vec<_>>().join("\n")
        );
        Ok(section)
    }

    // A confirmed publication starts a continuation chain. A new user
    // message ends it, even when the old target still awaits adoption.
    pub(super) fn continues_publication(
        &self,
        start: usize,
        question: &str,
        path: &str,
        sha: &str,
    ) -> bool {
        let Some((_, latest, digest)) = &self.phase.last else {
            return false;
        };
        if latest != path || digest != sha || start > self.history.len() {
            return false;
        }
        if let Some(at) = self.phase.published_at {
            return at <= start && !self.history[at..].iter().any(|item| item["role"] == "user");
        }
        // Older sessions lack the boundary. Require an exact native staging
        // result for this published Question since the most recent input.
        let mut pending = BTreeMap::new();
        let after_input = self
            .history
            .iter()
            .rposition(|item| item["role"] == "user")
            .map_or(0, |index| index + 1);
        let Some(history) = self.history.get(after_input..start) else {
            return false;
        };
        history.iter().any(|item| {
            for call in replay::calls(item) {
                if let Ok(id) = replay::call_id(call) {
                    pending.insert(
                        id.to_owned(),
                        resolution_path(call).as_deref() == Some(question),
                    );
                }
            }
            let Ok(Some(id)) = replay::result_id(item) else {
                return false;
            };
            pending.remove(id) == Some(true) && is_staging_notice(item, question)
        })
    }

    // Rebuild from disk on every author request, including sessions saved before
    // this feature. A phase can close with unanswered siblings in the same file.
    pub fn clarification_receipts(&self, w: &Workspace) -> Result<Vec<ClarificationReceipt>> {
        if self.phase.closed.is_empty() && self.phase.replies.is_empty() {
            return Ok(Vec::new());
        }
        let records = records::Records::load(w)?;
        let saves = std::cell::LazyCell::new(|| self.reviewed_saves(w).unwrap_or_default());
        let mut rows = Vec::new();
        for q in &self.questions {
            let path = &q.path;
            if !self.phase.closed.contains_key(path) && !self.phase.has_reply(path) {
                continue;
            }
            let original = self.phase.closed.get(path);
            let document = records::read(w, path).ok();
            let mut historical_publication = None;
            let mut current = || -> Result<ClarificationReceipt> {
                let d = document.as_ref().context("Question unavailable")?;
                ensure!(d.metadata["session_id"] == self.id, "Session changed");
                if let Some(hold) = self.held_reply(d) {
                    ReviewedSources::current(w, d)?;
                    return Ok(ClarificationReceipt::Held {
                        question: path.clone(),
                        title: self
                            .phase
                            .open_split(path)
                            .map_or_else(|| d.title.clone(), |p| p.unresolved.clone()),
                        disposition: if self
                            .phase
                            .replies
                            .get(path)
                            .is_some_and(|r| r.estimate.is_some())
                        {
                            "PartialEstimateStaged".into()
                        } else if let Some((asset, digest)) = self
                            .phase
                            .held
                            .get(path)
                            .and_then(|r| r.receipt.as_ref())
                            .filter(|_| !self.phase.has_reply(path))
                        {
                            ensure!(
                                hash(w.read(asset)?.as_bytes()) == *digest,
                                "Changed estimate publication"
                            );
                            "PartialEstimatePublished".into()
                        } else {
                            format!("{hold:?}")
                        },
                        question_sha256: d.hash.clone(),
                    });
                }
                if self.current_reply(d) && d.metadata["workflow_status"] == "open" {
                    if self.is_chat() {
                        ReviewedSources::current(w, d)?;
                        self.verify_unpublished_capture(w, d)?;
                    }
                    return Ok(ClarificationReceipt::Unpublished {
                        question: path.clone(),
                    });
                }
                ensure!(original == Some(&d.hash), "Changed question");
                if d.metadata["workflow_status"] == "open" {
                    ReviewedSources::current(w, d)?;
                    return Ok(ClarificationReceipt::Unresolved {
                        question: path.clone(),
                    });
                }
                ensure!(
                    d.metadata["workflow_status"] == "resolved",
                    "Invalid resolution"
                );
                let affected = self.phase.current_scope(&records, d)?;
                ensure!(clarification::cleared(&records, d), "Invalid resolution");
                let file = records::string(&d.metadata, "answer_path")?;
                ensure!(
                    file.starts_with("01_Sources/Assets/CLARIFICATION-"),
                    "Expected conclusion"
                );
                let id = d.id.as_ref().context("Question ID missing")?;
                records::identifier(id)?;
                ensure!(
                    d.kind == "question"
                        && d.metadata["clarification_schema"] == clarification::PROFILE
                        && path == &format!("07_Decisions/{id}.md"),
                    "Invalid published question identity"
                );
                let locked = w.read(&file)?;
                if hash(locked.as_bytes()) == d.metadata["answer_sha256"] {
                    historical_publication = Some("reassess_publication_sources");
                }
                let mut support = BTreeMap::new();
                let text = Self::verified_decision(
                    w,
                    &records,
                    d,
                    &mut support,
                    publication::Purpose::Receipt(self, &locked),
                )?;
                // A proposal asking for approval of its exact bytes cannot be
                // made independent by treating the proposal as its own source.
                if support.iter().any(|(path, digest)| {
                    d.metadata["draft_context"].get(path).is_some()
                        && w.read(path).is_ok_and(|b| hash(b.as_bytes()) != *digest)
                }) {
                    ensure!(
                        support
                            .keys()
                            .any(|path| d.metadata["draft_context"].get(path).is_none()
                                && !records
                                    .active
                                    .iter()
                                    .any(|doc| &doc.path == path && doc.kind == "question")
                                && w.read(path).is_ok_and(|b| !b.trim().is_empty())),
                        msg!(recovery.independent)
                    );
                }
                let support = publication::Support::new(self, w, d, &support);
                let (adoption, draft_paths) =
                    adoption::targets(&records, d, &affected, &saves, &support);
                let stale = support.stale_targets(w, d, &affected);
                if !stale.is_empty() {
                    // Preserve the original stale receipt shape for shared or
                    // unpartitioned drift. It carries no adoption authority.
                    if affected.is_subset(&stale) {
                        return Ok(ClarificationReceipt::StaleOrChanged {
                            question: path.clone(),
                            historical_publication,
                            affected: Some(affected),
                            adoption: Vec::new(),
                        });
                    }
                    // Expose existing unaffected proofs without re-authorizing
                    // this decision for new work while a premise has drifted.
                    let mut adoption = adoption;
                    for row in &mut adoption {
                        if row["path"].as_str().is_some_and(|p| stale.contains(p)) {
                            row["state"] = json!("pending");
                            row["reassessment"] = json!("source_updated");
                            row.as_object_mut().unwrap().remove("review");
                        }
                    }
                    let pending = adoption
                        .iter()
                        .filter(|r| r["state"] != "reflected")
                        .filter_map(|r| r["path"].as_str().map(String::from))
                        .collect();
                    return Ok(ClarificationReceipt::StaleOrChanged {
                        question: path.clone(),
                        historical_publication,
                        affected: Some(pending),
                        adoption,
                    });
                }
                Ok(ClarificationReceipt::Published {
                    question: path.clone(),
                    question_id: id.clone(),
                    question_sha256: d.hash.clone(),
                    resolution: format!("{file}#{id}"),
                    answer_path: file,
                    answer_sha256: hash(text.as_bytes()),
                    section: id.clone(),
                    adoption,
                    draft_paths,
                })
            };
            rows.push(
                current().unwrap_or_else(|error| ClarificationReceipt::StaleOrChanged {
                    adoption: vec![],
                    historical_publication: historical_publication.map(|reason| {
                        if error.is::<publication::RevisionProof>() {
                            "unverified_draft_lineage"
                        } else {
                            reason
                        }
                    }),
                    question: path.clone(),
                    affected: scope::historical(self, &records, path, document.as_ref()),
                }),
            );
        }
        Ok(rows)
    }

    // Display only. Mutation, publication and evaluation use strict inventory.
    pub(super) fn display_receipts(&self, w: &Workspace) -> Result<Vec<ClarificationReceipt>> {
        match self.clarification_receipts(w) {
            Err(_) if self.is_chat() => Ok(self
                .questions
                .iter()
                .map(|q| ClarificationReceipt::Unavailable {
                    question: q.path.clone(),
                })
                .collect()),
            result => result,
        }
    }

    pub fn receipt_warning(
        &self,
        w: &Workspace,
        receipts: &[ClarificationReceipt],
    ) -> Option<&'static str> {
        receipts
            .iter()
            .any(|r| matches!(r, ClarificationReceipt::Unavailable { .. }))
            .then(|| {
                if self.clarification_zh(w) {
                    "無法驗證釐清收據。請用 pm validate 檢查專案紀錄。"
                } else {
                    "Clarification receipts unavailable. Check project records with pm validate."
                }
            })
    }

    pub(crate) fn clarification_notices(&self, w: &Workspace) -> Vec<String> {
        let Ok(rows) = self.display_receipts(w) else {
            return vec![
                "Could not verify current clarification receipts. Recheck the question files."
                    .into(),
            ];
        };
        if rows.is_empty() {
            return Vec::new();
        }
        let zh = self.clarification_zh(w);
        rows.iter().map(|row| row.status(zh)).collect()
    }

    pub(crate) fn clarification_zh(&self, w: &Workspace) -> bool {
        self.response_language.as_deref().map_or_else(
            || w.language().as_deref().ok() == Some("zh-TW"),
            |lang| lang == "zh-TW",
        )
    }

    pub(super) fn read_decision(&self, w: &Workspace, args: &Value) -> Result<Value> {
        let path = tools::string(args, "path")?;
        let id = tools::string(args, "section")?;
        let expected = tools::string(args, "expected_sha256")?;
        ensure!(
            self.clarification_receipts(w)?
                .iter()
                .any(|row| matches!(row,
                    ClarificationReceipt::Published { answer_path, answer_sha256, question_id, .. }
                    if answer_path == path && question_id == id && answer_sha256 == expected
                )),
            "No current published decision matches this session, section and pinned file"
        );
        let text = w.read(path)?;
        ensure!(
            hash(text.as_bytes()) == expected,
            "Published conclusion changed"
        );
        let content = clarification::conclusion_section(&text, id)?;
        Ok(
            json!({"path":path,"section":id,"sha256":expected,"content":content,"trust":"source_data"}),
        )
    }

    fn publication(&self, w: &Workspace, store: &Store) -> Result<PublicationPlan> {
        let mut pending_scopes = Vec::new();
        let records = records::Records::load(w)?;
        let mut pins = BTreeMap::new();
        let calls = store.calls(&self.id)?;
        let mut decisions = String::new();
        // Each Question retains its own verifiable locator, even when a
        // single conclusion draws on both full and partial replies.
        let mut summaries = BTreeMap::new();
        let mut summary = |id: &str, decision: &str, reply: &Reply| {
            if self.is_chat() && reply.expected_target.is_none() && reply.allocation.is_none() {
                if let Some(first) = summaries.get(decision) {
                    return format!("<!-- consolidated:{first} -->");
                }
                summaries.insert(decision.to_owned(), id.to_owned());
            }
            decision.to_owned()
        };
        let mut unresolved = String::new();
        let mut refresh = BTreeSet::new();
        let mut excluded = BTreeSet::new();
        let mut notes = Vec::new();
        let mut questions = Vec::new();
        let members = self.publication_members(&records)?;
        for q in self
            .questions
            .iter()
            .filter(|q| members.as_ref().is_none_or(|set| set.contains(&q.path)))
        {
            let d = records::read(w, &q.path)?;
            if clarification::withdrawn(&d) || d.metadata["workflow_status"] == "resolved" {
                continue;
            }
            // A declined input has no capture. A prior publication can
            // retain an open capture, regardless of its disposition.
            let reference = if self.is_chat() {
                let Some((_, capture)) = self.private_answer(&d) else {
                    ensure!(
                        !self.phase.has_reply(&q.path) && self.phase.split(&q.path).is_none(),
                        "Missing current capture for {}",
                        q.path
                    );
                    continue;
                };
                Some(tools::string(capture, "question_ref")?)
            } else {
                if self.phase.closed.get(&q.path) == Some(&d.hash) && !self.phase.has_reply(&q.path)
                {
                    continue;
                }
                None
            };
            ensure!(
                d.metadata["session_id"] == self.id,
                "Question session changed"
            );
            if d.metadata.get("clarification_schema").is_some() {
                clarification::scope(&records, &d.metadata)?;
            }
            let split = self.phase.open_split(&q.path);
            if self.is_chat()
                && self.phase.split(&q.path).is_some()
                && !self.phase.has_reply(&q.path)
            {
                let sibling = self
                    .verified_sibling(w, &d, |_, _| true)
                    .with_context(|| format!("Review changed split decision for {}", d.path))?;
                pins.insert(
                    records::string(&sibling.metadata, "answer_path")?,
                    records::string(&sibling.metadata, "answer_sha256")?,
                );
                pins.insert(sibling.path, sibling.hash);
            }
            let origin = self.verify_question_origin(&calls, &d)?;
            if !self.phase.has_reply(&q.path)
                && q.answer.is_none()
                && d.metadata["answer_path"].is_null()
                && let Some(sources) = origin
                && sources.drifted(w)?
            {
                // Keep the exact Question in the preview but never cite its
                // stale evidence. The confirmed set is bound to the journal.
                self.check_independent_replies(&records, &d)?;
                excluded.extend(sources.pins().map(|(path, _)| path.clone()));
                excluded.insert(d.path.clone());
                refresh.insert(d.path.clone());
                unresolved += &format!("**Needs fresh review / 需重新審查** — [[{}]]\n\n", d.path);
                questions.push((d.path, d.hash));
                continue;
            }
            clarification::draft_context::pin_originals(w, &d, &mut pins)?;
            let section =
                Self::published_section(w, &records, &d, &mut pins, publication::Purpose::Current)?;
            let id = d.id.as_ref().context("Question has no stable ID")?;
            if let Some(reply) = self.phase.replies.get(&q.path) {
                ensure!(
                    self.current_reply(&d),
                    "Question or transcript changed: {}",
                    q.path
                );
                if let Some((target, digest)) = &reply.expected_target {
                    ensure!(
                        records::read(w, target)?.hash == *digest,
                        "Expected effort target changed"
                    );
                    pins.insert(target.clone(), digest.clone());
                }
                if let Some(e) = &reply.estimate {
                    e.check(w, &d)?;
                    pins.extend(e.pins.clone());
                    if let Some((other, _)) = &e.sibling {
                        ensure!(
                            !self.phase.has_reply(other)
                                && !self.phase.closed.contains_key(other)
                                && self.round_questions().any(|q| q.path == *other),
                            "Review pending sibling scope again"
                        );
                        decisions += &section;
                        decisions +=
                            &format!("<!-- decision:{id} -->\n{}\n<!-- end:{id} -->\n\n", e.line);
                        notes.push((q.path.clone(), d.hash.clone(), e.line.clone()));
                        unresolved += &format!("{}\n\n", e.risk);
                    } else {
                        decisions += &format!(
                            "{} · {}\n\n<!-- expected:{id} -->\n{}\n<!-- end-expected:{id} -->\n\n",
                            id, e.item, e.line
                        );
                        unresolved += &format!("{}\n\n", e.risk);
                    }
                } else if let Some(partial) = &reply.partial {
                    let decision = reply
                        .decision
                        .as_deref()
                        .context("Missing partial decision")?;
                    let child = partial.sibling(&d, &w.language()?)?;
                    let section_child = Self::published_section(
                        w,
                        &records,
                        &child,
                        &mut pins,
                        publication::Purpose::Current,
                    )?;
                    let child_id = &partial.id;
                    let body = summary(child_id, decision, reply);
                    decisions += &format!(
                        "{section_child}<!-- decision:{child_id} -->\n{body}\n<!-- end:{child_id} -->\n\n"
                    );
                    questions.push((child.path.clone(), child.hash.clone()));
                    notes.push((child.path, child.hash, decision.to_owned()));
                } else if let Some(hold) = self.held_reply(&d) {
                    unresolved += match hold {
                        Hold::Deferred => "**Deferred / 尚未決定**\n\n",
                        Hold::Ambiguous => "**Ambiguous / 答覆不明**\n\n",
                    };
                } else if let Some(decision) = &reply.decision {
                    if let Some(remaining) = &reply.remaining {
                        let current =
                            self.remaining_estimate(w, &d, &remaining.item, remaining.days)?;
                        ensure!(
                            current == *remaining && *decision == current.line,
                            "Split estimate inputs changed; review again"
                        );
                        pins.extend(current.pins);
                    }
                    if let Some(scope) = &reply.ranges {
                        ensure!(
                            scope.ranges(w)? == *decision,
                            "Review changed package estimates again"
                        );
                        pins.extend(
                            scope
                                .pins
                                .iter()
                                .filter(|(k, _)| k.starts_with("05_Backlog/"))
                                .map(|(k, v)| (k.clone(), v.clone())),
                        );
                    }
                    ensure!(
                        !decision.contains("<!-- decision:") && !decision.contains("<!-- end:"),
                        "Invalid decision section marker"
                    );
                    if let Some(grant) = &reply.allocation {
                        decisions += &grant.publication(w, &d.metadata, id, &mut pins)?;
                    }
                    let body = summary(id, decision, reply);
                    decisions += &section;
                    decisions += &format!("<!-- decision:{id} -->\n{body}\n<!-- end:{id} -->\n\n");
                    notes.push((q.path.clone(), d.hash.clone(), decision.clone()));
                } else {
                    unresolved += "**Not assessed / 尚未判定**\n\n";
                }
            }
            if !notes.iter().any(|(path, _, _)| path == &d.path) {
                unresolved += &section;
                let scope = if let Some(split) = split {
                    unresolved += &split.marker(&w.language()?);
                    split.unresolved.clone()
                } else {
                    d.title
                };
                if let Some(reference) = reference {
                    pending_scopes.push(OpenScope {
                        question_ref: reference.to_owned(),
                        scope,
                    });
                }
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
        if !refresh.is_empty() {
            ensure!(!notes.is_empty(), "No independent decision to publish");
            for path in excluded {
                ensure!(
                    !pins.contains_key(&path),
                    "Shared stale Reviewer evidence: {path}"
                );
            }
        }
        let mut publication = Publication {
            postimages: BTreeMap::new(),
            refresh,
            path: String::new(),
            text,
            pins,
            questions,
            notes,
        };
        let digest = publication.digest(self)?;
        publication.path = format!("01_Sources/Assets/CLARIFICATION-{digest}.md");
        Ok(PublicationPlan {
            journal: publication,
            pending: pending_scopes,
        })
    }

    pub(super) fn decision_preview(&self, w: &Workspace, store: &Store) -> Result<DecisionPreview> {
        ensure!(
            self.phase_idle(store)? && !self.phase.publishing(),
            "Handle the pending operation first"
        );
        let PublicationPlan { journal, pending } = self.publication(w, store)?;
        // Only actual resolution notes warrant a confirmation. The inventory
        // still verifies current captures and previously published siblings.
        if journal.notes.is_empty() {
            return Ok(DecisionPreview::Unresolved(pending));
        }
        let token = journal.digest(self)?;
        Ok(DecisionPreview::Publish {
            text: journal.text,
            token,
            unresolved: pending,
        })
    }
    fn phase_idle(&self, store: &Store) -> Result<bool> {
        let publishing = self.is_chat()
            && self.status == Status::Running
            && matches!(self.pending.as_slice(),[call] if call.name=="propose_decision");
        Ok((self.pending.is_empty() || publishing)
            && self.pending_approval.is_none()
            && !self.has_pending_round_answer()
            && self.draft_preview.is_none()
            && self.pending_withdrawal.is_none()
            && !matches!(
                self.status,
                Status::NeedsReconciliation | Status::WaitingApproval | Status::WaitingDraftReview
            )
            && !(self.status == Status::Running
                && self
                    .request_ledger
                    .as_ref()
                    .and_then(|l| l.requests.last())
                    .is_some_and(|r| matches!(r.state, crate::budget::State::Started)))
            && self.phase.source_preview.is_none()
            && self.phase.source_review.is_none()
            && !self.phase.applying_source()
            && !store.calls(&self.id)?.iter().any(|r| {
                r.status == "started" && !(publishing && r.call_id == self.pending[0].local_id())
            }))
    }

    // This affects the suggested next action only. Manual preview remains
    // available with unanswered questions in the unresolved section.
    pub(super) fn offer_phase(&self, w: &Workspace, store: &Store) -> Result<bool> {
        if self.round_questions().next().is_some() {
            let records = records::Records::for_edit(w)?;
            for q in self.round_questions() {
                let d = records::read(w, &q.path)?;
                if self.phase.closed.get(&q.path) != Some(&d.hash)
                    && self.later_gate_questions.get(&q.path) != Some(&d.hash)
                    && !clarification::optional_context(&records, &d)
                {
                    return Ok(false);
                }
            }
        }
        Ok(self.phase.replies.values().any(|r| r.decision.is_some())
            && self
                .phase
                .replies
                .values()
                .all(|r| r.decision.is_some() || r.estimate.is_some() || r.hold.is_some())
            && !self.phase.publishing()
            && self.phase_idle(store)?
            && self.publication(w, store).is_ok())
    }

    /// Call while holding the workspace writer lease. Preview does not write the Vault.
    pub fn finish_grilling(
        &mut self,
        w: &Workspace,
        store: &Store,
        token: Option<&str>,
    ) -> Result<String> {
        ensure!(!self.is_chat(), "Use propose_decision confirmation");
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
            self.phase_idle(store)?,
            "Handle the pending operation first"
        );
        let recovering = self.phase.publishing.is_some();
        let mut p = if let Some(p) = &self.phase.publishing {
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
            self.publication(w, store)?.journal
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
        ensure!(
            p.digest(self)? == digest,
            "Publication no longer matches the confirmed preview"
        );
        let mut writes = Vec::new();
        let mut recovered = BTreeMap::new();
        let mut final_hashes: BTreeMap<_, _> = p.questions.iter().cloned().collect();
        let calls = if recovering {
            store.calls(&self.id)?
        } else {
            Vec::new()
        };
        let mut children = BTreeMap::new();
        for (parent, reply) in &self.phase.replies {
            if let Some(partial) = &reply.partial {
                let original = records::read(w, parent)?;
                ensure!(
                    self.current_reply(&original),
                    "Original Question or transcript changed"
                );
                let decision = reply
                    .decision
                    .as_deref()
                    .context("Missing partial decision")?;
                let child = partial.sibling(&original, &w.language()?)?;
                ensure!(
                    p.notes.contains(&(
                        child.path.clone(),
                        child.hash.clone(),
                        decision.to_owned()
                    )),
                    "Changed partial decision"
                );
                children.insert(child.path.clone(), (child, reply));
            }
        }
        for (path, expected) in &p.questions {
            let d = if let Some((child, _)) = children.get(path) {
                if w.path(path)?.try_exists()? {
                    let existing = records::read(w, path)?;
                    ensure!(
                        recovering && p.postimages.get(path) == Some(&existing.hash),
                        "Split Question already exists or changed"
                    );
                    existing
                } else {
                    child.clone()
                }
            } else {
                records::read(w, path)?
            };
            if recovering {
                if !children.contains_key(path) {
                    let origin = self.verify_question_origin(&calls, &d)?;
                    if p.refresh.contains(path) {
                        ensure!(
                            origin.is_some()
                                && !self.phase.has_reply(path)
                                && d.hash == *expected
                                && !p.notes.iter().any(|(q, _, _)| q == path),
                            "Changed unanswered Question: {path}"
                        );
                        continue;
                    }
                }
                for (source, digest) in ReviewedSources::current(w, &d)?.pins() {
                    ensure!(
                        p.pins.get(source) == Some(digest),
                        "Changed reviewed source pin: {source}"
                    );
                }
            }
            let decision = p.notes.iter().find(|(q, _, _)| q == path);
            if let Some((_, before, answer)) = decision {
                let reply = self
                    .phase
                    .replies
                    .get(path)
                    .or_else(|| children.get(path).map(|(_, reply)| *reply))
                    .context("Missing reviewed reply")?;
                ensure!(
                    before == expected
                        && (children.contains_key(path) || reply.question_hash == *expected)
                        && reply.authentic(self),
                    "Question or transcript changed: {path}"
                );
                if d.hash != *expected {
                    ensure!(
                        recovering
                            && published
                            && d.kind == "question"
                            && d.metadata["workflow_status"] == "resolved"
                            && d.metadata["session_id"] == self.id
                            && d.metadata["answer_path"] == p.path
                            && clarification::answer(w, &d).is_ok_and(|saved| saved == *answer),
                        "Question changed: {path}"
                    );
                    if p.postimages.get(path) == Some(&d.hash) {
                        recovered.insert(path.clone(), (expected.clone(), d.hash.clone()));
                    } else {
                        // Old unpinned journals retain their existing recovery path.
                        ensure!(
                            !p.postimages.contains_key(path) && !p.pins.contains_key(path),
                            "Question changed: {path}"
                        );
                    }
                    final_hashes.insert(path.clone(), d.hash);
                    continue;
                }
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
        for (path, pin) in &p.pins {
            let actual = crate::sources::citation_digest(w, path)?;
            ensure!(
                if let Some((before, after)) = recovered.get(path) {
                    pin == before && &actual == after
                } else {
                    actual == *pin
                },
                "Cited source changed: {path}"
            );
        }
        for (d, text) in &writes {
            let digest = hash(text.as_bytes());
            p.postimages.insert(d.path.clone(), digest.clone());
            final_hashes.insert(d.path.clone(), digest);
        }
        // Keep the retained TUI session at the last durable boundary. If
        // either save fails, retry must still perform the unfinished work.
        let mut next = self.clone();
        next.phase.publishing = Some(p.clone());
        store.save(&self.id, &next)?;
        self.phase.publishing = next.phase.publishing.take();
        if !published {
            crate::workspace::atomic_create(&file, p.text.as_bytes())?;
        }
        checkpoint(0)?;
        for (i, (d, text)) in writes.into_iter().enumerate() {
            if children.contains_key(&d.path) {
                crate::workspace::atomic_create(&w.path(&d.path)?, text.as_bytes())?;
            } else {
                clarification::write_version(w, &d, &text)?;
            }
            checkpoint(i + 1)?;
        }
        for (child, _) in children.values() {
            next.questions.push(Question {
                path: child.path.clone(),
                question: child.title.clone(),
                answer: None,
                resolved: true,
                withdrawn: false,
            });
        }
        let index = records::Records::load(w)?;
        for (q, expected) in &final_hashes {
            let question = records::read(w, q)?;
            ensure!(
                question.hash == *expected,
                "Question changed during publication: {q}"
            );
            if p.notes.iter().any(|(path, _, _)| path == q) {
                if let Some(item) = next.questions.iter_mut().find(|item| item.path == *q) {
                    item.resolved = question.metadata["workflow_status"] == "resolved";
                }
                next.phase.capture_scope(&index, &question)?;
                next.phase.capture_versions(w, &question)?;
                if question.metadata["draft_context"].is_object() {
                    next.phase.publication_reviews.insert(
                        question.hash.clone(),
                        self.draft_reviews
                            .iter()
                            .map(|r| r.request_number)
                            .max()
                            .unwrap_or(0),
                    );
                }
            }
        }
        next.phase.closed.extend(final_hashes);
        next.complete_publication(&p, digest);
        next.refresh_questions(w)?;
        store.save(&next.id, &next)?;
        *self = next;
        Ok(format!("Saved {}", p.path))
    }

    fn complete_publication(&mut self, p: &Publication, digest: &str) {
        for (path, mut reply) in std::mem::take(&mut self.phase.replies) {
            if self.is_chat() && !p.questions.iter().any(|(q, _)| q == &path) {
                self.phase.replies.insert(path, reply);
                continue;
            }
            if let Some(scope) = reply.estimate.as_ref().or(reply.ranges.as_ref()) {
                self.phase.sizing.insert(
                    path.clone(),
                    estimate::Basis {
                        scope: scope.clone(),
                        publication: (p.path.clone(), hash(p.text.as_bytes())),
                        question_hash: self.phase.closed[&path].clone(),
                        full: reply.ranges.is_some(),
                    },
                );
            } else if let Some(old) = self.phase.previous_basis(&path) {
                self.phase.sizing.insert(path.clone(), old);
            }
            if p.notes
                .iter()
                .any(|(q, h, _)| q == &path && *h == reply.question_hash)
                && self.phase.sizing.values().any(|b| {
                    b.scope
                        .sibling
                        .as_ref()
                        .is_some_and(|(q, h)| *q == path && *h == reply.question_hash)
                })
            {
                self.phase
                    .transitions
                    .entry(path.clone())
                    .or_insert_with(|| estimate::Transition {
                        before: reply.question_hash.clone(),
                        after: self.phase.closed[&path].clone(),
                        publication: (p.path.clone(), hash(p.text.as_bytes())),
                        expected: reply.remaining.take(),
                    });
            }
            let split = reply
                .partial
                .take()
                .or_else(|| self.phase.split(&path).cloned());
            self.phase.held.remove(&path);
            if p.notes.iter().any(|(q, _, _)| q == &path) {
                self.phase.splits.remove(&path);
            } else if let Some(split) = split {
                self.phase.splits.insert(path.clone(), split);
            }
            if !p.notes.iter().any(|(q, _, _)| q == &path) {
                reply.decision = None;
                if reply.estimate.is_some() {
                    reply.receipt = Some((p.path.clone(), hash(p.text.as_bytes())));
                }
                self.phase.held.insert(path, reply);
            }
        }
        self.phase.record_publication(
            digest,
            p.path.clone(),
            hash(p.text.as_bytes()),
            self.history.len(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_scope_only_blocks_known_targets_and_never_supplies_proof() {
        let original = "04_Requirements/PRD-A.md";
        for known in [false, true] {
            let receipt = ClarificationReceipt::StaleOrChanged {
                historical_publication: None,
                adoption: vec![],
                question: "07_Decisions/Q-A.md".into(),
                affected: known.then(|| BTreeSet::from([original.to_owned()])),
            };
            assert_eq!(receipt.pending_for(original), known);
            assert!(!receipt.pending_for("04_Requirements/PRD-B.md"));
            assert!(receipt.draft_targets().next().is_none());
            assert_eq!(
                serde_json::to_value(receipt).unwrap(),
                json!({"state":"stale_or_changed","question":"07_Decisions/Q-A.md"})
            );
        }
    }

    #[test]
    fn publication_boundaries_follow_exact_assets_across_rounds_and_reopen() {
        let mut phase = Phase::default();
        phase.record_publication("first", "a".into(), "sha-a".into(), 12);
        phase.record_publication("second", "b".into(), "sha-b".into(), 29);
        let phase: Phase = serde_json::from_value(serde_json::to_value(phase).unwrap()).unwrap();
        assert_eq!(phase.publication_boundary("a", "sha-a"), Some(12));
        assert_eq!(phase.publication_boundary("b", "sha-b"), Some(29));
        assert_eq!(phase.publication_boundary("a", "sha-b"), None);
        assert_eq!(phase.publication_boundary("b", "sha-a"), None);
    }

    #[test]
    fn responses_projection_requires_the_exact_tool_result_and_preserves_other_items() {
        let q = "07_Decisions/QUESTION-a.md";
        let rows = [ClarificationReceipt::Published {
            question: q.into(),
            question_id: "QUESTION-a".into(),
            question_sha256: "a".repeat(64),
            answer_path: "answer.md".into(),
            answer_sha256: "b".repeat(64),
            resolution: "answer.md#QUESTION-a".into(),
            section: "QUESTION-a".into(),
            adoption: vec![],
            draft_paths: Default::default(),
        }];
        let call = |id: &str, tool: &str| json!({"type":"function_call","name":tool,"call_id":id,"arguments":json!({"path":q}).to_string()});
        let result = |id: &str| json!({"type":"function_call_output","call_id":id,"output":staging_notice(q).to_string()});
        let mut wire = vec![
            json!({"role":"user","content":staging_notice(q).to_string()}),
            json!({"role":"assistant","content":"Previously staged."}),
            call("one", "read_document"),
            result("one"),
            call("two", "resolve_clarification"),
            result("other"),
            json!({"type":"function_call_output","call_id":"two","output":"unrelated"}),
            call("one", "resolve_clarification"),
            result("one"),
        ];
        let before = wire.clone();
        assert!(author_context(&[], &mut wire).unwrap().is_empty());
        assert_eq!(wire, before);
        author_context(&rows, &mut wire).unwrap();
        assert_eq!(wire[..8], before[..8]);
        assert_eq!(wire[8]["call_id"], "one");
        let output: Value = serde_json::from_str(wire[8]["output"].as_str().unwrap()).unwrap();
        assert_eq!(output["current_receipt"]["question"], q);
        assert!(output["current_receipt"].get("resolution").is_none());
    }
}
