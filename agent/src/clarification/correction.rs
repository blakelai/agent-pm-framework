//! An operator-reviewed replacement of one captured answer in its originating Chat.
use super::*;
use crate::runtime::Session;

#[derive(Serialize)]
pub(crate) struct Review {
    pub session: String,
    pub path: String,
    pub question_sha256: String,
    pub previous: String,
    transcript_len: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_ref: Option<String>,
    pub replacement: String,
    pub impacted: BTreeMap<String, String>,
}

impl Review {
    pub fn open(w: &Workspace, s: &Session, path: &str, replacement: &str) -> Result<Self> {
        let records = Records::load(w)?;
        let d = records::read(w, path)?;
        ensure!(
            s.answer_option(&records, &d).is_some() && d.metadata["session_id"] == s.id,
            "Resume the originating session and select an open question"
        );
        let mut stale = BTreeSet::from([(d.path.clone(), d.hash.clone())]);
        let mut previous_ref = None;
        let previous = if s.is_chat() {
            let (key, a) = s.private_answer(&d).context("No current captured answer")?;
            previous_ref = Some(key.to_owned());
            a["answer"].as_str().unwrap_or("(deferred)").to_owned()
        } else {
            stale.insert((
                records::string(&d.metadata, "answer_path")?,
                records::string(&d.metadata, "answer_sha256")?,
            ));
            answer(w, &d)?
        };
        ensure!(
            !replacement.trim().is_empty() && replacement != previous,
            "Supply a different, nonempty answer"
        );
        let mut impacted = BTreeMap::new();
        loop {
            let before = stale.len();
            for doc in &records.active {
                let pinned = doc.metadata["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(
                        |pin| match (pin["resource"].as_str(), pin["sha256"].as_str()) {
                            (Some(p), Some(h)) => stale.contains(&(p.to_owned(), h.to_owned())),
                            _ => false,
                        },
                    );
                if pinned
                    && stale.insert((doc.path.clone(), doc.hash.clone()))
                    && doc.metadata["doc_status"] == "draft"
                {
                    impacted.insert(doc.path.clone(), doc.hash.clone());
                }
            }
            if stale.len() == before {
                break;
            }
        }
        Ok(Self {
            session: s.id.clone(),
            path: d.path,
            question_sha256: d.hash,
            previous,
            transcript_len: s.history.len(),
            previous_ref,
            replacement: replacement.into(),
            impacted,
        })
    }
    pub fn token(&self) -> Result<String> {
        Ok(workspace::hash(&serde_json::to_vec(self)?))
    }
    pub fn apply(
        &self,
        w: &Workspace,
        s: &mut Session,
        store: &crate::store::Store,
        token: &str,
    ) -> Result<()> {
        ensure!(
            s.id == self.session && token == self.token()?,
            "Correction confirmation does not match the preview"
        );
        let fresh = Self::open(w, s, &self.path, &self.replacement)?;
        ensure!(
            fresh.token()? == token,
            "Question or impacted drafts changed. Preview the correction again."
        );
        let d = records::read(w, &self.path)?;
        ensure!(
            d.hash == self.question_sha256,
            "Question changed after preview"
        );
        if s.is_chat() {
            let mut next = s.clone();
            next.correct_capture(w, &d, &self.replacement)?;
            store.save(&next.id, &next)?;
            *s = next;
            return Ok(());
        }
        let content = format!(
            "{}\n\n[Clarification correction for {}. Stage the revised conclusion for phase review.]",
            self.replacement, d.path
        );
        s.remember_reply(w, &d, crate::chat_images::message(content, &[]))?;
        store.save(&s.id, s)
    }
}

/// Move the current receipt to history before publishing a different capture.
pub(crate) fn archive_capture(
    d: &mut Document,
    impacted: Option<&BTreeMap<String, String>>,
) -> Result<()> {
    let mut receipt = json!({
        "path": d.metadata["answer_path"], "sha256": d.metadata["answer_sha256"],
        "question_sha256": d.hash, "answer_for_sha256": d.metadata["answer_for_sha256"],
        "received_at": d.metadata["answer_received_at"], "source": d.metadata["answer_source"]
    });
    if let Some(impacted) = impacted {
        receipt["impacted_drafts"] = json!(impacted);
    }
    let meta = d
        .metadata
        .as_object_mut()
        .context("Invalid question metadata")?;
    meta.entry("previous_answers")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context("Invalid answer history")?
        .push(receipt);
    meta.remove("answer_path");
    Ok(())
}

/// Historical captures stay readable for audit, but cannot support another governed draft.
pub(crate) fn ensure_current_source(w: &Workspace, path: &str) -> Result<()> {
    if !is_captured_input(path) {
        return Ok(());
    }
    let records = Records::for_edit(w)?;
    for q in records.active.iter().filter(|d| d.kind == "question") {
        ensure!(
            !q.metadata["previous_answers"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|old| old["path"] == path),
            "Superseded answer {path}. Read the current question {} and pin its current answer.",
            q.path
        );
    }
    Ok(())
}
