//! Offline checks for the same instruction inputs required by a selected Chat stage.
use crate::{
    config::Config,
    diagnostics::format_error,
    runtime::{REQUIRED_GOVERNANCE, STAGES},
    skills::Catalog,
    tools,
    workspace::Workspace,
};
use anyhow::{Context, Result, ensure};
use std::path::Path;

#[derive(Debug)]
pub struct Check {
    pub target: String,
    pub error: Option<String>,
}
#[derive(Debug, Default)]
pub struct Report {
    pub language: Option<String>,
    pub checks: Vec<Check>,
}
impl Report {
    fn record<T>(&mut self, target: &str, result: Result<T>) {
        self.checks.push(Check {
            target: target.into(),
            error: result.err().map(|error| format_error(&error)),
        });
    }
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|check| check.error.is_none())
    }
    pub fn display(&self) -> String {
        self.checks
            .iter()
            .map(|check| match &check.error {
                Some(error) => format!(msg!(fmt doctor.fail), check.target, error),
                None => format!(msg!(fmt doctor.pass), check.target),
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// Reads existing files only. Never creates sessions, repairs a Vault or connects to services.
pub fn check_workspace(workspace: &Workspace, stage: &str) -> Report {
    let mut report = Report::default();
    let language = workspace.language().with_context(|| {
        format!(
            msg!(fmt doctor.cannot_validate_chat_language_settings_path),
            workspace.root.join("00_Governance/Settings.md").display()
        )
    });
    report.language = language.as_ref().ok().cloned();
    report.record("00_Governance/Settings.md", language);
    for path in REQUIRED_GOVERNANCE {
        report.record(path, workspace.read(path));
    }
    let Some((_, skill, playbook)) = STAGES.iter().find(|(name, _, _)| *name == stage) else {
        report.record::<()>(
            msg!(doctor.chat_stage),
            Err(anyhow::anyhow!(format!(
                msg!(fmt doctor.unknown_stage_choose_one_of),
                STAGES
                    .iter()
                    .map(|(name, _, _)| *name)
                    .collect::<Vec<_>>()
                    .join(", "),
                stage = stage
            ))),
        );
        return report;
    };
    let skill_path = format!(".agents/skills/{skill}/SKILL.md");
    // Explicitly check the selected entrypoint so an absent directory has a concrete path.
    report.record(&skill_path, workspace.read(&skill_path));
    report.record(
        msg!(doctor.selected_skill_and_declared_dependencies_references),
        Catalog::discover(workspace)
            .and_then(|catalog| catalog.resolve(&[skill.to_string()]).map(|_| ()))
            .with_context(|| {
                format!(
                    msg!(fmt doctor.cannot_load_chat_stage_skill_path),
                    workspace.root.join(&skill_path).display(),
                    skill = skill
                )
            }),
    );
    if !playbook.is_empty() {
        let path = format!("90_Agent/Playbooks/{playbook}.md");
        report.record(&path, workspace.read(&path));
    }
    report
}

/// CLI diagnostic report. All checks remain local, even when MCP servers are configured.
pub fn run(workspace: &Workspace, config_path: &Path, stage: &str) -> Result<()> {
    let config_path = std::path::absolute(config_path)
        .context(msg!(doctor.cannot_resolve_the_provider_configuration_path))?;
    println!(
        msg!(fmt doctor.workspace_configuration_chat_stage),
        workspace.root.display(),
        config_path.display(),
        stage = stage
    );
    let report = check_workspace(workspace, stage);
    println!(msg!(fmt doctor.chat_prerequisites), report.display());
    if let Some(language) = &report.language {
        println!(msg!(fmt doctor.project_language), language = language);
    }
    let mut passed = report.passed();
    match Config::load(&config_path) {
        Ok(config) => {
            let provider = config.active()?;
            println!(
                msg!(fmt doctor.provider_profile_protocol_model),
                config.provider, provider.protocol, provider.model
            );
            println!(
                "Isolated grounding review · tool_choice={} · strict={} (configured, unprobed)",
                if !provider.tools {
                    "disabled"
                } else if provider.require_review_tool {
                    "required"
                } else {
                    "omitted"
                },
                provider.tools
                    && provider.strict_grounding_review
                    && provider.protocol == crate::config::Protocol::Responses
            );
            if let Some(key) = &provider.api_key_env {
                if std::env::var(key).is_ok_and(|value| !value.is_empty()) {
                    println!(msg!(doctor.api_key_environment_variable_present_value));
                } else {
                    passed = false;
                    println!(
                        msg!(fmt doctor.fail_missing_environment_variable_set_it),
                        key = key
                    );
                }
            }
        }
        Err(error) => {
            passed = false;
            println!(
                msg!(fmt doctor.fail_provider_configuration),
                format_error(&error)
            );
        }
    }
    let commands = tools::specs()
        .into_iter()
        .find(|tool| tool.name == "pm")
        .unwrap();
    println!(
        msg!(fmt doctor.pm_operations_native_rust_commands),
        commands.parameters["properties"]["command"]["enum"]
            .as_array()
            .unwrap()
            .len()
    );
    println!(msg!(doctor.provider_mcp_live_compatibility_has_not));
    ensure!(
        passed,
        msg!(doctor.local_chat_prerequisite_checks_failed_use)
    );
    println!(msg!(doctor.local_configuration_and_selected_chat_stage));
    Ok(())
}
