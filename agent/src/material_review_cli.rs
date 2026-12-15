//! Operator-only public CLI. This command is intentionally outside the PM tool registry.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use pm_agent::{
    editing::{Edit, Preview, Target},
    workspace::{Workspace, WorkspaceLock, hash},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    fs::File,
    io::{self, BufRead, IsTerminal, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(
    name = "pm-agent pm review",
    about = "Preview a proposed material review or record it after operator confirmation"
)]
struct Command {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Show the proposed review and digest without writing to the Vault.
    Preview {
        /// JSON proposal file, or - to read standard input.
        #[arg(long)]
        proposal: PathBuf,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Inspect and confirm a previously previewed proposal in a controlling terminal.
    Record {
        /// The same JSON proposal file used for preview.
        #[arg(long)]
        proposal: PathBuf,
        /// Exact digest printed by preview.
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
        Box::new(File::open(path).context("Cannot open proposal")?)
    };
    let mut bytes = Vec::new();
    input.take(131073).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 131072, "Proposal exceeds 128 KiB");
    let p: Proposal = serde_json::from_slice(&bytes).context("Invalid material review proposal")?;
    ensure!(
        (p.review_basis == "original_and_extraction") == p.observed_extraction_sha256.is_some(),
        "Supply observed_extraction_sha256 exactly when reviewing original_and_extraction"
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
        ensure!(!value.trim().is_empty(), "Proposal needs {key}");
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
fn display(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if c != '\n'
                && (c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

fn ask(input: &mut impl BufRead, output: &mut File, prompt: &str) -> Result<String> {
    write!(output, "{prompt} ")?;
    output.flush()?;
    let mut line = String::new();
    ensure!(input.read_line(&mut line)? != 0, "Review cancelled");
    let answer = line.trim();
    ensure!(!answer.is_empty(), "Review cancelled");
    Ok(answer.to_owned())
}

pub fn run(root: &Path, args: &[String]) -> Result<()> {
    let cmd = Command::parse_from(
        std::iter::once("pm-agent pm review").chain(args.iter().map(String::as_str)),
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
                    "Proposed review (draft) · {}\n{}\nSuggested outcome: {}\nProposal SHA-256: {}",
                    display(&p.preview.path),
                    display(&p.preview.content),
                    display(&p.suggested),
                    p.digest
                );
            }
        }
        Action::Record { proposal, expect } => {
            ensure!(
                proposal != Path::new("-") && io::stdin().is_terminal(),
                "Record requires a proposal file and an interactive controlling terminal"
            );
            let mut tty = File::options()
                .read(true)
                .write(true)
                .open("/dev/tty")
                .context("Record requires an interactive controlling terminal")?;
            let mut input = io::BufReader::new(tty.try_clone()?);
            let mut p = prepare(&w, &proposal)?;
            ensure!(
                p.digest == expect,
                "Proposal or project changed; preview again"
            );
            writeln!(
                tty,
                "Proposed observations for {}\n{}\nSuggested outcome: {}",
                display(&p.preview.path),
                display(&p.preview.content),
                display(&p.suggested)
            )?;
            for (key, prompt) in [
                ("reviewed_by", "Actual reviewer:"),
                ("reviewed_at", "Actual review time (RFC3339):"),
                (
                    "outcome",
                    "Your observed outcome (verified / follow_up / unavailable):",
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
                "Proposal or project changed; preview again"
            );
            writeln!(
                tty,
                "Final review for {}\n{}\n{}",
                display(&final_review.path),
                display(&final_review.content),
                display(&final_review.warnings.join("\n"))
            )?;
            ensure!(
                ask(
                    &mut input,
                    &mut tty,
                    "Confirm the scope, coverage, observations and outcome above. Type RECORD to save:"
                )? == "RECORD",
                "Review cancelled"
            );
            ensure!(
                prepare(&w, &proposal)?.digest == expect,
                "Proposal or project changed; preview again"
            );
            let _lock = WorkspaceLock::acquire(&w)?;
            ensure!(
                prepare(&w, &proposal)?.digest == expect,
                "Proposal or project changed; preview again"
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
