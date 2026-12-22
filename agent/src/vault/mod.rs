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
    /// Publish a clean starter to a missing or empty directory.
    Init,
    /// List offline release baselines whose managed bytes are available.
    History {
        /// Read the exact bytes of a managed path from this release.
        #[arg(long, requires = "path")]
        version: Option<String>,
        #[arg(long, requires = "version")]
        path: Option<String>,
    },
    /// Show the Vault version, bundled version, and upgrade readiness.
    Status,
    /// Preview an upgrade, or apply it with terminal prompts.
    Upgrade {
        /// Apply the reviewed plan in place.
        #[arg(long)]
        apply: bool,
        /// Apply this exact preview without prompting. Required outside an interactive terminal.
        #[arg(long, requires = "apply")]
        expect: Option<String>,
        /// Keep the current contents or absence of a proposed or conflicting file. Repeat per path.
        #[arg(long, value_name = "PATH")]
        keep: Vec<String>,
        /// Explicitly reset only the current managed inventory when no verified base exists.
        #[arg(long)]
        reset_managed: bool,
    },
    /// Roll back an interrupted upgrade or acknowledge its completed commit.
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
            _ => bail!("Use --apply with --expect"),
        },
        Command::Recover => upgrade::recover(&workspace),
    }
}

pub(crate) use upgrade::require_no_pending;

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path)?
        .sync_all()
        .with_context(|| format!("Cannot flush directory {}", path.display()))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
