//! An operator-reviewed replacement of one captured answer in its originating Chat.
use super::*;
use crate::runtime::Session;

#[derive(Serialize)]
pub(crate) struct Review {
    pub session: String,
    pub path: String,
    pub question_sha256: String,
    pub previous: String,
    pub replacement: String,
    pub impacted: BTreeMap<String, String>,
}

impl Review {
    pub fn open(w: &Workspace, s: &Session, path: &str, replacement: &str) -> Result<Self> {
        let records = Records::load(w)?;
        let d = records::read(w, path)?;
        ensure!(
            s.answer_option(&d).is_some() && d.metadata["session_id"] == s.id,
            "Resume the originating session and select an open question"
        );
        validate_recipient(&records, &d, &s.id)?;
        let previous = answer(w, &d)?;
        ensure!(
            !replacement.trim().is_empty() && replacement != previous,
            "Supply a different, nonempty answer"
        );
        let mut stale = BTreeSet::from([
            (d.path.clone(), d.hash.clone()),
            (
                records::string(&d.metadata, "answer_path")?,
                records::string(&d.metadata, "answer_sha256")?,
            ),
        ]);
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
        let mut revised = d.clone();
        let mut history = revised
            .metadata
            .get("previous_answers")
            .cloned()
            .unwrap_or(json!([]));
        history
            .as_array_mut()
            .context("Invalid answer history")?
            .push(json!({
                "path":d.metadata["answer_path"],"sha256":d.metadata["answer_sha256"],
                "question_sha256":d.hash,"answer_for_sha256":d.metadata["answer_for_sha256"],
                "received_at":d.metadata["answer_received_at"],"source":d.metadata["answer_source"],
                "impacted_drafts":self.impacted
            }));
        revised.metadata["previous_answers"] = history;
        revised
            .metadata
            .as_object_mut()
            .unwrap()
            .remove("answer_path");
        capture_answer(w, &revised, &s.id, &self.replacement)?;
        s.refresh_questions(w)?;
        store.save(&s.id, s)
    }
}

/// Historical captures stay readable for audit, but cannot support another governed draft.
pub(crate) fn ensure_current_source(w: &Workspace, path: &str) -> Result<()> {
    if !is_captured_input(path) {
        return Ok(());
    }
    let records = Records::load(w)?;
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
