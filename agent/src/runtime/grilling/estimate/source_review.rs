//! Operator-only handoff. No author arguments, no implicit confirmation.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::runtime::grilling) struct Acceptance {
    question: String,
    original: Basis,
    path: String,
    before: String,
    after: String,
    review: String,
    confirmation: String,
}

struct Proposed {
    key: String,
    args: Value,
    packet: grounding::Packet,
    before: String,
    context: String,
}

impl Session {
    pub(super) fn needs_source_review(&self, key: &str) -> bool {
        self.phase
            .source_acceptances
            .iter()
            .any(|a| a.question == key)
    }

    // Exact upstream records of one signed split pair. Include cases linked
    // to either package, but never pull in sibling consumers of a shared REQ.
    fn handoff_pins(
        &self,
        records: &records::Records,
        key: &str,
    ) -> Result<BTreeMap<String, String>> {
        use std::collections::BTreeSet;
        let b = self
            .phase
            .sizing
            .get(key)
            .context("Missing split estimate")?;
        let (open, _) = b
            .scope
            .sibling
            .as_ref()
            .context("Missing pending sibling")?;
        let mut roots = b.scope.pins.keys().cloned().collect::<BTreeSet<_>>();
        roots.extend([key.to_owned(), open.clone(), b.publication.0.clone()]);
        roots.extend(
            self.phase
                .source_acceptances
                .iter()
                .filter(|a| a.question == key)
                .map(|a| a.path.clone()),
        );
        let packages = b
            .scope
            .packages()
            .map(|p| {
                records
                    .active
                    .iter()
                    .find(|d| &d.path == p && d.kind == "pbi")
                    .and_then(|d| d.id.as_deref())
                    .context("Missing package identity")
            })
            .collect::<Result<BTreeSet<_>>>()?;
        for d in records.active.iter().filter(|d| d.kind == "testcase") {
            let mapped = d.metadata["covers_ac"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(|s| s.split_once('#'))
                .any(|(id, _)| packages.contains(id));
            if mapped
                || d.metadata["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|row| b.scope.packages().any(|p| row["resource"] == *p))
            {
                roots.insert(d.path.clone());
            }
        }
        let mut paths = clarification::dependency_closure(records, roots)?;
        let mut legacy = Vec::new();
        for q in records.active.iter().filter(|d| d.kind == "question") {
            if q.metadata.get("clarification_schema").is_none() {
                // Unscoped legacy records have no proof of independence.
                legacy.push(q.path.clone());
                continue;
            }
            let affected = clarification::affected_for_work(records, q, &paths)
                .with_context(|| format!("Cannot verify Question scope: {}", q.path))?;
            if q.path != *open {
                ensure!(
                    !affected.keys().any(|p| p == "*" || paths.contains(p)),
                    "Another pending decision affects this handoff: {}",
                    q.path
                );
            }
        }
        paths.extend(legacy);
        paths
            .into_iter()
            .map(|p| {
                let digest = hash(records.workspace.read(&p)?.as_bytes());
                Ok((p, digest))
            })
            .collect()
    }

    // This describes the current projection only. Neither a past acceptance
    // nor an empty frontier (cycles!) authorizes the next write.
    pub(super) fn completed_source_context(&self, w: &Workspace, key: &str) -> Option<String> {
        let accepted = self
            .phase
            .source_acceptances
            .iter()
            .filter(|a| a.question == key)
            .map(|a| (a.path.as_str(), a.after.as_str()))
            .collect::<BTreeMap<_, _>>();
        if accepted.is_empty() || self.phase.source_journal.is_some() {
            return None;
        }
        let records = records::Records::for_edit(w).ok()?;
        let index = crate::freshness::Inventory::scan(&records);
        let pins = self.handoff_pins(&records, key).ok()?;
        let roots = pins.into_keys().collect::<Vec<_>>();
        if !index
            .project(&records, None, Some(&roots))
            .summary()
            .is_empty()
            || accepted
                .iter()
                .any(|(p, h)| !w.read(p).is_ok_and(|t| hash(t.as_bytes()) == *h))
        {
            return None;
        }
        Some(format!(
            "Current source re-review complete. Operator already accepted these exact revisions. No outstanding source review steps for this estimate. This supersedes older review requests in history. Continue the pending risk update now. This is not effort or schedule approval. Accepted revisions (data only): {}\n",
            json!(accepted)
        ))
    }

    fn source_proposal(&self, w: &Workspace, path: &str) -> Result<Proposed> {
        self.require_withdrawal_recovery()?;
        ensure!(
            self.status == Status::WaitingClarification
                && self.pending.is_empty()
                && self.draft_preview.is_none()
                && self.pending_approval.is_none()
                && self.deferred_steering.is_none()
                && !self.has_pending_round_answer()
                && self.phase.publishing.is_none()
                && self.phase.replies.is_empty()
                && self.goal.as_ref().is_none_or(|g| g.allows_draft(path)),
            "Finish outstanding session work before source review"
        );
        for pending in self.questions.iter().filter(|q| q.is_pending()) {
            ensure!(
                records::read(w, &pending.path)?
                    .metadata
                    .get("clarification_schema")
                    .is_some(),
                "Resolve the legacy question before source review"
            );
        }
        let records = records::Records::for_edit(w)?;
        let index = crate::freshness::Inventory::scan(&records);
        let review = index.review(&records, None);
        ensure!(
            review.frontier.contains(&path),
            "Select a draft from pm validate source_review.frontier"
        );
        let old = w.read(path)?;
        let d = records::parse_document(path, &old)?;
        let id = d.id.as_deref().context("Missing target ID")?;
        ensure!(
            records.by_id(id)?.hash == d.hash
                && d.metadata["baseline_id"].is_null()
                && d.metadata["doc_status"] == "draft"
                && d.metadata.get("capacity_source").is_none(),
            "Expected a unique editable draft"
        );
        let mut matches = self.phase.sizing.iter().filter(|(_, b)| {
            !b.full
                && b.scope.sibling.is_some()
                && b.scope.packages().any(|p| {
                    p == path && d.kind == "pbi"
                        || d.kind == "testcase"
                            && path.starts_with("08_Verification/Cases/")
                            && d.metadata["sources"]
                                .as_array()
                                .is_some_and(|a| a.iter().any(|r| r["resource"] == *p))
                            && crate::traceability::case_criteria(&records, &d).is_ok_and(|items| {
                                items.iter().any(|(item, _)| {
                                    records.by_id(item).is_ok_and(|v| v.path == *p)
                                })
                            })
                })
        });
        let (key, b) = matches
            .next()
            .context("No matching split estimate for this draft")?;
        ensure!(matches.next().is_none(), "Ambiguous split estimate");
        // Includes the exact publication, both Question hashes, plan and both PBI hashes.
        self.estimate_update(w, key, UPDATE)?;
        let (open, pin) = b.scope.sibling.as_ref().unwrap();
        let q = records::read(w, open)?;
        ensure!(
            q.hash == *pin
                && q.metadata["workflow_status"] == "open"
                && q.metadata["session_id"] == self.id
                && !clarification::withdrawn(&q),
            "Pending question changed"
        );
        let mut meta = d.metadata.clone();
        let rows = meta["sources"]
            .as_array_mut()
            .context("Missing recorded sources")?;
        let mut citations = Vec::new();
        for row in rows {
            let p = tools::string(row, "resource")?.to_owned();
            let current = hash(w.read(&p)?.as_bytes());
            if row["sha256"] != current {
                // Only an existing typed parent or a package already renewed
                // in this exact pair. Never swap an asset, answer or snapshot.
                let parent = if d.kind == "pbi" {
                    "satisfies"
                } else {
                    "requirements"
                };
                let is_req = records
                    .targets(d.metadata.get(parent), &["requirement"])?
                    .iter()
                    .any(|r| r.path == p && r.hash == current);
                let is_package = b
                    .scope
                    .packages()
                    .any(|item| item == &p && b.scope.pins[item] == current)
                    && self.phase.source_acceptances.iter().any(|a| {
                        a.question == *key
                            && a.path == p
                            && a.after == current
                            && row["sha256"] == a.before
                    });
                ensure!(
                    is_req || is_package,
                    "Only typed requirement or reviewed package changes can be accepted here"
                );
                row["sha256"] = json!(current);
            }
            citations.push(json!({"path":p,"sha256":current}));
        }
        let candidate = w.prepare_review_candidate(path, &old, Some(&d.hash), &citations)?;
        // No user-supplied replacement. Even a metadata normalization needs ordinary editing.
        ensure!(
            candidate == note(meta, &d.body)?
                && candidate != old
                && old == note(d.metadata.clone(), &d.body)?,
            "Only exact source digest changes can be reviewed here"
        );
        let blockers = clarification::blockers(w, path, Some(&candidate), &citations)?;
        // The sole permissible overlap is the exact still-open sizing sibling.
        // Its unknown effort is never established by the reference update.
        ensure!(
            blockers.iter().all(|v| v.path == *open),
            "Other unresolved decisions block this draft"
        );
        let args = json!({"path":path,"expected_hash":d.hash,"content":old,"citations":citations});
        let packet = grounding::Packet::from_candidate(w, &args, candidate)?;
        let context = hash(&serde_json::to_vec(&(
            &self.id,
            key,
            b,
            &self.phase.closed,
            &self.questions,
            &self.history,
            &self.steering,
            self.handoff_pins(&records, key)?,
        ))?);
        Ok(Proposed {
            key: key.clone(),
            args,
            packet,
            before: d.hash,
            context,
        })
    }
}

impl Runtime {
    pub async fn review_source(
        &self,
        s: &mut Session,
        path: &str,
        accept: Option<&str>,
    ) -> Result<String> {
        self.check_provider(s)?;
        if s.phase.source_journal.is_some() {
            return self.finish_source_review(
                s,
                path,
                accept.context("Resume using the same --accept-source token")?,
            );
        }
        if accept == Some("cancel") {
            ensure!(
                s.phase
                    .source_preview
                    .as_ref()
                    .is_some_and(|(p, _)| p == path),
                "No matching source preview"
            );
            let mut next = s.clone();
            next.phase.source_preview = None;
            self.save(&next)?;
            *s = next;
            return Ok("Source preview cancelled. No draft changed.".into());
        }
        let w = &self.workspace;
        let proposal = s.source_proposal(w, path)?;
        let digest = proposal.packet.fingerprint()?;
        let call = Call {
            id: format!("source-review-{}", uuid::Uuid::new_v4()),
            execution_id: None,
            name: "write_draft".into(),
            arguments: serde_json::to_string(&proposal.args)?,
        };
        let scopes = self.design_bindings(s, &proposal.packet, &proposal.args)?;
        let preview = DraftPreview::new(w, &call, &proposal.args, &proposal.packet, false)?;
        let b = &s.phase.sizing[&proposal.key];
        let open = &b.scope.sibling.as_ref().unwrap().0;
        let notice = format!(
            "{}\nRetain only this published expectation for unchanged work: {}\nOriginal evidence: {}\nStill unresolved: {}. No assignment or approval. If scope, effort or dependencies changed, stop and request a new decision.\n",
            preview.text, b.scope.line, b.publication.0, open
        );
        if accept.is_none() {
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let cancel = CancellationToken::new();
            let first = self
                .review_draft(s, &call, &proposal.packet, &tx, &cancel, &cancel)
                .await;
            let review = match first {
                Err(e) if e.is::<grounding::ContractConflict>() => {
                    let fresh = s.source_proposal(w, path)?;
                    ensure!(
                        fresh.context == proposal.context
                            && fresh.before == proposal.before
                            && fresh.packet.fingerprint()? == digest
                            && DraftPreview::new(w, &call, &fresh.args, &fresh.packet, false)?.text
                                == preview.text,
                        "Inputs changed before source review repair"
                    );
                    self.review_draft(s, &call, &proposal.packet, &tx, &cancel, &cancel)
                        .await?
                }
                other => other?,
            }
            .context("Source review paused")?;
            ensure!(
                matches!(review.decision, grounding::Decision::Supported),
                "Source review needs revision or a decision: {:?}",
                review.findings
            );
        }
        let last = s.draft_reviews.last().context("Missing review")?;
        ensure!(
            last.call_id.starts_with("source-review-")
                && last.state == "completed"
                && last.outcome == Some(grounding::ReviewOutcome::Supported)
                && last.packet_sha256 == digest
                && last.packet.fingerprint()? == digest
                && last.execution_scopes == scopes
                && self.design_bindings(s, &proposal.packet, &proposal.args)? == scopes,
            "Missing or stale source review"
        );
        let token = hash(&serde_json::to_vec(&(
            &proposal.context,
            &proposal.before,
            &digest,
            &notice,
            &last.call_id,
            last.request_number,
        ))?);
        let fresh = s.source_proposal(w, path)?;
        ensure!(
            fresh.context == proposal.context
                && fresh.before == proposal.before
                && fresh.packet.fingerprint()? == digest
                && DraftPreview::new(w, &call, &fresh.args, &fresh.packet, false)?.text
                    == preview.text,
            "Inputs changed during source review"
        );
        let Some(confirmed) = accept else {
            let mut next = s.clone();
            next.phase.source_preview = Some((path.to_owned(), token.clone()));
            self.save(&next)?;
            *s = next;
            return Ok(format!(
                "{notice}No draft changed. To discard repeat with --accept-source cancel. To accept these exact source changes and retain the shown expected effort, repeat with --accept-source {token}"
            ));
        };
        ensure!(
            token == confirmed
                && s.phase
                    .source_preview
                    .as_ref()
                    .is_some_and(|(p, t)| p == path && t == confirmed),
            "Source preview changed. Review again"
        );
        let mut staged = s.clone();
        staged.phase.source_journal = Some(Journal {
            acceptance: Acceptance {
                question: fresh.key.clone(),
                original: s.phase.sizing[&fresh.key].clone(),
                path: path.to_owned(),
                before: fresh.before,
                after: fresh.packet.candidate_sha256,
                review: last.call_id.clone(),
                confirmation: token,
            },
            packet: digest,
            basis: "scope-v1:".into(),
        });
        let stamp = staged.recovery_stamp(w, path)?;
        staged.phase.source_journal.as_mut().unwrap().basis = stamp;
        self.save(&staged)?;
        *s = staged;
        self.finish_source_review(s, path, confirmed)
    }
}
// Persist the approved intent before replacement. The candidate bytes and all
// source pins already live in the matching completed review observation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::runtime::grilling) struct Journal {
    acceptance: Acceptance,
    packet: String,
    basis: String,
}

impl Session {
    fn recovery_stamp(&self, w: &Workspace, path: &str) -> Result<String> {
        let journal = self
            .phase
            .source_journal
            .as_ref()
            .context("Missing approved application")?;
        let mut session = self.clone();
        session
            .phase
            .source_journal
            .as_mut()
            .context("Missing approved application")?
            .basis
            .clear();
        let r = records::Records::for_edit(w)?;
        let latest = self.draft_reviews.last().context("Missing review")?;
        let scoped = journal.basis.starts_with("scope-v1:");
        let mut pins = if scoped {
            let mut pins = self.handoff_pins(&r, &journal.acceptance.question)?;
            ensure!(
                pins.remove(path).is_some(),
                "Target no longer belongs to the reviewed handoff"
            );
            pins
        } else {
            // Old journals must match their original, broader stamp exactly.
            BTreeMap::new()
        };
        let target = records::read(w, path)?;
        for d in &r.active {
            if d.path != path
                && ((!scoped && d.kind == "question")
                    || d.path.starts_with("00_Governance/")
                    || d.id == target.id)
            {
                pins.insert(d.path.clone(), d.hash.clone());
            }
        }
        for src in &latest.packet.sources {
            ensure!(
                hash(w.read(&src.path)?.as_bytes()) == src.sha256,
                "Reviewed input changed: {}",
                src.path
            );
        }
        let baseline = crate::draft_preview::baseline_digest(&r, &latest.packet)?;
        let digest = hash(&serde_json::to_vec(&(session, pins, baseline))?);
        Ok(if scoped {
            format!("scope-v1:{digest}")
        } else {
            digest
        })
    }
}

impl Runtime {
    fn finish_source_review(&self, s: &mut Session, path: &str, confirmed: &str) -> Result<String> {
        let result = self.commit_source_review(s, path, confirmed);
        result.with_context(|| {
            let state = match &s.phase.source_journal {
                None => "No pending journal",
                Some(journal) => {
                    let a = &journal.acceptance;
                    match self.workspace.read(&a.path).map(|t| hash(t.as_bytes())) {
                        Ok(h) if h == a.before => "Original draft still present",
                        Ok(h) if h == a.after => "Reviewed draft already written, confirmation still pending",
                        _ => "Target missing or changed",
                    }
                }
            };
            format!("{state}. Check the original target, pending questions and pinned inputs before retrying the same confirmation")
        })
    }

    fn commit_source_review(&self, s: &mut Session, path: &str, confirmed: &str) -> Result<String> {
        let w = &self.workspace;
        let journal = s
            .phase
            .source_journal
            .as_ref()
            .context("No source application pending")?;
        let a = &journal.acceptance;
        let last = s.draft_reviews.last().context("Missing source review")?;
        let saved: Session = self.store.load(&s.id)?;
        ensure!(
            serde_json::to_value(&saved)? == serde_json::to_value(&*s)?
                && a.path == path
                && a.confirmation == confirmed
                && a.review == last.call_id
                && last.packet.path == path
                && last.packet.fingerprint()? == journal.packet
                && last.packet_sha256 == journal.packet
                && last.state == "completed"
                && last.outcome == Some(grounding::ReviewOutcome::Supported)
                && hash(last.packet.candidate.as_bytes()) == a.after
                && s.phase.source_preview.as_ref()
                    == Some(&(path.to_string(), confirmed.to_string()))
                && !s
                    .phase
                    .source_acceptances
                    .iter()
                    .any(|r| r.review == a.review)
                && s.recovery_stamp(w, path)? == journal.basis,
            "Source journal, session or reviewed evidence changed. Stop and reconcile"
        );
        let mut next = s.clone();
        next.phase.source_preview = None;
        next.phase.source_journal = None;
        let basis = next
            .phase
            .sizing
            .get_mut(&a.question)
            .context("Missing estimate basis")?;
        ensure!(
            serde_json::to_value(&*basis)? == serde_json::to_value(&a.original)?,
            "Changed estimate receipt"
        );
        if basis.scope.packages().any(|p| p == path) {
            let d = records::parse_document(path, &last.packet.candidate)?;
            basis.scope.pins.insert(path.to_owned(), a.after.clone());
            basis
                .scope
                .scope_pins
                .insert(path.to_owned(), semantic_pin(&d)?);
        }
        next.phase.source_acceptances.push(a.clone());
        let dest = w.path(path)?;
        let current = hash(w.read(path)?.as_bytes());
        if current == a.before {
            let mut original = s.clone();
            original.phase.source_journal = None;
            let checked = original.source_proposal(w, path)?;
            ensure!(
                checked.packet.fingerprint()? == journal.packet && checked.before == a.before,
                "Review changed before source replacement"
            );
            atomic_write(&dest, last.packet.candidate.as_bytes())?;
        }
        ensure!(
            w.read(path)? == last.packet.candidate && s.recovery_stamp(w, path)? == journal.basis,
            "Unexpected source target or inputs. No renewal recorded"
        );
        next.estimate_update(w, &a.question, UPDATE)?;
        self.save(&next).context("Draft written; source confirmation pending. Retry with the same --review-source and --accept-source")?;
        let after = a.after.clone();
        *s = next;
        Ok(format!(
            "Reviewed {path} {after}. Recheck pm validate source_review.frontier and coverage. After all relevant reviews, return with --independent."
        ))
    }
}
