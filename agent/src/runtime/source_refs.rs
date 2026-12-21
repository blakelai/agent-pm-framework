//! Short-lived read receipts. Only the canonical citation enters draft processing.
use super::*;

const LIMIT: usize = 256;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ReadPin {
    path: String,
    sha256: String,
}

impl ReadPin {
    fn key(&self, w: &Workspace, session: &str) -> String {
        let digest = hash(
            json!([w.root, session, self.path, self.sha256])
                .to_string()
                .as_bytes(),
        );
        format!("R{}", &digest[..16])
    }
}

impl Session {
    pub(super) fn offer_pin(&mut self, w: &Workspace, result: &mut Value) {
        let (Some(path), Some(digest)) = (result["path"].as_str(), result["sha256"].as_str())
        else {
            return;
        };
        let pin = ReadPin {
            path: path.into(),
            sha256: digest.into(),
        };
        let key = pin.key(w, &self.id);
        self.read_pins
            .retain(|p| p.path != pin.path || p.sha256 != pin.sha256);
        if self.read_pins.len() >= LIMIT {
            self.read_pins.remove(0);
        }
        self.read_pins.push(pin);
        // Offer only pins already present in this Chat. A candidate is never authority.
        if crate::workspace::DRAFT_ROOTS
            .iter()
            .any(|prefix| path.starts_with(prefix))
        {
            let mut seen = std::collections::BTreeSet::new();
            let candidates = self
                .read_pins
                .iter()
                .rev()
                .filter(|p| {
                    p.path != path
                        && seen.insert(&p.path)
                        && !p.path.starts_with("80_Templates/")
                        && !p.path.starts_with("90_Agent/")
                })
                .take(12)
                .map(|p| json!({"path":p.path,"source_ref":p.key(w,&self.id)}))
                .collect::<Vec<_>>();
            result["if_updating_this_path"] = json!({"expected_hash":digest,"never_cite_this_path":path,"recent_other_reads_not_verified_support":candidates});
        }
        result["source_ref"] = json!(key);
    }

    pub(super) fn resolve_pins(&self, w: &Workspace, args: &mut Value) -> Result<()> {
        let target = tools::string(args, "path")?.to_owned();
        let pins = args["citations"]
            .as_array_mut()
            .context("Missing citations")?;
        for (index, citation) in pins.iter_mut().enumerate() {
            if let Some(key) = citation.get("source_ref") {
                ensure!(
                    citation.as_object().is_some_and(|o| o.len() == 1),
                    "Use source_ref alone or path and sha256, never both"
                );
                let mut matching = self.read_pins.iter().filter(|p| key == &p.key(w, &self.id));
                let pin = matching.next().context(
                    "Unknown or expired source_ref. Read the source again in this Chat.",
                )?;
                ensure!(
                    matching.next().is_none(),
                    "Ambiguous source_ref; use the exact path and sha256"
                );
                ensure!(
                    hash(w.read(&pin.path)?.as_bytes()) == pin.sha256,
                    "Stale source_ref for {}. Reread the source and review changes before citing it.",
                    pin.path
                );
                *citation = json!({"path":pin.path,"sha256":pin.sha256});
            }
            ensure!(
                citation["path"] != target,
                "citations[{index}] points to the edit target {target}. A draft cannot establish its own source support. Keep its hash only in expected_hash; choose independent evidence from other reads."
            );
        }
        Ok(())
    }
}

/// Return repair data for a new draft submission. A typed link is not a
/// citation. Never alter the author's pins or mint a read receipt here.
pub(super) fn evidence_feedback(
    w: &Workspace,
    target: &str,
    meta: &Value,
    citations: &[Value],
) -> Result<Option<Value>> {
    let Some(refs) = meta["evidence"].as_array() else {
        return Ok(None);
    };
    // Only these draft types use the schema's typed evidence list. For
    // example, a test run's evidence is execution data.
    if refs.is_empty()
        || !matches!(
            meta["type"].as_str(),
            Some("brd" | "prd" | "requirement" | "pbi")
        )
    {
        return Ok(None);
    }
    let records = crate::records::Records::for_edit(w)?;
    let mut missing = Vec::new();
    let mut stale = Vec::new();
    let mut invalid = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (index, reference) in refs.iter().enumerate() {
        // Use the Vault's normal wiki-link resolution, but never follow a
        // direct path outside the managed record index to produce a hint.
        let doc = reference
            .as_str()
            .and_then(|r| records.resolve_path(r).ok())
            .and_then(|path| records.active.iter().find(|d| d.path == path))
            .filter(|d| d.kind == "evidence" && d.path != target);
        let Some(doc) = doc else {
            invalid.push(index);
            continue;
        };
        if !seen.insert(&doc.path) {
            continue;
        }
        let mut supplied = citations
            .iter()
            .filter(|c| c["path"] == doc.path)
            .peekable();
        let pin = json!({"path":doc.path,"sha256":doc.hash});
        if supplied.peek().is_none() {
            missing.push(pin);
        } else if supplied.any(|c| c["sha256"] != doc.hash) {
            stale.push(pin);
        }
    }
    // Keep the normal source hash mismatch diagnostic for stale-only submissions.
    if missing.is_empty() && invalid.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!({
        "error":"Check the declared EVD records with read_document (path and expected_sha256). Fix invalid evidence links at the listed zero-based indices. Recheck stale sources before replacing their pins. Resubmit write_draft with verified missing_citations alongside the original sources.",
        "missing_citations":missing,
        "stale_citations":stale,
        "invalid_evidence_indices":invalid
    })))
}
