//! Short-lived read receipts. Only the canonical citation enters draft processing.
use super::*;
use crate::source_navigation::{self, EvidencePin};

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
    pub(in crate::runtime) fn current_read_ref(
        &self,
        w: &Workspace,
        path: &str,
        sha: &str,
    ) -> Option<String> {
        if crate::sources::document_archive(path) {
            return None;
        }
        let pin = self
            .read_pins
            .iter()
            .find(|p| p.path == path && p.sha256 == sha)?;
        (hash(w.read(path).ok()?.as_bytes()) == sha).then(|| pin.key(w, &self.id))
    }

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

    // A creation report supplies the claim hash, not a read of its sources.
    // Offer only current, uniquely identified claims with already inspected
    // originals. Leave archive/extraction handling to the existing preflight.
    pub(super) fn draft_evidence(&self, w: &Workspace, report: &Value) -> Option<Value> {
        let path = report["path"].as_str()?;
        if !path.starts_with("01_Sources/Evidence/") {
            return None;
        }
        let index = crate::records::Records::for_edit(w).ok()?;
        let evidence = source_navigation::evidence_citation(&index, path)?;
        if report["sha256"] != evidence.pin.sha256
            || index.by_id(evidence.id).ok()?.path != path
            || !crate::validation::evidence_errors(&index, evidence.document).is_empty()
        {
            return None;
        }
        let originals = evidence.origins(&[]).ok()?.pins;
        if originals.is_empty() {
            return None;
        }
        let mut pins = vec![evidence.pin];
        for (path, sha256) in &originals {
            self.current_read_ref(w, path, sha256)?;
            pins.push(EvidencePin { path, sha256 });
        }
        Some(json!({"id":evidence.id,"citations":pins}))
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
                !w.same_document(&target, tools::string(citation, "path")?)?,
                "citations[{index}] points to the edit target {target}. A draft cannot establish its own source support. Keep its hash only in expected_hash; choose independent evidence from other reads."
            );
        }
        Ok(())
    }
}

// A matching origin identifies possible claims, never their semantic applicability.
// Give the author the record IDs and paths, without issuing a new read receipt.
pub(super) fn metadata_feedback(w: &Workspace, args: &Value, text: &str) -> Result<Option<Value>> {
    let target = tools::string(args, "path")?;
    let d = crate::records::parse_document(target, text)?;
    if !matches!(d.kind.as_str(), "brd" | "prd" | "requirement" | "pbi") {
        return Ok(None);
    }
    let records = crate::records::Records::for_edit(w)?;
    let citations = args["citations"].as_array().context("Missing citations")?;
    let gaps = crate::validation::draft_gaps(&records, &d);
    let mut claims = vec![];
    // Legacy scratch drafts omit the typed list. They still receive the
    // downstream diagnostic, while an explicitly empty list gets repair hints.
    if d.kind == "brd" && d.metadata["evidence"].as_array().is_some_and(Vec::is_empty) {
        for doc in records.active.iter().filter(|doc| {
            doc.kind == "evidence"
                && citations
                    .iter()
                    .any(|c| c["path"] == doc.path || c["sha256"] == doc.metadata["source_sha256"])
        }) {
            let Some(e) = source_navigation::evidence_citation(&records, &doc.path) else {
                continue;
            };
            if records.by_id(e.id).is_ok_and(|r| r.path == doc.path)
                && crate::validation::evidence_errors(&records, doc).is_empty()
                && e.origins(citations).is_ok_and(|o| {
                    !o.pins.is_empty()
                        && o.pins.iter().all(|(path, sha)| {
                            citations
                                .iter()
                                .any(|c| c["path"] == *path && c["sha256"] == *sha)
                        })
                })
            {
                claims.push(json!({"id":e.id,"path":doc.path}));
            }
        }
    }
    for name in d.metadata["contexts"].as_array().into_iter().flatten() {
        let name = name.as_str().context("Invalid contexts entry")?;
        let Some(doc) = crate::validation::glossary_for(&records, name)? else {
            return Ok(Some(
                json!({"status":"revision_required","stage":"before_review","path":target,"field":"contexts","code":"CONTEXT","context":name,"instruction":format!("Unknown context {name}. Read CONTEXT-MAP.md and use an existing glossary context ID or leave contexts empty for partial work.")}),
            ));
        };
        if !crate::validation::glossary_pinned(doc, citations)? {
            return Ok(Some(
                json!({"status":"revision_required","stage":"before_review","path":target,"field":"contexts","code":"GLOSSARY_PIN_REQUIRED","context":name,"missing_citation":{"path":doc.path,"sha256":doc.hash},"instruction":"Read the applicable glossary and include its exact current pin in write_draft citations."}),
            ));
        }
    }
    // Multiple claims on one source are not a declared relationship. Keep
    // provisional work possible unless the candidate actually pins a claim.
    if claims.len() == 1
        || claims
            .iter()
            .any(|claim| citations.iter().any(|c| c["path"] == claim["path"]))
        || matches!(d.kind.as_str(), "prd" | "requirement")
            && gaps
                .iter()
                .any(|g| g.field == crate::validation::DraftField::Evidence)
    {
        return Ok(Some(
            json!({"status":"revision_required","stage":"before_review","path":target,"gaps":gaps,"possible_evidence":claims,"instruction":"Read and check candidate claims before linking. A citation alone does not set evidence. Use only applicable claims."}),
        ));
    }
    Ok(None)
}

// The legacy adapter accepts raw pins and has its own document reader.
pub(super) fn evidence_feedback(
    w: &Workspace,
    args: &Value,
    meta: &Value,
    selected: Option<&crate::records::Records>,
) -> Result<Option<Value>> {
    Ok(
        missing_evidence(w, args, meta, selected)?.map(|mut feedback| {
            feedback["error"] = json!(include_str!(
                "../../resources/prompts/task/legacy-missing-citations.md"
            ));
            feedback
        }),
    )
}

/// Return repair data for a new draft submission. A typed link is not a
/// citation. Never alter the author's pins or mint a read receipt here.
pub(super) fn missing_evidence(
    w: &Workspace,
    args: &Value,
    meta: &Value,
    selected: Option<&crate::records::Records>,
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
    use crate::records;
    let target = tools::string(args, "path")?;
    let citations = args["citations"].as_array().context("Missing citations")?;
    let loaded;
    let records = if let Some(index) = selected {
        index
    } else {
        loaded = records::Records::for_edit(w).context(
            "Cannot establish project evidence scope. Check pm validate before resubmitting.",
        )?;
        &loaded
    };
    let mut missing = Vec::new();
    let mut stale = Vec::new();
    let mut invalid = Vec::new();
    let mut hints = Vec::new();
    let mut unverified = Vec::new();
    let mut archives = Vec::new();
    let mut originals = std::collections::BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut check_pin = |pin: EvidencePin| {
        let mut supplied = citations
            .iter()
            .filter(|c| c["path"] == pin.path)
            .peekable();
        if supplied.peek().is_none() {
            missing.push(json!(pin));
        } else if supplied.any(|c| c["sha256"] != pin.sha256) {
            stale.push(json!(pin));
        }
    };
    let evidence_at =
        |path: &str| source_navigation::evidence_citation(records, path).filter(|_| path != target);
    for (index, reference) in refs.iter().enumerate() {
        let Some(link) = reference.as_str() else {
            invalid.push(index);
            continue;
        };
        let Ok((claim, _)) = crate::traceability::reference(records, link) else {
            invalid.push(index);
            if let Some(evidence) = records
                .target_hint(link, &["evidence"])
                .and_then(|d| evidence_at(&d.path))
            {
                hints.push(json!({"index":index,"path":evidence.pin.path}));
            }
            continue;
        };
        let Some(evidence) = evidence_at(&claim.path) else {
            invalid.push(index);
            continue;
        };
        if !seen.insert(evidence.pin.path) {
            continue;
        }
        check_pin(evidence.pin);
        match evidence.origins(citations) {
            Ok(origin) => {
                if let Some(mut archive) = origin.archive {
                    archive["index"] = json!(index);
                    archives.push(archive);
                }
                originals.extend(origin.pins);
            }
            Err(_) => unverified.push(index),
        }
    }
    // Only originals can be indirect. Use the actual packet traversal once,
    // and only when an original is absent from the explicit citations.
    let indirect = std::cell::LazyCell::new(|| {
        grounding::Packet::from_candidate(w, args, args["content"].as_str()?.to_owned()).ok()
    });
    for (path, sha) in &originals {
        if !citations.iter().any(|c| c["path"] == *path)
            && indirect
                .as_ref()
                .is_some_and(|packet| packet.pins().any(|(p, h)| p == path && h == sha))
        {
            continue;
        }
        check_pin(EvidencePin { path, sha256: sha });
    }
    // Ordinary drafts retain the packet hash mismatch diagnostic. A selected
    // operation needs the exact stale pins before deciding how to pause.
    if missing.is_empty()
        && invalid.is_empty()
        && unverified.is_empty()
        && (selected.is_none() || stale.is_empty())
    {
        // Offer a read-back hint for a broken content-addressed link only.
        // Never search the Vault or treat a similar filename as evidence.
        if selected.is_some()
            && args["expected_hash"].is_string()
            && originals.len() == 1
            && let Some((asset, digest)) = originals.first_key_value()
            && *asset == format!("01_Sources/Assets/{digest}.md")
            && citations
                .iter()
                .any(|pin| pin["path"] == *asset && pin["sha256"] == *digest)
            && hash(w.read(asset)?.as_bytes()) == *digest
        {
            let (_, body) = parse_note(tools::string(args, "content")?)?;
            let prose = crate::markdown::Prose::new(&body);
            for event in prose.parser() {
                let Some((file, _)) = crate::markdown::local_document_link(&event) else {
                    continue;
                };
                let Some(stem) = file
                    .strip_prefix("../01_Sources/Assets/")
                    .and_then(|s| s.strip_suffix(".md"))
                else {
                    continue;
                };
                if stem.len() == 64
                    && stem.bytes().all(|b| b.is_ascii_hexdigit())
                    && records.resolve_document_file(target, &file).is_err()
                {
                    bail!(
                        "Verify source link {file} against the sole pinned original {asset} (sha256 {digest}). Inspect it and resubmit the corrected full draft for review. No link was changed."
                    );
                }
            }
        }
        return Ok(None);
    }
    Ok(Some(json!({
        "missing_citations":missing,
        "archive_evidence":archives,
        "stale_citations":stale,
        "invalid_evidence_indices":invalid,
        "canonical_evidence_paths":hints,
        "unverified_original_indices":unverified
    })))
}

// A packet pins both the original bytes and their verified extraction.
// Only text inputs have reviewer lines or can be read with read_document.
pub(super) fn archive_context<'a>(
    w: &Workspace,
    pins: impl Iterator<Item = (&'a String, &'a String)> + Clone,
) -> Result<String> {
    use crate::{records::Records, sources};
    let mut originals = pins
        .clone()
        .filter(|(p, _)| sources::document_archive(p))
        .peekable();
    if originals.peek().is_none() {
        return Ok(String::new());
    }
    let records = Records::for_edit(w)?;
    let mut archives = Vec::new();
    for (asset, digest) in originals {
        let (text, sha) = source_navigation::archive_extraction(w, asset, digest)?;
        ensure!(
            pins.clone().any(|(p, h)| p == &text && h == &sha),
            "Missing verified extraction for {asset}"
        );
        let mut locators = vec![];
        for (path, hash) in pins.clone() {
            if let Some(doc) = source_navigation::active_evidence(&records, path)
                && &doc.hash == hash
                && doc.metadata["source_sha256"] == *digest
                && !doc.metadata["locator"].is_null()
                && source_navigation::evidence_originals(&records, doc, &[])?
                    .first()
                    .is_some_and(|(p, _)| p == asset)
            {
                locators.push(&doc.metadata["locator"]);
            }
        }
        archives.push(json!({"original":{"path":asset,"sha256":digest},"extraction":{"path":text,"sha256":sha},"locators":locators}));
    }
    Ok(format!(
        include_str!("../../resources/prompts/task/archive.md"),
        archives = serde_json::to_string(&archives)?
    ))
}

pub(super) fn report_readiness(
    w: &Workspace,
    packet: &grounding::Packet,
    value: &mut Value,
    feedback: Option<Value>,
) -> Result<()> {
    // Preserve all repair details. Only the operation envelope changes
    // when preflight describes downstream readiness on an unchanged save.
    let mut readiness = feedback.unwrap_or_else(|| json!({}));
    let d = crate::records::parse_document(&packet.path, &packet.candidate)?;
    let records = crate::records::Records::for_edit(w)?;
    let gaps = crate::validation::draft_gaps(&records, &d);
    if !gaps.is_empty() {
        readiness["gaps"] = json!(gaps);
    }
    if readiness != json!({}) {
        readiness["stage"] = json!("downstream");
        readiness["status"] = json!("partial");
        readiness["path"] = json!(packet.path);
        value["readiness"] = readiness;
    }
    Ok(())
}
