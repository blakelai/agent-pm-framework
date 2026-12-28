use crate::{
    baselines,
    grounding::Packet,
    inspection,
    provider::Call,
    records::Records,
    workspace::{Workspace, hash, parse_note},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, fmt::Write, fs};

const BASELINES: &str = "00_Governance/Baselines";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preview {
    pub id: String,
    pub path: String,
    pub text: String,
    pub(crate) packet_sha256: String,
    #[serde(default)]
    pub(crate) scoped_prd: bool,
    call_sha256: String,
    baselines_sha256: String,
    pub(crate) confirmed_at: Option<String>,
}

impl Preview {
    pub(crate) fn new(
        w: &Workspace,
        call: &Call,
        args: &Value,
        packet: &Packet,
        scoped_prd: bool,
    ) -> Result<Self> {
        let before = if let Some(expected) = args["expected_hash"].as_str() {
            let before = w.read(&packet.path)?;
            ensure!(
                hash(before.as_bytes()) == expected,
                "Original changed before preview"
            );
            before
        } else {
            String::new()
        };
        let diff = inspection::diff(&before, &packet.candidate)?;
        let records = Records::for_edit(w)?;
        let baselines = baseline_versions(&records, packet)?;
        let mut text = format!("{}\n\nProposed changes\n", packet.path);
        for line in diff.lines.iter().filter(|line| line.kind != ' ') {
            let number = line.old.or(line.new).unwrap_or_default();
            writeln!(text, "{} {number:>4}  {}", line.kind, line.text)?;
        }
        if diff.old_sha256 == diff.new_sha256 {
            text.push_str("No changes.\n");
        } else if diff.old_final_newline != diff.new_final_newline {
            writeln!(
                text,
                "Final newline: {}",
                if diff.new_final_newline {
                    "added"
                } else {
                    "removed"
                }
            )?;
        }
        text.push_str("\nCited evidence (including traced sources)\n");
        for (path, sha) in packet.pins() {
            writeln!(text, "- {path} · SHA256 {sha}")?;
        }
        let meta = parse_note(&packet.candidate)?.0;
        if let Some(obs) = meta.get("capacity_observation") {
            let src = packet
                .sources
                .iter()
                .find(|s| s.path == meta["capacity_source"])
                .context("Missing original observation")?;
            let (_, _, lo, hi) =
                crate::planning::discussion_input(&meta, &src.content, &packet.document_language)?;
            writeln!(
                text,
                "\nCheck the proposed transcription against {} lines {lo}-{hi}. Reject any mismatch, missing range or unsupported assumption. Discussion draft only.\n{}",
                src.path,
                serde_json::to_string_pretty(obs)?
            )?;
            for (i, line) in src
                .content
                .lines()
                .enumerate()
                .skip(lo - 1)
                .take(hi - lo + 1)
            {
                writeln!(text, "  {} | {}", i + 1, line)?;
            }
        }
        if !baselines.is_empty() {
            text.push_str("\nApplicable baseline manifests\n");
            for baseline in &baselines {
                writeln!(text, "- {} · SHA256 {}", baseline.id, baseline.manifest)?;
            }
        }
        text.push_str("\nOpen questions\n");
        let mut open = records
            .active
            .iter()
            .filter(|d| d.kind == "question" && d.metadata["workflow_status"] == "open")
            .peekable();
        if open.peek().is_none() {
            text.push_str("None recorded.\n");
        }
        for question in open {
            writeln!(text, "- {} · {}", question.path, question.title)?;
        }
        ensure!(
            text.len() <= 96 * 1024,
            "Draft preview exceeds 96 KiB; narrow the proposal so it can be reviewed in full"
        );
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            path: packet.path.clone(),
            text,
            packet_sha256: packet.fingerprint()?,
            scoped_prd,
            call_sha256: hash(&serde_json::to_vec(call)?),
            baselines_sha256: hash(&serde_json::to_vec(&baselines)?),
            confirmed_at: None,
        })
    }

    pub(crate) fn ensure_current(
        &self,
        runtime: &crate::runtime::Runtime,
        call: &Call,
        args: &Value,
        session: &crate::runtime::Session,
    ) -> Result<Packet> {
        let w = &runtime.workspace;
        ensure!(
            self.call_sha256 == hash(&serde_json::to_vec(call)?),
            "Draft call changed"
        );
        let packet = if self.scoped_prd && crate::runtime::estimate_command(args) {
            session.estimate_packet(w, args)?
        } else if self.scoped_prd {
            let (meta, _) = parse_note(crate::tools::string(args, "content")?)?;
            runtime.scoped_packet(
                session,
                args,
                &(
                    crate::tools::string(&meta, "id")?.into(),
                    crate::tools::string(&meta, "type")?.into(),
                ),
            )?
        } else {
            Packet::prepare(w, args)?
        };
        ensure!(
            self.packet_sha256 == packet.fingerprint()?,
            "Draft or evidence changed"
        );
        let baselines = baseline_versions(&Records::for_edit(w)?, &packet)?;
        ensure!(
            self.baselines_sha256 == hash(&serde_json::to_vec(&baselines)?),
            "Applicable baseline versions or decisions changed"
        );
        runtime.verify_reviewed_draft(session, call, &packet)?;
        Ok(packet)
    }
}

#[derive(Serialize)]
struct BaselineVersion {
    id: String,
    manifest: String,
    decisions: Vec<String>,
}

fn baseline_versions(records: &Records, packet: &Packet) -> Result<Vec<BaselineVersion>> {
    let (candidate, _) = parse_note(&packet.candidate)?;
    let id = candidate["id"].as_str().context("Draft needs an ID")?;
    let w = &records.workspace;
    let mut applicable = BTreeSet::new();
    for source in &packet.sources {
        if let Some((id, _)) = source
            .path
            .strip_prefix(&format!("{BASELINES}/"))
            .and_then(|p| p.split_once('/'))
        {
            applicable.insert(id.to_owned());
        }
        if let Some(document) = records.active.iter().find(|d| d.path == source.path)
            && let Some(id) = document.metadata["baseline_id"].as_str()
        {
            applicable.insert(id.to_owned());
        }
    }
    let directory = w.path(BASELINES)?;
    if directory.exists() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Baseline directory name must be UTF-8"))?;
            let path = format!("{BASELINES}/{name}/manifest.json");
            if w.path(&path)?.is_file() {
                let manifest: Value = serde_json::from_str(&w.read(&path)?)
                    .with_context(|| format!("Invalid baseline manifest: {path}"))?;
                if manifest["documents"].get(id).is_some() {
                    applicable.insert(name);
                }
            }
        }
    }
    applicable
        .into_iter()
        .map(|id| {
            let (_, sha256) = baselines::load(w, &id)?;
            let mut decisions = records
                .active
                .iter()
                .filter(|d| {
                    d.kind == "decision"
                        && d.metadata["decision_type"] == "baseline_approval"
                        && d.metadata["baseline_id"] == id
                })
                .map(|d| d.hash.clone())
                .collect::<Vec<_>>();
            decisions.sort();
            Ok(BaselineVersion {
                id,
                manifest: sha256,
                decisions,
            })
        })
        .collect()
}

pub(crate) fn baseline_digest(records: &Records, packet: &Packet) -> Result<String> {
    Ok(hash(&serde_json::to_vec(&baseline_versions(
        records, packet,
    )?)?))
}
