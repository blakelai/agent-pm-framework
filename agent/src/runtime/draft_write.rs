//! One publication path for ordinary and conditional Chat drafts.
use super::*;

impl Session {
    pub(super) fn requires_draft_preview(
        &self,
        w: &Workspace,
        args: &Value,
        packet: &grounding::Packet,
    ) -> Result<bool> {
        let meta = parse_note(&packet.candidate)?.0;
        Ok(crate::draft_lifecycle::requires_preview(
            self.chat_objective
                .and_then(|index| self.rewind_prompt(index))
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
        call: &Call,
        packet: &grounding::Packet,
    ) -> Result<()> {
        let fingerprint = packet.fingerprint()?;
        let observation = self
            .draft_reviews
            .iter()
            .rev()
            .find(|r| {
                r.execution_id.as_deref().unwrap_or(&r.call_id) == call.local_id()
                    && r.packet_sha256 == fingerprint
            })
            .context("Missing review for this draft execution")?;
        ensure!(
            draft_history::supported_candidate(
                observation,
                &packet.path,
                &packet.candidate_sha256
            )?,
            "Missing supported review for this draft execution"
        );
        Ok(())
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
                if let Some(identity) = self.identity {
                    rt.scoped_packet(s, args, identity)?
                } else {
                    grounding::Packet::prepare(w, args)?
                }
            };
            ensure!(
                current.fingerprint()? == packet.fingerprint()?
                    && current.candidate == packet.candidate,
                "Draft or evidence changed before write"
            );
            s.check_draft_support(call, packet)
        };
        if args["expected_hash"].is_null() && !estimate_command(args) {
            crate::workspace::atomic_create_with(&target, packet.candidate.as_bytes(), check)?;
        } else {
            crate::workspace::atomic_write_with(&target, packet.candidate.as_bytes(), check)?;
        }
        Ok(
            json!({"status":"draft_saved","sha256":packet.candidate_sha256,"semantic_review":"required"}),
        )
    }
}
