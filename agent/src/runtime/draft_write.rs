//! One publication path for ordinary and conditional Chat drafts.
use super::*;

impl Session {
    // A provider ID is reusable across responses. Locate this response first,
    // then require its native execution, including the legacy no-ID case.
    fn verify_dispatch(&self, w: &Workspace, call: &Call, args: &Value) -> Result<()> {
        let (index, wire) = self
            .history
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, item)| {
                replay::calls(item)
                    .find(|c| replay::call_id(c).ok() == Some(call.id.as_str()))
                    .map(|c| (i, c))
            })
            .context("Missing original draft dispatch")?;
        let (name, raw) = replay::function(wire)?;
        let execution = self.tool_execution_at(index, &call.id);
        ensure!(
            name == "write_draft" && call.name == name && execution == call.execution_id.as_deref(),
            "Draft execution changed. Discard pending and re-plan."
        );
        if let Some(id) = execution {
            let dispatch = self
                .execution_index(id)
                .context("Ambiguous draft execution")?;
            ensure!(
                self.tool_executions
                    .last_key_value()
                    .is_some_and(|(&latest, _)| dispatch == latest),
                "Draft execution superseded. Discard pending and re-plan."
            );
        }
        let mut original: Value = serde_json::from_str(raw)?;
        if &original != args && !estimate_command(&original) {
            self.resolve_pins(w, &mut original)?;
        }
        ensure!(
            &original == args,
            "Draft arguments changed. Discard pending and re-plan."
        );
        Ok(())
    }

    pub(super) fn requires_draft_preview(
        &self,
        w: &Workspace,
        args: &Value,
        packet: &grounding::Packet,
    ) -> Result<bool> {
        let meta = parse_note(&packet.candidate)?.0;
        Ok(crate::draft_lifecycle::requires_preview(
            self.chat
                .as_ref()
                .and_then(|c| c.instructions.last().map(String::as_str))
                .or_else(|| {
                    self.chat_objective
                        .and_then(|index| self.rewind_prompt(index))
                })
                .or_else(|| {
                    self.goal
                        .as_ref()?
                        .active_criteria()
                        .map(|c| c.objective.as_str())
                }),
            self.preview_drafts || self.selection().is_some() || args["preview"] == true,
            estimate_command(args),
            &meta,
        ) || crate::draft_lifecycle::changes_sprint(
            w,
            &packet.path,
            args["expected_hash"].as_str(),
            &meta,
        )?)
    }

    pub(super) fn check_draft_support(
        &self,
        w: &Workspace,
        call: &Call,
        packet: &grounding::Packet,
    ) -> Result<()> {
        let fingerprint = packet.fingerprint()?;
        let observation = self
            .draft_reviews
            .iter()
            .rev()
            .find(|r| r.local_id() == call.local_id() && r.packet_sha256 == fingerprint)
            .context("Missing review for this draft execution")?;
        ensure!(
            draft_history::supported_response(observation, &packet.path, &packet.candidate_sha256)?,
            "Missing supported review for this draft execution"
        );
        grounding::check_plan_holds(
            w,
            packet,
            observation.review.as_ref().context("Missing review")?,
            |path| self.held_remainder(path),
        )
    }
}

impl Runtime {
    // Source renewals have no author dispatch and carry their own approval
    // prefix and journal. Native drafts pin the effective permission, not just
    // the optional preview argument, and only baselines covering this packet.
    pub(super) fn review_authority(
        &self,
        s: &Session,
        call: &Call,
        packet: &grounding::Packet,
    ) -> Result<(String, Option<String>)> {
        if call.execution_id.is_none() && s.phase.is_source_review(&packet.path, &call.id) {
            return Ok((String::new(), None));
        }
        let args: Value = serde_json::from_str(&call.arguments)?;
        s.verify_dispatch(&self.workspace, call, &args)?;
        let args = s.draft_args(&self.workspace, &args)?;
        let guidance = self.review_guidance_digest(s)?;
        let preview = s.requires_draft_preview(&self.workspace, &args, packet)?;
        let applicable = baseline(&self.workspace, packet)?;
        let authorization = hash(&serde_json::to_vec(&(call, preview, &applicable))?);
        for r in s
            .draft_reviews
            .iter()
            .filter(|r| r.local_id() == call.local_id())
        {
            ensure!(
                r.call_id == call.id && r.execution_id == call.execution_id,
                "Review dispatch changed"
            );
            ensure!(
                r.terminal.is_some() || r.authorization_sha256.is_none(),
                "Missing review terminal"
            );
            if let Some(t) = &r.terminal {
                ensure!(
                    t.transport.context_sha256 == guidance,
                    "Review instructions changed. Restore them or discard pending and re-plan."
                );
                ensure!(
                    r.authorization_sha256.as_ref() == Some(&authorization),
                    "Review permission or applicable baseline changed. Restore it or discard pending and re-plan."
                );
            }
        }
        Ok((guidance, Some(authorization)))
    }

    pub(crate) fn verify_reviewed_draft(
        &self,
        s: &Session,
        call: &Call,
        packet: &grounding::Packet,
    ) -> Result<()> {
        self.review_authority(s, call, packet)?;
        let args = s.draft_args(&self.workspace, &serde_json::from_str(&call.arguments)?)?;
        if s.is_chat()
            && crate::draft_lifecycle::status_repair(
                &self.workspace,
                &packet.path,
                args["expected_hash"].as_str(),
                &packet.candidate,
            )?
        {
            return Ok(());
        }
        let scopes = self.design_bindings(s, packet, &args)?;
        s.replay_support(packet, call.local_id(), &scopes)?;
        s.check_draft_support(&self.workspace, call, packet)
    }
}

pub(super) fn baseline(w: &Workspace, packet: &grounding::Packet) -> Result<String> {
    crate::draft_preview::baseline_digest(&crate::records::Records::for_edit(w)?, packet)
}

pub(super) struct Reviewed<'a> {
    pub packet: &'a grounding::Packet,
    pub identity: Option<&'a (String, String)>,
    pub baseline: Option<&'a str>,
}

impl Reviewed<'_> {
    pub(super) fn commit(
        &self,
        rt: &Runtime,
        s: &Session,
        call: &Call,
        args: &Value,
    ) -> Result<Value> {
        self.commit_with_proof(rt, s, call, args, None)
    }
    pub(super) fn commit_with_proof(
        &self,
        rt: &Runtime,
        s: &Session,
        call: &Call,
        args: &Value,
        publication: Option<&crate::claims::Publication>,
    ) -> Result<Value> {
        let w = &rt.workspace;
        let packet = self.packet;
        let target = w.path(&packet.path)?;
        let check = |_: &std::fs::File| -> Result<()> {
            let current = if let Some(preview) = &s.draft_preview {
                ensure!(
                    preview.confirmed_at.is_some(),
                    "Confirm the draft preview before saving"
                );
                preview.ensure_current(rt, call, args, s)?
            } else {
                ensure!(
                    !s.requires_draft_preview(w, args, packet)?,
                    "Missing required draft preview"
                );
                ensure!(
                    self.baseline == Some(baseline(w, packet)?.as_str()),
                    "Applicable baseline changed before write"
                );
                rt.recheck_document(s, args, self.identity.is_some())?
            };
            ensure!(
                current.fingerprint()? == packet.fingerprint()?
                    && current.candidate == packet.candidate,
                "Draft or evidence changed before write"
            );
            rt.verify_reviewed_draft(s, call, packet)?;
            if let Some(proof) = publication {
                proof.stage(w)?;
            }
            Ok(())
        };
        if args["expected_hash"].is_null() && !estimate_command(args) {
            crate::workspace::atomic_create_with(&target, packet.candidate.as_bytes(), check)?;
        } else {
            crate::workspace::atomic_write_with(&target, packet.candidate.as_bytes(), |file| {
                check(file)?;
                crate::draft_lifecycle::before_replace(w, &packet.path)
            })?;
        }
        Ok(
            json!({"status":"draft_saved","sha256":packet.candidate_sha256,"semantic_review":"required"}),
        )
    }
}
