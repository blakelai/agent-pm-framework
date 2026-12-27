//! Reconstruct the immutable publication separately from deciding what can
//! support an edit today. A historical target never supplies evidence for itself.
use super::*;

#[derive(Debug)]
pub(super) struct RevisionProof;
impl std::fmt::Display for RevisionProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(msg!(recovery.revision))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Purpose<'a> {
    Current,
    Receipt(&'a Session, &'a str),
}

impl Purpose<'_> {
    pub(super) fn digest(
        self,
        w: &Workspace,
        q: &Document,
        path: &str,
        link: &str,
    ) -> Result<String> {
        let live = hash(w.read(path)?.as_bytes());
        if let Self::Receipt(s, _) = self
            && let Some(old) = q.metadata["draft_context"][path]["sha256"].as_str()
            && old != live
        {
            let at = s
                .phase
                .publication_boundary(
                    &records::string(&q.metadata, "answer_path")?,
                    &records::string(&q.metadata, "answer_sha256")?,
                )
                .context(msg!(recovery.boundary))?;
            let anchor = &q.metadata["draft_context"][path];
            s.verify_context_revision(
                w,
                path,
                anchor,
                draft_history::PublicationWindow {
                    history: at,
                    review: s.phase.publication_reviews.get(&q.hash).copied(),
                    snapshot: s.phase.context_versions.get(old).map(String::as_str),
                },
                &live,
            )
            .context(RevisionProof)?;
            return Ok(old.to_owned());
        }
        // Only an exact, unique citation line may supply the old digest.
        // The caller still verifies the entire rendered section and answer.
        if let Self::Receipt(_, answer) = self
            && q.metadata["draft_context"].is_object()
            && q.metadata["draft_context"].get(path).is_none()
        {
            let mut matches = answer
                .lines()
                .filter_map(|line| {
                    line.strip_prefix(link)?
                        .strip_prefix(" (")?
                        .strip_suffix(')')
                })
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
            if let Some(old) = matches.next()
                && matches.all(|other| other == old)
            {
                return Ok(old.to_owned());
            }
        }
        Ok(live)
    }
}

impl Phase {
    // Scope-only originals bind target-specific source membership as well.
    // The locked Question authenticates each digest.
    pub(super) fn capture_versions(&mut self, w: &Workspace, q: &Document) -> Result<()> {
        let Some(context) = q.metadata["draft_context"].as_object() else {
            return Ok(());
        };
        for (path, anchor) in context {
            if let Some(sha) = anchor["sha256"].as_str() {
                let bytes = w.read(path)?;
                ensure!(
                    hash(bytes.as_bytes()) == sha,
                    format!(msg!(fmt recovery.changed), path = path)
                );
                self.context_versions.insert(sha.to_owned(), bytes);
            }
        }
        Ok(())
    }
}

/// The original sources of each anchored draft determine which publication
/// citations are shared and which belonged only to another target. Unmapped
/// citations remain common. Do not infer relevance from the new author packet.
pub(super) struct Support<'a> {
    pub(super) pins: &'a BTreeMap<String, String>,
    origins: BTreeMap<String, BTreeSet<String>>,
}
impl<'a> Support<'a> {
    pub(super) fn new(
        s: &Session,
        w: &Workspace,
        q: &Document,
        pins: &'a BTreeMap<String, String>,
    ) -> Self {
        let mut origins = BTreeMap::<String, BTreeSet<String>>::new();
        let Some(context) = q.metadata["draft_context"].as_object() else {
            return Self { pins, origins };
        };
        let legacy = std::cell::LazyCell::new(|| s.draft_history(w, 0, &[]).unwrap_or_default());
        for (target, anchor) in context {
            let sha = anchor["sha256"].as_str().unwrap_or_default();
            let bytes = s
                .phase
                .context_versions
                .get(sha)
                .cloned()
                .or_else(|| w.read(target).ok().filter(|b| hash(b.as_bytes()) == sha))
                .or_else(|| {
                    legacy.get(target)?.iter().find_map(|save| {
                        if save.result["sha256"] != sha {
                            return None;
                        }
                        Some(save.review(s).ok()??.packet.candidate.clone())
                    })
                });
            let Some((meta, _)) = bytes
                .filter(|b| hash(b.as_bytes()) == sha)
                .and_then(|b| parse_note(&b).ok())
            else {
                // No reliable partition. Retain all independent pins.
                origins.clear();
                break;
            };
            for pin in meta["sources"].as_array().into_iter().flatten() {
                if let Some(src) = pin["resource"].as_str()
                    && pins.get(src).is_some_and(|sha| pin["sha256"] == *sha)
                {
                    origins
                        .entry(src.into())
                        .or_default()
                        .insert(target.clone());
                }
            }
        }
        Self { pins, origins }
    }

    /// Return only a proven subset. Unknown ownership affects every target.
    pub(super) fn stale_targets(
        &self,
        w: &Workspace,
        q: &Document,
        affected: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        let mut stale = BTreeSet::new();
        for (path, digest) in self.pins {
            if q.metadata["draft_context"].get(path).is_some()
                || w.read(path)
                    .is_ok_and(|bytes| hash(bytes.as_bytes()) == *digest)
            {
                continue;
            }
            let Some(users) = self.origins.get(path) else {
                return affected.clone();
            };
            stale.extend(users.iter().cloned());
        }
        stale
    }

    pub(super) fn covers(&self, q: &Document, target: &str, packet: &grounding::Packet) -> bool {
        if q.metadata.get("draft_context").is_none() {
            return true;
        }
        self.pins.iter().all(|pin| {
            q.metadata["draft_context"].get(pin.0).is_some()
                || self
                    .origins
                    .get(pin.0)
                    .is_some_and(|targets| !targets.contains(target))
                || packet.pins().any(|p| p == pin)
        })
    }
}
