//! Operator-only public CLI. This command is intentionally outside the PM tool registry.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use pm_agent::operator_terminal::{ask, display};
use pm_agent::{
    editing::{Edit, Preview, Target},
    workspace::{Workspace, WorkspaceLock, hash},
};
use serde::Deserialize;
use serde_json::json;
use std::fs::File;
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(
    name = "pm-agent pm review",
    about = msg!(help.preview_a_proposed_material_review_or)
)]
struct Command {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = msg!(help.show_the_proposed_review_and_digest))]
    Preview {
        #[arg(help = msg!(help.json_proposal_file_or_to_read))]
        #[arg(long)]
        proposal: PathBuf,
        #[arg(help = msg!(help.emit_machine_readable_json))]
        #[arg(long)]
        json: bool,
    },
    #[command(about = msg!(help.inspect_and_confirm_a_previously_previewed))]
    Record {
        #[arg(help = msg!(help.the_same_json_proposal_file_used))]
        #[arg(long)]
        proposal: PathBuf,
        #[arg(help = msg!(help.exact_digest_printed_by_preview))]
        #[arg(long)]
        expect: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    target_id: String,
    observed_target_sha256: String,
    observed_original_sha256: String,
    observed_extraction_sha256: Option<String>,
    id: String,
    title: String,
    body: String,
    coverage: String,
    locator: String,
    review_scope: String,
    review_method: String,
    review_basis: String,
    suggested_outcome: String,
    findings: String,
    #[serde(default)]
    follow_up: String,
    #[serde(default)]
    previous_records: Vec<String>,
}

struct Prepared {
    edit: Edit,
    preview: Preview,
    digest: String,
    suggested: String,
}

fn prepare(w: &Workspace, path: &Path) -> Result<Prepared> {
    let input: Box<dyn Read> = if path == Path::new("-") {
        Box::new(io::stdin())
    } else {
        Box::new(File::open(path).context(msg!(material_review_cli.cannot_open_proposal))?)
    };
    let mut bytes = Vec::new();
    input.take(131073).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 131072,
        msg!(material_review_cli.proposal_exceeds_kib)
    );
    let p: Proposal = serde_json::from_slice(&bytes)
        .context(msg!(material_review_cli.invalid_material_review_proposal))?;
    ensure!(
        (p.review_basis == "original_and_extraction") == p.observed_extraction_sha256.is_some(),
        msg!(material_review_cli.supply_observed_extraction_sha256_exactly_when)
    );
    let mut edit = Edit::material_review_from_observation(
        w,
        &p.target_id,
        &p.observed_target_sha256,
        &p.observed_original_sha256,
        p.observed_extraction_sha256.as_deref(),
    )?;
    for (key, value) in [
        ("id", &p.id),
        ("title", &p.title),
        ("coverage", &p.coverage),
        ("locator", &p.locator),
        ("review_scope", &p.review_scope),
        ("review_method", &p.review_method),
        ("review_basis", &p.review_basis),
        ("outcome", &p.suggested_outcome),
        ("findings", &p.findings),
    ] {
        ensure!(
            !value.trim().is_empty(),
            format!(msg!(fmt material_review_cli.proposal_needs), key = key)
        );
        edit.apply(&Target::Property(key.into()), value)?;
    }
    edit.apply(&Target::Property("follow_up".into()), &p.follow_up)?;
    edit.apply(
        &Target::Property("previous_records".into()),
        &p.previous_records.join("\n"),
    )?;
    edit.apply(&Target::Body, &p.body)?;
    let preview = edit.preview(w)?;
    let digest = hash(&serde_json::to_vec(&(
        "material-review-preview-v1",
        hash(&bytes),
        preview.fingerprint()?,
    ))?);
    Ok(Prepared {
        edit,
        preview,
        digest,
        suggested: p.suggested_outcome,
    })
}

// Escape terminal controls in untrusted document content, preserving line breaks.
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    let cmd = Command::parse_from(
        std::iter::once(msg!(material_review_cli.pm_agent_pm_review))
            .chain(args.iter().map(String::as_str)),
    );
    let w = Workspace::open(root)?;
    match cmd.action {
        Action::Preview {
            proposal,
            json: as_json,
        } => {
            let p = prepare(&w, &proposal)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &json!({"proposal_sha256":p.digest,"path":p.preview.path,"suggested_outcome":p.suggested,"draft_content":p.preview.content,"warnings":p.preview.warnings})
                    )?
                );
            } else {
                println!(
                    msg!(fmt material_review_cli.proposed_review_draft_suggested_outcome_proposal),
                    display(&p.preview.path),
                    display(&p.preview.content),
                    display(&p.suggested),
                    p.digest
                );
            }
        }
        Action::Record { proposal, expect } => {
            ensure!(
                proposal != Path::new("-"),
                msg!(material_review_cli.record_requires_a_proposal_file_and)
            );
            let mut tty = pm_agent::operator_terminal::open()?;
            let mut input = io::BufReader::new(tty.try_clone()?);
            let mut p = prepare(&w, &proposal)?;
            ensure!(
                p.digest == expect,
                msg!(material_review_cli.proposal_or_project_changed_preview_again)
            );
            writeln!(
                tty,
                msg!(fmt material_review_cli.proposed_observations_for_suggested_outcome),
                display(&p.preview.path),
                display(&p.preview.content),
                display(&p.suggested)
            )?;
            for (key, prompt) in [
                ("reviewed_by", msg!(material_review_cli.actual_reviewer)),
                (
                    "reviewed_at",
                    msg!(material_review_cli.actual_review_time_rfc3339),
                ),
                (
                    "outcome",
                    msg!(material_review_cli.your_observed_outcome_verified_follow_up),
                ),
            ] {
                p.edit.apply(
                    &Target::Property(key.into()),
                    &ask(&mut input, &mut tty, prompt)?,
                )?;
            }
            p.edit
                .apply(&Target::Property("workflow_status".into()), "recorded")?;
            let final_review = p.edit.preview(&w)?;
            ensure!(
                prepare(&w, &proposal)?.digest == expect,
                msg!(material_review_cli.proposal_or_project_changed_preview_again)
            );
            writeln!(
                tty,
                msg!(fmt material_review_cli.final_review_for),
                display(&final_review.path),
                display(&final_review.content),
                display(&final_review.warnings.join("\n"))
            )?;
            ensure!(
                ask(
                    &mut input,
                    &mut tty,
                    msg!(material_review_cli.confirm_the_scope_coverage_observations_and)
                )? == "RECORD",
                msg!(material_review_cli.review_cancelled)
            );
            ensure!(
                prepare(&w, &proposal)?.digest == expect,
                msg!(material_review_cli.proposal_or_project_changed_preview_again)
            );
            let _lock = WorkspaceLock::acquire(&w)?;
            ensure!(
                prepare(&w, &proposal)?.digest == expect,
                msg!(material_review_cli.proposal_or_project_changed_preview_again)
            );
            let saved = p.edit.save(&w, &final_review)?;
            println!(
                "{}",
                json!({"path":saved.path,"audit_path":saved.audit_path,"warning":saved.warning})
            );
        }
    }
    Ok(())
}
