//! Offline, operator-invoked maintenance of the framework files in an Agent PM Vault.
mod access;
mod acl;
mod history;
pub(crate) mod starter;
mod upgrade;

use crate::workspace::Workspace;
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde_json::{Value, json};
use std::path::Path;

/// Keep the existing access rules or leave the original in place. Extended
/// ACLs cannot be represented by the mode and owner alone.
pub(crate) fn preserve_replacement_access(path: &Path, staged: &std::fs::File) -> Result<()> {
    acl::verify_change(path, true)?;
    let current = access::Access::capture(&std::fs::metadata(path)?);
    current.apply(staged)?;
    acl::require_plain(staged, path)?;
    acl::verify_existing(path)
}

#[derive(Subcommand)]
pub enum Command {
    #[command(about = msg!(help.publish_a_clean_starter_to_a))]
    Init,
    #[command(about = msg!(help.list_offline_release_baselines_whose_managed))]
    History {
        #[arg(help = msg!(help.read_the_exact_bytes_of_a))]
        #[arg(long, requires = "path")]
        version: Option<String>,
        #[arg(long, requires = "version")]
        path: Option<String>,
    },
    #[command(about = msg!(help.show_the_vault_version_bundled_version))]
    Status,
    #[command(about = msg!(help.preview_an_upgrade_or_apply_it))]
    Upgrade {
        #[arg(help = msg!(help.apply_the_reviewed_plan_in_place))]
        #[arg(long)]
        apply: bool,
        #[arg(help = msg!(help.apply_this_exact_preview_without_prompting))]
        #[arg(long, requires = "apply")]
        expect: Option<String>,
        #[arg(help = msg!(help.keep_the_current_contents_or_absence))]
        #[arg(long, value_name = "PATH")]
        keep: Vec<String>,
        #[arg(help = msg!(help.explicitly_reset_only_the_current_managed))]
        #[arg(long)]
        reset_managed: bool,
    },
    #[command(about = msg!(help.roll_back_an_interrupted_upgrade_or))]
    Recover,
}

pub fn run(path: &Path, command: &Command) -> Result<Value> {
    if let Command::History { version, path } = command {
        return history::report(version.as_deref().zip(path.as_deref()));
    }
    if let Command::Init = command {
        let target = starter::init(path)?;
        return Ok(json!({
            "status": "initialized",
            "vault": target,
            "framework_version": starter::version(),
        }));
    }
    let workspace = Workspace::open(path)?;
    match command {
        Command::Init | Command::History { .. } => {
            unreachable!("Initialization precedes opening the Vault")
        }
        Command::Status => upgrade::status(&workspace),
        Command::Upgrade {
            apply,
            expect,
            keep,
            reset_managed,
        } => match (apply, expect) {
            (true, expected) => {
                upgrade::apply(&workspace, keep, expected.as_deref(), *reset_managed)
            }
            (false, None) => Ok(serde_json::to_value(upgrade::preview_mode(
                &workspace,
                keep,
                *reset_managed,
            )?)?),
            _ => bail!(msg!(vault.use_apply_with_expect)),
        },
        Command::Recover => upgrade::recover(&workspace),
    }
}

pub(crate) use upgrade::require_no_pending;

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path)?
        .sync_all()
        .with_context(|| format!(msg!(fmt vault.cannot_flush_directory), path.display()))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
