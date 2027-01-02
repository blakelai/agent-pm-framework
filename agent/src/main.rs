include!(concat!(env!("OUT_DIR"), "/messages.rs"));

mod chat_cli;
mod material_review_cli;

use anyhow::{Result, ensure};
use clap::{Args, Parser, Subcommand};
use pm_agent::{
    change_review,
    clarification::force_withdrawal,
    config::Config,
    goals::{self, Criteria},
    provider::Event,
    runtime::Session,
    session_delete,
    store::Store,
    tools, tui,
    workspace::{Workspace, WorkspaceLock},
};
use std::{io::IsTerminal, path::PathBuf};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(
    version,
    about = msg!(help.local_project_management_agent_for_obsidian)
)]
struct Cli {
    #[arg(long, default_value = ".")]
    vault: PathBuf,
    #[arg(long)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}
#[derive(Subcommand)]
enum Command {
    #[command(about = msg!(help.inspect_or_confirm_a_scoped_forecast))]
    ForecastInput {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        review: bool,
    },

    #[command(about = msg!(help.initialize_inspect_or_upgrade_a_framework))]
    Vault {
        #[command(subcommand)]
        command: pm_agent::vault::Command,
    },
    #[command(about = msg!(help.prepare_explicitly_run_or_inspect_an))]
    Eval {
        #[command(subcommand)]
        command: EvalCommand,
    },
    #[command(about = msg!(help.inspect_or_migrate_the_runtime_database))]
    Storage {
        #[command(subcommand)]
        command: StorageCommand,
    },
    #[command(about = msg!(help.create_verify_or_restore_a_private))]
    Backup {
        #[command(subcommand)]
        command: BackupCommand,
    },
    #[command(about = msg!(help.start_the_terminal_workspace_browser_and))]
    Tui,
    #[command(about = msg!(help.list_project_records_as_json_without))]
    Scan,
    #[command(about = msg!(help.build_the_local_retrieval_catalog_and))]
    Catalog,
    #[command(about = msg!(help.discover_preview_and_apply_reviewed_knowledge))]
    Consolidate {
        #[command(subcommand)]
        action: ConsolidateAction,
    },
    #[command(about = msg!(help.review_archive_expire_or_restore_execution))]
    Retention {
        #[command(subcommand)]
        action: pm_agent::retention::Action,
    },
    #[command(about = msg!(help.query_authored_vault_documents_locally_and))]
    Search(pm_agent::retrieval::Query),
    #[command(about = msg!(help.query_requirements_related_evidence_and_captured))]
    Context(pm_agent::context::Lookup),
    #[command(about = msg!(help.exchange_a_scoped_research_assignment_and))]
    Research {
        #[command(subcommand)]
        action: ResearchAction,
    },
    #[command(about = msg!(help.list_or_delete_saved_agent_sessions))]
    Sessions {
        #[command(subcommand)]
        action: Option<SessionAction>,
    },
    #[command(about = msg!(help.recover_a_blocking_clarification_question_locally))]
    Questions {
        #[command(subcommand)]
        action: QuestionAction,
    },
    #[command(about = msg!(help.inspect_operator_limits_and_saved_session))]
    Budget {
        #[arg(long)]
        session: Option<String>,
    },
    #[command(about = msg!(help.discover_project_skills_and_report_invalid))]
    Skills,
    #[command(about = msg!(help.execute_a_native_pm_command_for))]
    #[command(disable_help_flag = true)]
    Pm {
        command: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(about = msg!(help.run_or_resume_an_agent_task))]
    Chat(Box<chat_cli::ChatArgs>),
    #[command(about = msg!(help.set_or_inspect_evidence_backed_goals))]
    Goal {
        #[command(subcommand)]
        action: GoalAction,
    },
    #[command(about = msg!(help.compare_controlled_document_versions_and_record))]
    ChangeReview {
        #[command(subcommand)]
        action: ReviewAction,
    },
    #[command(about = msg!(help.compare_and_apply_reviewed_planning_simulations))]
    Scenario {
        #[command(subcommand)]
        action: ScenarioAction,
    },
    #[command(about = msg!(help.validate_configuration_and_selected_chat_prerequisites))]
    Doctor {
        #[arg(long, default_value = "workflow")]
        stage: String,
    },
    #[command(about = msg!(help.explicit_synthetic_provider_check_up_to))]
    Probe {
        #[arg(help = msg!(help.select_a_configured_profile_for_this))]
        #[arg(long)]
        profile: Option<String>,
        #[arg(help = msg!(help.show_the_latest_local_observation_without))]
        #[arg(long)]
        last: bool,
    },
}

#[derive(Subcommand)]
enum SessionAction {
    #[command(about = msg!(help.review_deletion_of_a_saved_session))]
    Delete {
        #[arg(help = msg!(help.full_session_id_from_the_sessions))]
        id: String,
        #[arg(help = msg!(help.review_hash_printed_by_running_this))]
        #[arg(long, value_name = "REVIEW_SHA256")]
        expect: Option<String>,
    },
}

#[derive(Subcommand)]
enum QuestionAction {
    #[command(about = msg!(help.review_a_split_effort_question_against))]
    EstimateScope {
        question: String,
        #[arg(long)]
        expect: Option<String>,
    },
    #[command(about = msg!(help.classify_an_open_execution_prerequisite_for))]
    ExecutionScope {
        question: String,
        #[arg(long)]
        target: String,
        #[arg(long)]
        evidence: String,
        #[arg(long)]
        expect: Option<String>,
    },
    #[command(about = msg!(help.preview_or_confirm_a_forced_withdrawal))]
    ForceWithdraw {
        #[arg(help = msg!(help.exact_managed_question_markdown_path_relative))]
        path: String,
        #[arg(help = msg!(help.review_hash_printed_by_running_this))]
        #[arg(long, value_name = "REVIEW_SHA256")]
        expect: Option<String>,
    },
}

#[derive(Subcommand)]
enum ResearchAction {
    #[command(about = msg!(help.list_captured_file_paths_for_an))]
    Files {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        snapshot: Option<String>,
        #[arg(long, default_value = "")]
        prefix: String,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    #[command(about = msg!(help.read_the_selected_captured_files_and))]
    Packet { plan: PathBuf },
    #[command(about = msg!(help.save_the_worker_s_version_bound))]
    Record { plan: PathBuf, finding: PathBuf },
}

#[derive(Subcommand)]
enum ConsolidateAction {
    #[command(about = msg!(help.list_duplicate_overlapping_replaced_and_retired))]
    List(pm_agent::consolidation::Listing),
    #[command(about = msg!(help.show_the_draft_source_versions_incoming))]
    Preview(pm_agent::consolidation::Selection),
    #[command(about = msg!(help.publish_the_previewed_draft_and_its))]
    Apply {
        #[command(flatten)]
        selection: pm_agent::consolidation::Selection,
        #[arg(long)]
        expect: String,
    },
}

#[derive(Subcommand)]
enum ScenarioAction {
    #[command(about = msg!(help.compare_assignment_alternatives_and_save_a))]
    Compare {
        specification: PathBuf,
        #[arg(long)]
        id: String,
    },
    #[command(about = msg!(help.read_a_saved_comparison))]
    Show { comparison: String },
    #[command(about = msg!(help.check_one_saved_alternative_for_application))]
    Review {
        comparison: String,
        scenario: String,
    },
    #[command(about = msg!(help.apply_the_exact_reviewed_assignments_after))]
    Apply {
        comparison: String,
        scenario: String,
        #[arg(long)]
        expect_review: String,
    },
    #[command(about = msg!(help.recover_an_interrupted_scenario_application_with))]
    Recover,
}
#[derive(Args)]
struct ReviewSelection {
    #[arg(help = msg!(help.stable_id_of_the_controlled_document))]
    id: String,
    #[arg(help = msg!(help.manifest_with_an_accepted_approval_decision))]
    #[arg(long)]
    baseline: String,
    #[arg(help = msg!(help.captured_candidate_manifest_omit_to_select))]
    #[arg(long)]
    candidate: Option<String>,
    #[arg(help = msg!(help.additional_evidence_record_ids_to_include))]
    #[arg(long)]
    evidence: Vec<String>,
}

impl From<ReviewSelection> for change_review::Request {
    fn from(selection: ReviewSelection) -> Self {
        Self {
            id: selection.id,
            baseline: selection.baseline,
            candidate: selection.candidate,
            evidence: selection.evidence,
        }
    }
}

#[derive(Subcommand)]
enum ReviewAction {
    #[command(about = msg!(help.read_the_diff_recorded_references_and))]
    Compare {
        #[command(flatten)]
        selection: ReviewSelection,
    },
    #[command(about = msg!(help.save_a_new_review_report_against))]
    Record {
        #[command(flatten)]
        selection: ReviewSelection,
        #[arg(long)]
        review_id: String,
        #[arg(help = msg!(help.exact_basis_sha256_returned_by_compare))]
        #[arg(long)]
        expect: String,
        #[arg(help = msg!(help.file_containing_operator_supplied_semantic_findings))]
        #[arg(long)]
        findings: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum GoalAction {
    #[command(about = msg!(help.save_a_goal_and_its_exact))]
    Set {
        #[arg(long)]
        session: Option<String>,
        #[arg(long, default_value = "workflow", conflicts_with = "session")]
        stage: String,
        #[arg(long)]
        objective: String,
        #[arg(long, required = true)]
        draft: Vec<String>,
        #[arg(help = msg!(help.require_a_successful_native_validation_after))]
        #[arg(long)]
        validate: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = msg!(help.inspect_a_saved_goal_and_the))]
    Status {
        #[arg(long)]
        session: String,
        #[arg(long)]
        json: bool,
    },
    #[command(about = msg!(help.clear_the_goal_from_a_session))]
    Clear {
        #[arg(long)]
        session: String,
        #[arg(long)]
        json: bool,
    },
}
#[derive(Subcommand)]
enum EvalCommand {
    #[command(about = msg!(help.observe_an_isolated_synthetic_vault_after))]
    Observe {
        #[arg(long, value_parser = ["brownfield","greenfield"])]
        case: String,
        #[arg(long, conflicts_with_all=["participant","session"])]
        fixed: bool,
        #[arg(long, required_unless_present = "fixed")]
        participant: Option<PathBuf>,
        #[arg(long, required_unless_present = "fixed")]
        session: Option<String>,
    },
    #[command(about = msg!(help.list_the_built_in_synthetic_cases))]
    List,
    #[command(about = msg!(help.copy_framework_instructions_into_a_new))]
    Prepare {
        #[arg(long)]
        case: String,
        #[arg(long)]
        output: PathBuf,
        #[arg(long, value_parser = ["en", "zh-TW"])]
        language: Option<String>,
    },
    #[command(about = msg!(help.run_a_prepared_case_with_the))]
    Run {
        directory: PathBuf,
        #[arg(help = msg!(help.optional_request_cap_per_test_stage))]
        #[arg(long)]
        max_requests: Option<u64>,
        #[arg(long, default_value_t = 600)]
        timeout_seconds: u64,
    },
    #[command(about = msg!(help.read_saved_observations_and_check_evidence))]
    Inspect { directory: PathBuf },
}
#[derive(Subcommand)]
enum StorageCommand {
    #[command(about = msg!(help.read_the_supported_schema_state_without))]
    Inspect,
    #[command(about = msg!(help.adopt_the_known_legacy_schema_after))]
    Migrate,
}
#[derive(Subcommand)]
enum BackupCommand {
    #[command(about = msg!(help.back_up_the_selected_vault_to))]
    Create {
        #[arg(long)]
        output: PathBuf,
        #[arg(help = msg!(help.include_private_conversations_and_the_durable))]
        #[arg(long)]
        include_sessions: bool,
    },
    #[command(about = msg!(help.verify_archive_structure_and_every_file))]
    Check { archive: PathBuf },
    #[command(about = msg!(help.restore_to_a_new_private_child))]
    Restore {
        archive: PathBuf,
        #[arg(long)]
        parent: PathBuf,
        #[arg(help = msg!(help.restore_saved_sessions_as_well_as))]
        #[arg(long)]
        include_sessions: bool,
    },
}
#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(Command::Pm { command, args }) = &cli.command
        && command == "review"
    {
        return material_review_cli::run(&cli.vault, args);
    }
    if let Some(Command::Vault { command }) = &cli.command {
        let report = pm_agent::vault::run(&cli.vault, command)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    if let Some(Command::Chat(args)) = &cli.command {
        let code = chat_cli::run(args, &cli.vault, cli.config.as_deref()).await?;
        if code != 0 {
            std::process::exit(code);
        }
        return Ok(());
    }
    if let Some(Command::Eval { command }) = &cli.command {
        use pm_agent::evaluation;
        let observation = match command {
            EvalCommand::Observe {
                case,
                participant,
                session,
                ..
            } => {
                let w = Workspace::open(&cli.vault)?;
                let result =
                    evaluation::observe(&w, case, participant.as_deref().zip(session.as_deref()))
                        .await?;
                println!("{}", serde_json::to_string_pretty(&result)?);
                return Ok(());
            }
            EvalCommand::List => {
                println!("{}", serde_json::to_string_pretty(&evaluation::cases())?);
                return Ok(());
            }
            EvalCommand::Prepare {
                case,
                output,
                language,
            } => {
                let source = Workspace::open(&cli.vault)?;
                let language = language.clone().unwrap_or(source.language()?);
                let path = evaluation::prepare(&source, case, output, &language).await?;
                println!(
                    "{}",
                    serde_json::json!({"directory":path,"state":"prepared","model_requests":0})
                );
                return Ok(());
            }
            EvalCommand::Inspect { directory } => evaluation::inspect(directory)?,
            EvalCommand::Run {
                directory,
                max_requests,
                timeout_seconds,
            } => {
                let config = Config::load(cli.config.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(msg!(cli.eval_run_requires_an_explicit_config))
                })?)?;
                let cancel = CancellationToken::new();
                let signal = cancel.clone();
                tokio::spawn(async move {
                    let _ = tokio::signal::ctrl_c().await;
                    signal.cancel();
                });
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                let printer = tokio::spawn(async move {
                    while let Some(event) = rx.recv().await {
                        if let Event::Notice(text) = event
                            && (text.starts_with("Tool:") || text.starts_with("Active Skills:"))
                        {
                            eprintln!("{text}");
                        }
                    }
                });
                let result = evaluation::run(
                    directory,
                    config,
                    *max_requests,
                    *timeout_seconds,
                    &tx,
                    &cancel,
                )
                .await;
                drop(tx);
                printer.await?;
                result?
            }
        };
        println!("{}", serde_json::to_string_pretty(&observation)?);
        if !observation.current
            || matches!(command, EvalCommand::Run { .. })
                && observation.report.mechanical_outcome != evaluation::Outcome::Pass
        {
            std::process::exit(2);
        }
        return Ok(());
    }
    // Recovery must work even when the original Vault and provider configuration are gone.
    if let Some(Command::Backup { command }) = &cli.command {
        use pm_agent::backup;
        let report = match command {
            BackupCommand::Create {
                output,
                include_sessions,
            } => backup::create(&Workspace::open(&cli.vault)?, output, *include_sessions)?,
            BackupCommand::Check { archive } => backup::check(archive)?,
            BackupCommand::Restore {
                archive,
                parent,
                include_sessions,
            } => backup::restore(archive, parent, *include_sessions)?,
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let workspace = Workspace::open(&cli.vault)?;
    let catalog_report = match &cli.command {
        Some(Command::Questions {
            action: QuestionAction::EstimateScope { question, expect },
        }) => Some(pm_agent::clarification::execution::classify_estimate(
            &workspace,
            question,
            expect.as_deref(),
        )?),
        Some(Command::Questions {
            action:
                QuestionAction::ExecutionScope {
                    question,
                    target,
                    evidence,
                    expect,
                },
        }) => Some(pm_agent::clarification::execution::classify(
            &workspace,
            question,
            target,
            evidence,
            expect.as_deref(),
        )?),
        Some(Command::ForecastInput { file, review }) => Some(if *review {
            pm_agent::grounding::package_forecast::review(&workspace, file)?
        } else {
            pm_agent::grounding::package_forecast::preview(&workspace, file)?
        }),
        Some(Command::Retention { action }) => Some(pm_agent::retention::run(&workspace, action)?),
        Some(Command::Consolidate { action }) => {
            use pm_agent::consolidation;
            Some(match action {
                ConsolidateAction::List(options) => consolidation::list(&workspace, options)?,
                ConsolidateAction::Preview(selection) => {
                    serde_json::to_value(consolidation::preview(&workspace, selection)?)?
                }
                ConsolidateAction::Apply { selection, expect } => {
                    let lock = WorkspaceLock::acquire(&workspace)?;
                    consolidation::apply(&workspace, &lock, selection, expect)?
                }
            })
        }
        Some(Command::Context(options)) => Some(pm_agent::context::lookup(&workspace, options)?),
        Some(Command::Research { action }) => {
            use pm_agent::research;
            let input = |path: &std::path::Path| -> Result<Vec<u8>> {
                use std::io::Read;
                let mut bytes = vec![];
                std::fs::File::open(path)?
                    .take(256 * 1024 + 1)
                    .read_to_end(&mut bytes)?;
                ensure!(
                    bytes.len() <= 256 * 1024,
                    msg!(cli.research_input_exceeds_kib)
                );
                Ok(bytes)
            };
            Some(match action {
                ResearchAction::Files {
                    repo,
                    snapshot,
                    prefix,
                    offset,
                } => {
                    let selection = serde_json::json!({
                        "source_id":format!("REPO-{repo}"), "snapshot_id":snapshot, "prefix":prefix, "offset":offset
                    });
                    tools::execute(&workspace, "list_source_files", &selection).await?
                }
                ResearchAction::Packet { plan } => {
                    research::packet(&workspace, &serde_json::from_slice(&input(plan)?)?)?
                }
                ResearchAction::Record { plan, finding } => {
                    let _lock = WorkspaceLock::acquire(&workspace)?;
                    research::record(
                        &workspace,
                        &serde_json::from_slice(&input(plan)?)?,
                        &serde_json::from_slice(&input(finding)?)?,
                    )?
                }
            })
        }
        Some(Command::Catalog) => {
            let (snapshot, files_read) = pm_agent::retrieval::refresh(&workspace, true)?;
            Some(snapshot.stats(&workspace, files_read)?)
        }
        Some(Command::Search(options)) => Some(pm_agent::retrieval::search(&workspace, options)?),
        _ => None,
    };
    if let Some(report) = catalog_report {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    if let Some(Command::Storage { command }) = &cli.command {
        let path = workspace.path(".pm-agent/runtime.sqlite3")?;
        let report = match command {
            StorageCommand::Inspect => pm_agent::storage::inspect(&path)?,
            StorageCommand::Migrate => {
                let _lock = WorkspaceLock::acquire(&workspace)?;
                pm_agent::storage::migrate(&path)?
            }
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let state_dir = workspace.path(".pm-agent")?;
    let config_path = cli.config.unwrap_or_else(|| state_dir.join("config.toml"));
    if let Some(Command::Doctor { stage }) = &cli.command {
        // Diagnosis must work without creating a session, spawning MCP or acquiring a writer.
        return pm_agent::doctor::run(&workspace, &config_path, stage);
    }
    let lock = WorkspaceLock::acquire(&workspace)?;
    match cli.command.unwrap_or(Command::Tui) {
        Command::Eval { .. } => {
            unreachable!("Evaluations are dispatched before opening the selected Vault")
        }
        Command::Vault { .. } => unreachable!("Vault lifecycle commands dispatch before runtime"),
        Command::Backup { .. } => unreachable!("Backup is dispatched before opening runtime state"),
        Command::Storage { .. } => {
            unreachable!("Storage is dispatched before loading configuration")
        }
        Command::Budget { session } => {
            let config = Config::read(&config_path)?;
            let saved = match session {
                Some(id) => {
                    let path = workspace.path(".pm-agent/runtime.sqlite3")?;
                    ensure!(
                        path.is_file(),
                        msg!(cli.no_saved_sessions_in_this_workspace)
                    );
                    Some(Store::open(&path)?.load::<Session>(&id)?)
                }
                None => None,
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&pm_agent::budget::Report::new(
                    &config.interactive_limits(),
                    saved.as_ref()
                ))?
            );
        }
        Command::Probe { profile, last } => {
            let config = Config::read(&config_path)?;
            if last {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&pm_agent::probe::last(
                        &workspace,
                        &config,
                        profile.as_deref()
                    )?)?
                );
            } else {
                let cancel = CancellationToken::new();
                let signal = cancel.clone();
                tokio::spawn(async move {
                    let _ = tokio::signal::ctrl_c().await;
                    signal.cancel();
                });
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                let printer = tokio::spawn(async move {
                    while let Some(Event::Notice(text)) = rx.recv().await {
                        eprintln!("{text}");
                    }
                });
                let report =
                    pm_agent::probe::run(&config, profile.as_deref(), &tx, &cancel).await?;
                drop(tx);
                printer.await?;
                let passed = report.passed();
                let path = pm_agent::probe::save(&workspace, &report)?;
                let observation = pm_agent::probe::current(&config_path, report, path);
                println!("{}", serde_json::to_string_pretty(&observation)?);
                if !passed {
                    std::process::exit(2);
                }
            }
        }
        Command::Tui => {
            ensure!(
                std::io::stdin().is_terminal(),
                msg!(cli.tui_requires_a_terminal_use_scan)
            );
            tui::run(workspace, config_path, lock).await?;
        }
        Command::Questions {
            action: QuestionAction::ExecutionScope { .. } | QuestionAction::EstimateScope { .. },
        }
        | Command::ForecastInput { .. }
        | Command::Catalog
        | Command::Context(_)
        | Command::Research { .. }
        | Command::Search(_)
        | Command::Retention { .. }
        | Command::Consolidate { .. } => {
            unreachable!("Catalog reads are dispatched before opening runtime state")
        }
        Command::Scan => {
            println!("{}", serde_json::to_string_pretty(&workspace.documents()?)?);
        }
        Command::Sessions { action: None } => {
            let s = Store::open(&state_dir.join("runtime.sqlite3"))?;
            for (id, date) in s.sessions()? {
                println!("{id}\t{date}");
            }
        }
        Command::Sessions {
            action: Some(SessionAction::Delete { id, expect }),
        } => {
            let path = workspace.path(".pm-agent/runtime.sqlite3")?;
            ensure!(
                path.try_exists()?,
                msg!(cli.no_saved_sessions_in_this_workspace)
            );
            let store = Store::open(&path)?;
            let review = session_delete::Review::open(&workspace, &store, &id)?;
            let hash = review.review_sha256()?;
            if let Some(expect) = expect {
                ensure!(
                    hash == expect,
                    msg!(cli.session_deletion_review_changed_rerun_without)
                );
                let count = review.apply(&workspace, &store, &lock)?;
                println!(
                    msg!(fmt cli.deleted_session_and_its_tool_ledger),
                    id = id,
                    count = count
                );
            } else {
                print!("{review}");
                println!(msg!(fmt cli.confirm_deletion_with_expect), hash = hash);
            }
        }
        Command::Questions {
            action: QuestionAction::ForceWithdraw { path, expect },
        } => {
            let review = force_withdrawal::Review::open(&workspace, &path)?;
            if let Some(expect) = expect {
                ensure!(
                    review.review_sha256 == expect,
                    msg!(cli.question_withdrawal_review_changed_rerun_without)
                );
                review.apply(&workspace, &lock)?;
                println!(msg!(fmt cli.force_withdrew), review.path);
                println!(
                    msg!(fmt cli.original_question_preserved_at),
                    review.backup_path
                );
            } else {
                println!("{}", serde_json::to_string_pretty(&review)?);
                println!(
                    msg!(fmt cli.confirm_force_withdrawal_with_expect),
                    review.review_sha256
                );
            }
        }
        Command::Skills => {
            let catalog = pm_agent::skills::Catalog::discover(&workspace)?;
            println!("{}", serde_json::to_string_pretty(&catalog)?);
            ensure!(
                catalog.errors.is_empty(),
                msg!(cli.some_skills_are_invalid_see_the)
            );
        }
        Command::Pm { command, mut args } => {
            use std::io::IsTerminal;
            let raw = command == "validate" && args.iter().any(|a| a == "--json");
            if raw {
                args.retain(|a| a != "--json");
            }
            let result = tools::run_pm(&workspace, &command, &args).await?;
            if command == "validate"
                && !raw
                && std::io::stdout().is_terminal()
                && let Some(body) = pm_agent::validation::human_report(&result, Some(&workspace))
            {
                println!("{body}");
            } else {
                println!("{}", serde_json::to_string_pretty(&result)?);
            }
            if result["successful"] != true {
                std::process::exit(result["exit_code"].as_i64().unwrap_or(2) as i32);
            }
        }
        Command::Doctor { .. } => unreachable!("Doctor runs before acquiring a writer"),
        Command::Chat(_) => unreachable!("Chat is dispatched with its own output mode"),
        Command::Scenario { action } => {
            use pm_agent::scenarios;
            let outcome = match action {
                ScenarioAction::Compare { specification, id } => {
                    serde_json::to_value(scenarios::compare(
                        &workspace,
                        &lock,
                        &id,
                        scenarios::Spec::read(&specification)?,
                    )?)?
                }
                ScenarioAction::Show { comparison } => {
                    serde_json::to_value(scenarios::load(&workspace, &comparison)?)?
                }
                ScenarioAction::Review {
                    comparison,
                    scenario,
                } => serde_json::to_value(scenarios::review(&workspace, &comparison, &scenario)?)?,
                ScenarioAction::Apply {
                    comparison,
                    scenario,
                    expect_review,
                } => scenarios::apply(&workspace, &lock, &comparison, &scenario, &expect_review)?,
                ScenarioAction::Recover => scenarios::recover(&workspace, &lock)?,
            };
            println!("{}", serde_json::to_string_pretty(&outcome)?);
        }
        Command::ChangeReview { action } => match action {
            ReviewAction::Compare { selection } => {
                let review = change_review::load(&workspace, &selection.into())?;
                println!("{}", serde_json::to_string_pretty(&review)?);
            }
            ReviewAction::Record {
                selection,
                review_id,
                expect,
                findings,
            } => {
                let findings = findings
                    .as_deref()
                    .map(change_review::Observations::read)
                    .transpose()?;
                let receipt = change_review::record(
                    &workspace,
                    &selection.into(),
                    &review_id,
                    &expect,
                    findings.as_ref(),
                )?;
                println!("{}", serde_json::to_string_pretty(&receipt)?);
            }
        },
        Command::Goal { action } => {
            let store = Store::open(&workspace.path(".pm-agent/runtime.sqlite3")?)?;
            let (session, json) = match action {
                GoalAction::Set {
                    session,
                    stage,
                    objective,
                    draft,
                    validate,
                    json,
                } => {
                    let mut session = match session {
                        Some(id) => store.load::<Session>(&id)?,
                        None => Session::new(&Config::read(&config_path)?, &stage)?,
                    };
                    goals::set(
                        &workspace,
                        &mut session,
                        Criteria {
                            objective,
                            drafts: draft,
                            require_validation: validate,
                        },
                    )?;
                    store.save(&session.id, &session)?;
                    (session, json)
                }
                GoalAction::Status { session, json } => (store.load::<Session>(&session)?, json),
                GoalAction::Clear { session, json } => {
                    let mut session: Session = store.load(&session)?;
                    goals::clear(&mut session)?;
                    store.save(&session.id, &session)?;
                    (session, json)
                }
            };
            let goal = session.goal.as_ref().map(|goal| goal.report(&workspace));
            let task = session.task_status(&workspace)?;
            if json {
                println!(
                    "{}",
                    serde_json::json!({"session_id": session.id,"session_status":session.status,"goal":goal,"task":task})
                );
            } else {
                println!(msg!(fmt cli.session), session.id, session.status);
                if let Some(task) = task {
                    println!("{}", task.summary());
                }
                if let Some(goal) = goal {
                    print!("\n{}", goal.markdown());
                } else {
                    println!(msg!(cli.no_saved_task_goal));
                }
            }
        }
    }
    Ok(())
}
