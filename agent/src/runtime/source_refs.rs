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
