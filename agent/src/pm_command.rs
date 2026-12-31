//! Native PM command arguments and operator permissions shared by all entry points.
use crate::workspace::Workspace;
use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::Value;
use std::path::{Component, Path};

#[derive(Parser)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Clone, Copy)]
pub(crate) struct Permission {
    /// Increment when a change to the operation or its arguments alters what a grant authorizes.
    pub(crate) revision: u32,
    pub(crate) reason: &'static str,
    exempt: fn(&[Value]) -> bool,
}

const fn reviewed(
    revision: u32,
    reason: &'static str,
    exempt: fn(&[Value]) -> bool,
) -> Option<Permission> {
    Some(Permission {
        revision,
        reason,
        exempt,
    })
}

fn settings_read(args: &[Value]) -> bool {
    args.is_empty()
}

fn registered_asset(args: &[Value]) -> bool {
    let [file] = args else { return false };
    file.as_str().is_some_and(|path| {
        path.starts_with("01_Sources/Assets/")
            && Path::new(path)
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
    })
}

fn no_exemption(_: &[Value]) -> bool {
    false
}

pub(crate) struct Operation {
    pub(crate) name: &'static str,
    pub(crate) title: &'static str,
    pub(crate) permission: Option<Permission>,
    handler: Handler,
}

enum Handler {
    Governance,
    Planning,
}

impl Operation {
    pub(crate) fn is_governance(&self) -> bool {
        matches!(self.handler, Handler::Governance)
    }

    pub(crate) fn run(&self, workspace: &Workspace, args: &[String]) -> Result<Value> {
        match self.handler {
            Handler::Governance => crate::governance::run(workspace, self.name, args),
            Handler::Planning => crate::planning::run(workspace, args),
        }
    }
}

// Governance entries declare their clap variant alongside the display and approval
// contract. Planning keeps its standalone parser for its existing help and error format.
macro_rules! pm_commands {
    ($( $name:literal, $title:expr, $permission:expr =>
        $handler:ident $( ( $variant:ident $( { $($fields:tt)* } )? ) )?; )*) => {
        #[derive(Subcommand)]
        pub(crate) enum Command {
            $( $( #[command(name = $name)] $variant $( { $($fields)* } )?, )? )*
        }

        pub(crate) static OPERATIONS: &[Operation] = &[
            $( Operation { name: $name, title: $title, permission: $permission, handler: Handler::$handler }, )*
        ];
    };
}

pm_commands! {
    "validate", msg!(pm_command.validate_project_documents), None => Governance(Validate {
        #[arg(long)]
        strict: bool,
    });
    "execution-scope", msg!(pm_command.capture_execution_scope), None => Governance(ExecutionScope {
        #[arg(long,required=true)] case:Vec<String>,
        #[arg(long)] build:String,
        #[arg(long,required=true)] evidence:Vec<String>,
    });
    "coverage", msg!(pm_command.check_requirement_coverage), None => Governance(Coverage);
    "plan", msg!(pm_command.calculate_effort_and_capacity), None => Planning;
    "status", msg!(pm_command.review_project_status), None => Governance(Status);
    "delivery", msg!(pm_command.review_delivery_readiness), None => Governance(Delivery);
    "questions", msg!(pm_command.review_open_questions), None => Governance(Questions);
    "materials", msg!(pm_command.inspect_source_materials), None => Governance(Materials {
        id: Option<String>,
    });
    "inspect", msg!(pm_command.inspect_document_references_and_versions), None => Governance(Inspect {
        id: String,
        #[arg(long, conflicts_with = "source")]
        baseline: Option<String>,
        #[arg(long)]
        source: bool,
    });
    "trace", msg!(pm_command.trace_dependencies), None => Governance(Trace { id: String, });
    "impact", msg!(pm_command.analyze_change_impact), None => Governance(Impact {
        id: String,
    });
    "fingerprint", msg!(pm_command.check_document_version_fingerprints), None => Governance(Fingerprint {
        id: String,
        #[arg(long)]
        baseline: Option<String>,
    });
    "settings", msg!(pm_command.inspect_or_update_project_settings), reviewed(
        1,
        "This operation changes project settings or document language.",
        settings_read,
    ) => Governance(Settings {
        #[arg(long)]
        document_language: Option<String>,
    });
    "intake", msg!(pm_command.import_new_and_changed_inbox_materials), None => Governance(Intake);
    "ingest", msg!(pm_command.import_source_material), reviewed(
        1,
        "This operation imports material from outside registered workspace assets.",
        registered_asset,
    ) => Governance(Ingest {
        file: String,
    });
    "repo-add", msg!(pm_command.register_source_repository), reviewed(
        1,
        "This operation registers an external repository source.",
        no_exemption,
    ) => Governance(RepoAdd {
        #[arg(long)]
        id: String,
        #[arg(long)]
        path: String,
        #[arg(long, default_value = "openwiki")]
        wiki: String,
        #[arg(long)]
        code_root: Vec<String>,
    });
    "sync", msg!(pm_command.capture_repository_snapshot), None => Governance(Sync {
        #[arg(long)]
        repo: String,
    });
    "evidence", msg!(pm_command.capture_source_evidence), None => Governance(Evidence {
        #[arg(long, required_unless_present="mnemonic", conflicts_with="mnemonic")]
        id: Option<String>,
        #[arg(long, value_parser = crate::sources::mnemonic)]
        mnemonic: Option<String>,
        #[arg(long)]
        claim: String,
        #[arg(long, required_unless_present = "repo", conflicts_with = "repo", requires="locator")]
        source: Option<String>,
        #[arg(long, requires="source")]
        locator: Option<String>,
        #[arg(long, required_unless_present = "source", requires_all=["path","start","end"])]
        repo: Option<String>,
        #[arg(long, requires="repo")]
        path: Option<String>,
        #[arg(long, requires="repo")]
        start: Option<usize>,
        #[arg(long, requires="repo")]
        end: Option<usize>,
    });
    "prepare", msg!(pm_command.prepare_an_unexecuted_work_packet), None => Governance(Prepare {
        stage: String,
        #[arg(long)]
        focus: Vec<String>,
    });
    "baseline", msg!(pm_command.create_a_baseline_candidate), None => Governance(Baseline {
        #[arg(long)]
        id: String,
        #[arg(long, required = true)]
        include: Vec<String>,
    });
    "okf-export", msg!(pm_command.export_knowledge_bundle), reviewed(
        1,
        "This operation writes a knowledge bundle outside the Vault.",
        no_exemption,
    ) => Governance(OkfExport {
        #[arg(long)]
        output: String,
    });
    "okf-check", msg!(pm_command.check_knowledge_bundle), None => Governance(OkfCheck {
        path: String,
    });
}

pub(crate) fn find(name: &str) -> Option<&'static Operation> {
    OPERATIONS.iter().find(|operation| operation.name == name)
}

pub(crate) fn requires_approval(name: Option<&str>, args: &Value) -> bool {
    let values = args.as_array().map(Vec::as_slice);
    if matches!(values, Some([flag]) if flag.as_str() == Some("--help")) {
        return false;
    }
    let Some(operation) = name.and_then(find) else {
        return true;
    };
    operation
        .permission
        .is_some_and(|permission| !values.is_some_and(permission.exempt))
}
