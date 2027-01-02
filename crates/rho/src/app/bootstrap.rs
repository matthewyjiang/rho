use std::{
    io::{self, IsTerminal},
    num::NonZeroUsize,
    sync::Arc,
    time::Duration,
};

use anyhow::Context as _;
use tracing::Instrument;

use {
    crate::cli::{
        AcpArgs, Cli, Command, CredentialStoreCommand, DaemonCommand, McpCommand, OutputFormat,
        WorkflowCommand,
    },
    rho_daemon::update,
    rho_herdr::HerdrReporter,
    rho_protocol::SessionPart,
    rho_providers::model::ModelError,
    rho_sessions::credential_store::AppCredentialStore,
    rho_sessions::diagnostics::RuntimeDiagnostics,
    rho_sessions::sdk_config::SdkBootstrapOptions,
    rho_sessions::session::SessionPersistence,
    rho_tui::SetupEntry,
};

#[cfg(feature = "browser")]
use super::browser_cli;
use super::{
    automation, bot_cli, cli_config, daemon_cli, doctor_cli, forge_cli, interactive, login,
    machines_cli, mcp_cli, plugins_cli, sessions_cli, triggers_cli, update_cli, workflow_cli,
    worktrees_cli,
};
use rho_sessions::app::{
    agent_binding::{
        root_host_tools, settlement, AgentBinder, AgentInvocation, AgentRole, LaunchTools,
    },
    config_repository::ConfigRepository,
    session_runtime::LeftOut,
};
use rho_sessions::config::Releases;

/// The most threads the daemon blocks at once. Each running codemode script
/// takes one until it ends, and so does a turn that waits for the disk. Once
/// all are taken, no session goes on.
const DAEMON_BLOCKING_THREADS: usize = 4096;

/// The runtime [`run`] runs `cli` on: a thread per core, but only the calling
/// thread for the workflow planner worker. Each further thread takes about
/// 64 MiB of address space for its memory arena, so on a machine with many
/// cores they alone would exceed the worker's address-space limit.
pub fn runtime(cli: &Cli) -> io::Result<tokio::runtime::Runtime> {
    if daemon_cli::runs_daemon(cli.command.as_ref()) {
        rho_daemon_link::daemon::limit_memory_arenas();
    }
    let mut builder = if workflow_cli::planner_worker_requested(cli) {
        tokio::runtime::Builder::new_current_thread()
    } else {
        tokio::runtime::Builder::new_multi_thread()
    };
    if daemon_cli::runs_daemon(cli.command.as_ref()) {
        builder.max_blocking_threads(DAEMON_BLOCKING_THREADS);
    }
    builder.enable_all().build()
}

pub async fn run(cli: Cli) -> anyhow::Result<()> {
    // Local inventory must not upgrade config, migrate credentials or start a daemon.
    if let Some(Command::Extensions { command }) = &cli.command {
        cli_config::validate(&cli)?;
        return super::extensions_cli::run(command).await;
    }
    let daemon = daemon_cli::runs_daemon(cli.command.as_ref());
    if !daemon {
        super::cli_logging::install_from_env(&cli);
    }
    // `rho update` on Windows moves the rho it replaces aside; a later run
    // removes it once nothing runs it, and what a killed update staged.
    #[cfg(windows)]
    if let Ok(executable) = std::env::current_exe() {
        update::remove_update_leftovers(&executable);
    }
    if workflow_cli::planner_worker_requested(&cli) {
        return rho_sessions::workflow_planner::run_planner_worker().await;
    }
    // Before config or anything else: the agent that started it speaks MCP
    // on its stdio, and the relay only passes that on.
    if let Some(Command::SessionTools(args)) = &cli.command {
        use rho_other_agents::acp_runtime::agent_tools::bridge::{relay, TOKEN_ENV};
        let token =
            std::env::var(TOKEN_ENV).map_err(|_| anyhow::anyhow!("{TOKEN_ENV} is not set"))?;
        return relay(&args.endpoint, &token).await;
    }
    let run_output = match &cli.command {
        Some(Command::Run { output, .. }) => Some(*output),
        _ => None,
    };
    rho_providers::auth::set_renewal_process_kind(match &cli.command {
        _ if daemon => "daemon",
        Some(Command::Run { .. }) => "rho run",
        Some(Command::Workflow { .. }) => "workflow",
        _ => "rho",
    });
    let result = run_inner(cli)
        .instrument(tracing::info_span!("startup"))
        .await;
    let Err(error) = result else {
        return Ok(());
    };
    if error.downcast_ref::<automation::AutomationExit>().is_some()
        || error
            .downcast_ref::<automation::AutomationInterrupted>()
            .is_some()
    {
        return Err(error);
    }
    if let Some(output) = run_output {
        let exit = automation::AutomationExit::configuration(format!("{error:#}"));
        if output == OutputFormat::Jsonl {
            return Err(automation::emit_startup_failure(exit).into());
        }
        return Err(exit.into());
    }
    Err(error)
}

fn run_inner(cli: Cli) -> impl std::future::Future<Output = anyhow::Result<()>> {
    // Allocate before polling: Box::pin inside `run` alone leaves the large
    // startup construction temporary on its stack throughout the session.
    Box::pin(run_startup(cli))
}

/// Rewrites a `config.toml` rho 2.x wrote to the 3.0 files and says what
/// moved. Runs before anything loads the config, which refuses 2.x keys.
fn upgrade_2x_config(cli: &Cli) -> anyhow::Result<()> {
    let config_path = ConfigRepository::new(cli.config.clone()).configured_path()?;
    let upgraded = rho_sessions::config::upgrade_2x(
        &config_path,
        &rho_other_agents::paths::rho_dir()?,
        rho_sessions::credential_store::save_migrated_web_search_keys,
    )
    .with_context(|| format!("could not update 2.x config {}", config_path.display()))?;
    for line in upgraded.iter().flat_map(|done| done.notice(&config_path)) {
        eprintln!("{line}");
    }
    Ok(())
}

/// What `rho acp`'s flags put in every session it opens.
fn acp_launch(cli: &Cli, args: &AcpArgs) -> anyhow::Result<rho_acp::Launch> {
    let cwd = std::env::current_dir()?;
    let added_dirs = rho_sessions::added_dirs::launch_added_dirs(&cli.add_dirs, &cwd)?;
    let without = [
        (cli.no_tools, SessionPart::Tools),
        (cli.no_system_prompt, SessionPart::SystemPrompt),
        (cli.no_subagents, SessionPart::Subagents),
    ]
    .into_iter()
    .filter_map(|(left_out, part)| left_out.then_some(part))
    .collect();
    Ok(rho_acp::Launch {
        agent: cli.agent.clone(),
        added_dirs: added_dirs.as_slice().to_vec(),
        without,
        host: if args.t3code {
            rho_acp::LaunchHost::T3Code
        } else {
            rho_acp::LaunchHost::Other
        },
    })
}

/// Whether the command runs sessions or a server in this process, not in the
/// daemon.
fn writes_home_itself(cli: &Cli) -> bool {
    matches!(
        cli.command,
        Some(
            Command::Run { .. }
                | Command::Workflow {
                    command: WorkflowCommand::Run { .. } | WorkflowCommand::Resume { .. }
                }
                | Command::Daemon {
                    command: Some(DaemonCommand::Serve(_))
                }
                | Command::Mcp {
                    command: McpCommand::Serve(_)
                }
        )
    )
}

async fn run_startup(cli: Cli) -> anyhow::Result<()> {
    cli_config::validate(&cli)?;
    // Before anything opens the credential store, which keeps its path.
    let _home = writes_home_itself(&cli)
        .then(rho_other_agents::paths::rho_dir)
        .transpose()?
        .map(|home| rho_sessions::home_lock::share(&home));
    upgrade_2x_config(&cli)?;
    if let EarlyDispatch::Handled(result) = dispatch_early_command(&cli).await? {
        return result;
    }
    if let Some(Command::Acp(args)) = &cli.command {
        // `rho acp` is a client of the rho daemon, which runs its sessions.
        return rho_acp::run(acp_launch(&cli, args)?).await;
    }

    let keyring_notice = rho_sessions::credential_store::StartupKeyringNotice::begin(
        /*interactive*/ cli.opens_terminal(),
    );
    let Some(PreparedStartup {
        cli,
        config,
        config_repository,
        first_run,
        discovered_provider,
        cwd,
        automation_prompt,
        output_file,
        output,
        max_steps,
        timeout,
        bound_agent,
        bound_reasoning_source,
        provider_refresh,
        added_dirs,
    }) = prepare_startup(cli).await?
    else {
        return Ok(());
    };

    validate_terminal_mode(&cli)?;
    let settlement::SettledConfig {
        config,
        diagnostics,
    } = settlement::settle_bound_config(
        rho_daemon::usage::ledger(cfg!(test)),
        config,
        &bound_agent,
        Arc::new(rho_sessions::credential_store::AppCredentialStore),
        &provider_refresh,
        bound_reasoning_source,
    )
    .await?;
    let herdr = HerdrReporter::from_env();
    let headless_herdr = || herdr.clone().with_source(rho_herdr::HerdrSource::Headless);
    if let Some(prompt) = automation_prompt {
        return run_automation_startup(AutomationStartup {
            prompt,
            config: &config,
            config_repository: &config_repository,
            cwd,
            cli: &cli,
            bound_agent,
            diagnostics,
            output_file,
            output,
            max_steps,
            timeout,
            herdr: headless_herdr(),
            added_dirs,
        })
        .await;
    }
    run_interactive_startup(InteractiveStartup {
        keyring_notice,
        cli: &cli,
        config,
        config_repository,
        first_run,
        discovered_provider,
        cwd,
        bound_agent,
        bound_reasoning_source,
        diagnostics,
        herdr,
        added_dirs,
    })
    .await
}

enum EarlyDispatch {
    Handled(anyhow::Result<()>),
    Continue,
}

async fn dispatch_early_command(cli: &Cli) -> anyhow::Result<EarlyDispatch> {
    if let Some(Command::ModelPrompt { command }) = &cli.command {
        return Ok(EarlyDispatch::Handled(
            super::model_prompt_cli::run(command, cli).await,
        ));
    }
    if let Some(Command::Uninstall { purge, dry_run }) = &cli.command {
        return Ok(EarlyDispatch::Handled(
            super::uninstall::run(*purge, *dry_run).await,
        ));
    }
    if let Some(Command::Workflow { command }) = &cli.command {
        return Ok(EarlyDispatch::Handled(
            workflow_cli::run(command, cli).await,
        ));
    }
    if let Some(Command::CredentialStore { command }) = &cli.command {
        return Ok(EarlyDispatch::Handled(run_credential_store_command(
            command,
            cli.config.clone(),
        )));
    }
    if let Some(Command::Sessions { command }) = &cli.command {
        return Ok(EarlyDispatch::Handled(sessions_cli::run(command).await));
    }
    if let Some(Command::Mcp { command }) = &cli.command {
        return Ok(EarlyDispatch::Handled(mcp_cli::run(command, cli).await));
    }
    if let Some(Command::Plugins { command }) = &cli.command {
        return Ok(EarlyDispatch::Handled(plugins_cli::run(command, cli)));
    }
    if let Some(Command::Daemon { command }) = &cli.command {
        return Ok(EarlyDispatch::Handled(
            daemon_cli::run(command.clone(), cli).await,
        ));
    }
    #[cfg(feature = "browser")]
    if let Some(Command::Browser { command }) = &cli.command {
        return Ok(EarlyDispatch::Handled(browser_cli::run(command, cli).await));
    }
    if let Some(Command::Machines { command, json }) = &cli.command {
        return Ok(EarlyDispatch::Handled(
            machines_cli::run(command.clone(), *json).await,
        ));
    }
    // The chat opens a terminal further on.
    if let Some(Command::Bot(args)) = &cli.command {
        anyhow::ensure!(
            args.name.is_none() || args.command.is_none(),
            "Use `rho bot open NAME` to open a bot's chat."
        );
        if args.json
            && (args.name.is_some()
                || !matches!(args.command, None | Some(crate::cli::BotCommand::List)))
        {
            anyhow::bail!("Use --json with `rho bot` or `rho bot list`.");
        }
        if !args.opens_chat() || !crate::cli::bot_terminal() {
            return Ok(EarlyDispatch::Handled(bot_cli::run(args).await));
        }
    }
    if let Some(Command::Triggers { command, json }) = &cli.command {
        return Ok(EarlyDispatch::Handled(
            triggers_cli::run(command.clone(), *json).await,
        ));
    }
    if let Some(Command::Worktrees { command }) = &cli.command {
        return Ok(EarlyDispatch::Handled(worktrees_cli::run(command).await));
    }
    if let Some(Command::Forge { command }) = &cli.command {
        return Ok(EarlyDispatch::Handled(forge_cli::run(command).await));
    }
    if let Some(Command::Doctor { json }) = &cli.command {
        return Ok(EarlyDispatch::Handled(doctor_cli::run(*json, cli).await));
    }
    #[cfg(debug_assertions)]
    if let Some(Command::AcpFixtureAgent(args)) = &cli.command {
        return Ok(EarlyDispatch::Handled(
            super::acp_fixture_agent::run(args).await,
        ));
    }
    if let Some(Command::Attach { id, output, input }) = &cli.command {
        return Ok(EarlyDispatch::Handled(
            super::attach::run(id, *output, *input).await,
        ));
    }
    if let Some(Command::Run {
        detach: true,
        prompt,
        stdin,
        timeout,
        ..
    }) = &cli.command
    {
        return Ok(EarlyDispatch::Handled(
            super::detach::run(cli, prompt.clone(), *stdin, *timeout).await,
        ));
    }
    if let Some(Command::Update {
        check,
        json,
        beta,
        stable,
    }) = &cli.command
    {
        let switch = match (*beta, *stable) {
            (true, _) => Some(Releases::Beta),
            (false, true) => Some(Releases::Stable),
            (false, false) => None,
        };
        let version = env!("CARGO_PKG_VERSION");
        let result = if *check {
            let format = if *json {
                update_cli::CheckFormat::Json
            } else {
                update_cli::CheckFormat::Text
            };
            update_cli::run_check(version, switch, format).await
        } else {
            update_cli::run_update(version, switch).await?;
            for note in super::separate_servers::service_notes() {
                eprintln!("warning: {note}");
            }
            Ok(())
        };
        return Ok(EarlyDispatch::Handled(result));
    }
    if let Some(command) = login::command(&cli.command) {
        // agy, the Devin CLI and kiro-cli own their sign-ins; Rho config and the
        // credential store are not involved.
        let antigravity = |provider: &str| {
            provider
                .eq_ignore_ascii_case(rho_other_agents::antigravity_runtime::ANTIGRAVITY_LABEL_NAME)
        };
        let kiro = |provider: &str| {
            provider
                .eq_ignore_ascii_case(rho_other_agents::agent_runtime::AgentRuntime::Kiro.as_str())
        };
        let devin = |provider: &str| {
            provider
                .eq_ignore_ascii_case(rho_other_agents::agent_runtime::AgentRuntime::Devin.as_str())
        };
        match command {
            login::LoginCommand::Cli {
                provider,
                device_auth: true,
            } if antigravity(provider) => anyhow::bail!(
                "antigravity login has no device flow; paste the code agy asks for instead"
            ),
            login::LoginCommand::Cli {
                provider,
                device_auth: false,
            }
            | login::LoginCommand::AcpTerminal { auth: provider }
                if antigravity(provider) =>
            {
                return Ok(EarlyDispatch::Handled(
                    rho_other_agents::antigravity_runtime::auth::login().await,
                ));
            }
            login::LoginCommand::Cli {
                provider,
                device_auth: true,
            } if kiro(provider) => anyhow::bail!(
                "kiro login has no device flow in rho; `kiro-cli login` chooses how it signs in"
            ),
            login::LoginCommand::Cli {
                provider,
                device_auth: false,
            }
            | login::LoginCommand::AcpTerminal { auth: provider }
                if kiro(provider) =>
            {
                return Ok(EarlyDispatch::Handled(
                    rho_other_agents::kiro_runtime::auth::login().await,
                ));
            }
            login::LoginCommand::Cli { provider, .. }
            | login::LoginCommand::AcpTerminal { auth: provider }
                if devin(provider) =>
            {
                use rho_other_agents::devin_runtime::executable::LoginFlow;
                // A device code is how `rho login` signs in without a
                // browser here; the Devin CLI's way is a pasted token.
                let flow = if matches!(
                    command,
                    login::LoginCommand::Cli {
                        device_auth: true,
                        ..
                    }
                ) {
                    LoginFlow::PastedToken
                } else {
                    LoginFlow::where_browser_is(
                        rho_providers::auth::browser::BrowserAvailability::from_process(),
                    )
                };
                return Ok(EarlyDispatch::Handled(
                    rho_other_agents::devin_runtime::auth::login(flow).await,
                ));
            }
            login::LoginCommand::Cli { .. } | login::LoginCommand::AcpTerminal { .. } => {}
        }
        // Custom providers must be registered for `login` to find them. A
        // daemon login saves under the daemon's config, and asks the daemon
        // which credential store to use (#1662).
        let config_repository = ConfigRepository::new(cli.config.clone());
        let config = config_repository.load()?;
        config.providers.activate()?;
        let signed_in = login::run(command, &config_repository, &config).await;
        return Ok(EarlyDispatch::Handled(signed_in));
    }
    Ok(EarlyDispatch::Continue)
}

struct PreparedStartup {
    cli: Cli,
    /// The config to settle (see [`settlement::settle_bound_config`]): the
    /// bound agent's own when it runs on rho, else the launch config with
    /// CLI overrides.
    config: rho_sessions::config::Config,
    config_repository: ConfigRepository,
    first_run: Option<SetupEntry>,
    discovered_provider: Option<&'static str>,
    cwd: std::path::PathBuf,
    automation_prompt: Option<String>,
    output_file: Option<std::path::PathBuf>,
    output: OutputFormat,
    max_steps: Option<NonZeroUsize>,
    timeout: Option<Duration>,
    bound_agent: rho_sessions::app::agent_binding::BoundAgent,
    bound_reasoning_source: rho_providers::model::ReasoningRequestSource,
    provider_refresh: settlement::ProviderRefreshStatus,
    added_dirs: rho_sessions::added_dirs::AddedDirs,
}

async fn prepare_startup(mut cli: Cli) -> anyhow::Result<Option<PreparedStartup>> {
    let config_path = cli.config.clone();
    let config_repository = ConfigRepository::new(config_path.clone());
    let mut config = config_repository.load()?;
    // Register every [providers.custom.*] name before refresh, pickers, and /model.
    config.providers.activate()?;
    let absolute_config = config_repository.absolute_path()?;
    rho_sessions::credential_store::initialize_from_config(&mut config, &absolute_config)?;
    let cwd = std::env::current_dir()?;
    let added_dirs = rho_sessions::added_dirs::launch_added_dirs(&cli.add_dirs, &cwd)?;
    let automation_prompt = automation::prompt_for_command(&cli.command)?;
    let (output_file, output, max_steps, timeout, worktree) = match &cli.command {
        Some(Command::Run {
            output_file,
            output,
            max_steps,
            timeout,
            worktree,
            ..
        }) => (
            output_file.clone(),
            *output,
            *max_steps,
            *timeout,
            *worktree,
        ),
        _ => (None, OutputFormat::Text, None, None, false),
    };
    // A run in a worktree works there as one started there would, its MCP
    // servers included, so the process moves into it. The paths the person
    // typed still resolve against the directory they typed them in.
    let (cwd, output_file, config_repository) = if worktree {
        let workspace = rho_other_agents::paths::canonicalize(&cwd)?;
        let output_file = output_file.map(|path| workspace.join(path));
        let config_repository = match &config_path {
            Some(path) if path.is_relative() => ConfigRepository::new(Some(absolute_config)),
            Some(_) | None => config_repository,
        };
        let root = rho_sessions::worktree::root(&rho_other_agents::paths::rho_dir()?);
        let start = rho_sessions::worktree::Start::of(config.worktree_from_remote);
        let added = {
            // The person asks for it themselves.
            let allowed = rho_sessions::worktree::Allowed::All;
            rho_sessions::worktree::add(&root, &workspace, start, allowed).await?
        };
        eprintln!(
            "rho: {}",
            rho_sessions::worktree::hint(&added.worktree, rho_sessions::worktree::Removal::Unowned)
        );
        eprintln!("rho: the worktree starts from {}", added.started);
        std::env::set_current_dir(&added.cwd)?;
        (added.cwd, output_file, config_repository)
    } else {
        (cwd, output_file, config_repository)
    };
    let catalog = rho_sessions::agent::AgentCatalog::discover(
        &cwd,
        rho_sessions::workspace::ProjectTrusts::of_this_process(),
    )?;
    let selected_agent = cli
        .agent
        .as_deref()
        .unwrap_or(rho_sessions::agent::DEFAULT_AGENT_ID);
    let definition = Arc::new(catalog.find(selected_agent)?.definition.clone());

    // Only automation and interactive sessions reach here; every other
    // command dispatches early, and `rho acp` runs in the daemon.
    let role = if automation_prompt.is_some() {
        AgentRole::AutomationRoot
    } else {
        AgentRole::InteractiveRoot
    };

    let store = AppCredentialStore;
    // Interactive sessions refresh custom-provider models after the first frame
    // so a slow host cannot hold up paint. Automation and ACP get one shot to
    // pick a model, so they wait for the session's own host; the rest refresh
    // in the background.
    if matches!(role, AgentRole::AutomationRoot) {
        // The background refresh runs detached.
        let _ =
            cli_config::refresh_custom_provider_models_for_session(&cli, &config, Arc::new(store))
                .await?;
    }
    let provider_refresh = cli_config::refresh_model_cache(&cli, &config, &store).await?;
    let permission_mode_before_override = config.permission_mode;
    let (config_changed, discovered_provider) =
        match cli_config::apply_overrides(&mut config, &cli, &store) {
            Err(error)
                if error.is::<cli_config::ModelChoices>()
                    && cli.opens_terminal()
                    && cli.prompt.is_none()
                    && rho_sessions::stdio::stdin_is_foreground_terminal()
                    && io::stdout().is_terminal() =>
            {
                let choices = error.downcast::<cli_config::ModelChoices>()?;
                let rows = choices
                    .models
                    .iter()
                    .map(|model| rho_tui::ConfigChoice {
                        label: model.clone(),
                        ..Default::default()
                    })
                    .collect();
                let title = format!("Choose a model from {}", choices.provider.display_name);
                let Some(index) = rho_tui::pick_config(&title, rows, /*selected*/ 0).await? else {
                    return Ok(None);
                };
                cli.model = Some(choices.models[index].clone());
                let discovered = match &provider_refresh {
                    settlement::ProviderRefreshStatus::Attempted { provider } => {
                        (provider == choices.provider.name).then_some(choices.provider.name)
                    }
                    settlement::ProviderRefreshStatus::NotAttempted => None,
                };
                (
                    cli_config::apply_overrides(&mut config, &cli, &store)?,
                    discovered,
                )
            }
            result => (result?, None),
        };
    settlement::prepare_model_metadata(&config, Arc::new(store), &provider_refresh).await;
    // Full models.dev snapshot fills in the background for subagent and status
    // labels. Interactive sessions stay cache-only on the first frame, then
    // rewrite the startup prompt once if hydrate lands before the first request.
    tokio::spawn(rho_providers::model::models_dev::ensure_models_dev_catalog());
    settlement::normalize_reasoning(
        &mut config,
        if cli.reasoning.is_some() {
            rho_providers::model::ReasoningRequestSource::Explicit
        } else {
            rho_providers::model::ReasoningRequestSource::PersistedOrDefault
        },
    )?;
    // CLI overrides are session-only unless the user passes --save and an
    // override actually changed the selection. Auto-saving rewrote the whole
    // file and dropped comments. Bare --save, no-op identical overrides, and
    // reasoning auto-normalization alone must not rewrite config.
    if cli.save && config_changed {
        let session_permission_mode = config.permission_mode;
        config.permission_mode = permission_mode_before_override;
        config_repository.save(&config)?;
        config.permission_mode = session_permission_mode;
    }
    let bound_agent = AgentBinder::bind(
        definition,
        AgentInvocation {
            role,
            available_tools: root_host_tools(
                &config,
                LaunchTools::from_flags(cli.no_tools, cli.no_subagents),
            ),
        },
        &config,
    )?;
    // An explicit --reasoning stays explicit unless the agent pins its own.
    let bound_reasoning = bound_agent
        .rho_config()
        .map_or(config.reasoning, |bound| bound.reasoning);
    let bound_reasoning_source = if cli.reasoning.is_some() && bound_reasoning == config.reasoning {
        rho_providers::model::ReasoningRequestSource::Explicit
    } else {
        rho_providers::model::ReasoningRequestSource::PersistedOrDefault
    };
    let first_run = if role == AgentRole::InteractiveRoot {
        detect_first_run(&bound_agent)
    } else {
        None
    };
    // The bound agent's own config, which may pin a model and reasoning,
    // replaces the launch config; an agent on another runtime keeps it.
    let config = bound_agent.rho_config().cloned().unwrap_or(config);

    Ok(Some(PreparedStartup {
        cli,
        config,
        config_repository,
        first_run,
        discovered_provider,
        cwd,
        automation_prompt,
        output_file,
        output,
        max_steps,
        timeout,
        bound_agent,
        bound_reasoning_source,
        provider_refresh,
        added_dirs,
    }))
}

struct AutomationStartup<'a> {
    prompt: String,
    config: &'a rho_sessions::config::Config,
    config_repository: &'a ConfigRepository,
    cwd: std::path::PathBuf,
    cli: &'a Cli,
    bound_agent: rho_sessions::app::agent_binding::BoundAgent,
    diagnostics: RuntimeDiagnostics,
    output_file: Option<std::path::PathBuf>,
    output: OutputFormat,
    max_steps: Option<NonZeroUsize>,
    timeout: Option<Duration>,
    herdr: HerdrReporter,
    added_dirs: rho_sessions::added_dirs::AddedDirs,
}

async fn run_automation_startup(startup: AutomationStartup<'_>) -> anyhow::Result<()> {
    // Its subagents run in this process, as many as the config allows.
    rho_daemon_link::daemon::raise_open_file_limit();
    let persistence = match &startup.cli.command {
        Some(Command::Run { no_save: true, .. }) => SessionPersistence::Ephemeral,
        _ => SessionPersistence::Saved,
    };
    automation::run(
        startup.prompt,
        automation::Startup {
            config: startup.config,
            config_path: startup.config_repository.absolute_path()?,
            cwd: startup.cwd,
            left_out: launch_left_out(startup.cli),
            agent: startup.bound_agent,
            output_file: startup.output_file,
            output: startup.output,
            max_steps: startup.max_steps,
            timeout: startup.timeout,
            persistence,
            diagnostics: startup.diagnostics,
            herdr: startup.herdr,
            added_dirs: startup.added_dirs,
        },
    )
    .await
}

struct InteractiveStartup<'a> {
    keyring_notice: rho_sessions::credential_store::StartupKeyringNotice,
    cli: &'a Cli,
    config: rho_sessions::config::Config,
    config_repository: ConfigRepository,
    first_run: Option<SetupEntry>,
    discovered_provider: Option<&'static str>,
    cwd: std::path::PathBuf,
    bound_agent: rho_sessions::app::agent_binding::BoundAgent,
    bound_reasoning_source: rho_providers::model::ReasoningRequestSource,
    diagnostics: RuntimeDiagnostics,
    herdr: HerdrReporter,
    added_dirs: rho_sessions::added_dirs::AddedDirs,
}

async fn run_interactive_startup(startup: InteractiveStartup<'_>) -> anyhow::Result<()> {
    let settings = rho_tui::TuiSettings::load(&rho_other_agents::paths::rho_dir()?)?;
    let pending_update_notice = settings
        .check_for_updates
        .then(|| tokio::spawn(update::update_notice(env!("CARGO_PKG_VERSION"))));
    let mut background_hosts = startup.config.providers.clone();
    // Skip only a duplicate fetch. On cache hits the normal background
    // refresh can still pick up an address change under the same name.
    if let Some(provider) = startup.discovered_provider {
        background_hosts.take_discovery_host(provider);
    }
    let pending_custom_models = cli_config::spawn_custom_provider_models_refresh(
        background_hosts,
        Arc::new(AppCredentialStore),
    );
    let prompt_history_limit = settings.prompt_history_limit;
    let pending_prompt_history = (prompt_history_limit > 0 && !startup.cli.no_save).then(|| {
        tokio::spawn(
            async move {
                tokio::task::spawn_blocking(move || {
                    match rho_sessions::prompt_history::PromptHistoryStore::at_default_path() {
                        Ok(store) => match store.load_tail(prompt_history_limit) {
                            Ok(tail) => Some((store, tail)),
                            Err(error) => {
                                tracing::warn!(%error, "failed to load prompt history");
                                None
                            }
                        },
                        Err(error) => {
                            tracing::warn!(%error, "failed to open prompt history");
                            None
                        }
                    }
                })
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "prompt history task failed");
                    None
                })
            }
            .instrument(tracing::info_span!("startup.prompt_history")),
        )
    });

    // No thread overlay here: `prepare_startup` already installed these hosts
    // process-wide. An overlay would additionally hide later `/login` additions
    // from every spawned task, since thread-locals do not follow `tokio::spawn`.
    // With no model set up there is no provider to try; setup opens.
    let missing_auth_error = match &startup.config.conversation_model {
        Some(chosen) => interactive_auth_unavailable(&startup.config, chosen, &startup.cwd)?,
        None => None,
    };
    interactive::run(interactive::Startup {
        keyring_notice: startup.keyring_notice,
        cli: startup.cli,
        config: startup.config,
        settings,
        config_repository: startup.config_repository,
        cwd: startup.cwd,
        first_run: startup.first_run,
        missing_auth_error,
        pending_update_notice,
        pending_custom_models,
        pending_prompt_history,
        diagnostics: startup.diagnostics,
        herdr: startup.herdr,
        agent: startup.bound_agent,
        reasoning_source: startup.bound_reasoning_source,
        added_dirs: startup.added_dirs,
    })
    .await
}

/// Why the conversation model's provider cannot be built yet, as when it
/// has no credentials, which the TUI shows while it still starts; any
/// other failure stops startup.
fn interactive_auth_unavailable(
    config: &rho_sessions::config::Config,
    chosen: &rho_sessions::config::ConversationModel,
    cwd: &std::path::Path,
) -> anyhow::Result<Option<String>> {
    let sdk_options = SdkBootstrapOptions::from_config(config, cwd)?;
    let credentials = rho_providers::auth::provider_credentials::ApplicationCredentialSource::new(
        Arc::new(AppCredentialStore),
    );
    let provider_result = config
        .providers
        .require_endpoint_login(&chosen.provider)
        .and_then(|()| {
            rho_providers::providers::build_sdk_provider_with_source(
                sdk_options.provider,
                &credentials,
            )
        });
    match provider_result {
        Ok(_) => Ok(None),
        Err(error) if is_interactive_startup_unavailable_error(&error) => {
            Ok(Some(error.to_string()))
        }
        Err(error) => Err(error.into()),
    }
}

fn run_credential_store_command(
    command: &CredentialStoreCommand,
    config_path: Option<std::path::PathBuf>,
) -> anyhow::Result<()> {
    match command {
        CredentialStoreCommand::Probe { backend } => {
            let result = rho_sessions::credential_store::probe(*backend);
            if result.available {
                println!("available: {}", result.detail);
                Ok(())
            } else {
                anyhow::bail!(result.detail)
            }
        }
        CredentialStoreCommand::Status => {
            // Saved config policy only (ignore RHO_CREDENTIAL_STORE).
            match rho_sessions::credential_store::saved_policy_backend(config_path.as_deref())? {
                None => println!("unset"),
                Some(backend) => println!("{}", backend.as_str()),
            }
            Ok(())
        }
        CredentialStoreCommand::Set { backend } => {
            let path = rho_sessions::credential_store::set_backend(*backend, config_path)?;
            println!(
                "credential store set to {} in {}",
                backend.as_str(),
                path.display()
            );
            Ok(())
        }
    }
}

/// The parts a `rho run` launch leaves out of its session.
fn launch_left_out(cli: &Cli) -> LeftOut {
    LeftOut {
        system_prompt: cli.no_system_prompt,
        tools: cli.no_tools,
        subagents: cli.no_subagents,
    }
}

/// Opens the first-run setup screen so the flow can be reviewed without
/// deleting a working config. See [`parse_first_run_override`] for the values.
const FIRST_RUN_OVERRIDE_VAR: &str = "RHO_FIRST_RUN";

/// Which step the override asks for, or `None` when it does not ask at all.
///
/// `signin` and `model` name a step, because a configured machine already has
/// models and would otherwise always land on the model step, leaving the
/// provider menu unreachable. Any other non-empty value that is not `0` means
/// "open setup", letting the step be chosen the way a real first launch does.
fn parse_first_run_override(value: &str) -> Option<SetupEntry> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "0" | "false" | "no" => None,
        "signin" | "sign-in" | "login" => Some(SetupEntry::SignIn),
        "model" | "models" => Some(SetupEntry::ChooseModel),
        _ => Some(SetupEntry::Auto),
    }
}

/// The setup entry for this launch: the override when it is set, otherwise
/// [`SetupEntry::NoLaunchModel`] when `bound` runs on Rho with no model, as
/// on a machine where nobody chose a conversation model. An agent on another
/// runtime runs its own model.
fn detect_first_run(bound: &rho_sessions::app::agent_binding::BoundAgent) -> Option<SetupEntry> {
    if let Ok(value) = std::env::var(FIRST_RUN_OVERRIDE_VAR) {
        if let Some(entry) = parse_first_run_override(&value) {
            return Some(entry);
        }
    }
    bound
        .rho_config()
        .is_some_and(|config| config.conversation_model.is_none())
        .then_some(SetupEntry::NoLaunchModel)
}

fn validate_terminal_mode(cli: &Cli) -> anyhow::Result<()> {
    if cli.opens_terminal()
        && (!rho_sessions::stdio::stdin_is_terminal() || !io::stdout().is_terminal())
    {
        anyhow::bail!(
            "rho's default mode is the interactive TUI; use `rho run` for non-interactive automation"
        );
    }
    Ok(())
}

fn is_interactive_startup_unavailable_error(error: &ModelError) -> bool {
    matches!(
        error,
        ModelError::MissingCredentials(_)
            | ModelError::Credentials(_)
            | ModelError::CredentialCommand(_)
            | ModelError::UnsupportedProvider(_)
    )
}

#[cfg(test)]
#[path = "bootstrap_tests.rs"]
mod tests;
