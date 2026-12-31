use std::path::PathBuf;

use crate::cli::Cli;
use rho_herdr::HerdrReporter;
use rho_sessions::{
    config::Config,
    session::{Session, SessionSummary, SessionTarget},
};

use rho_sessions::app::config_repository::ConfigRepository;
use rho_tui::{ApplicationServices, RuntimeModelView, SessionBootstrap, TuiBootstrap};

pub(super) struct Startup<'a> {
    pub(super) keyring_notice: rho_sessions::credential_store::StartupKeyringNotice,
    pub(super) cli: &'a Cli,
    pub(super) config: Config,
    /// The `tui` client settings, theme, and chords.
    pub(super) settings: rho_tui::TuiSettings,
    pub(super) config_repository: ConfigRepository,
    pub(super) cwd: PathBuf,
    pub(super) first_run: Option<rho_tui::SetupEntry>,
    pub(super) missing_auth_error: Option<String>,
    pub(super) pending_update_notice: Option<tokio::task::JoinHandle<Option<String>>>,
    pub(super) pending_custom_models: Option<tokio::task::JoinHandle<()>>,
    pub(super) pending_prompt_history:
        Option<rho_sessions::prompt_history::PromptHistoryLoadHandle>,
    pub(super) diagnostics: rho_sessions::diagnostics::RuntimeDiagnostics,
    pub(super) herdr: HerdrReporter,
    pub(super) agent: rho_sessions::app::agent_binding::BoundAgent,
    pub(super) reasoning_source: rho_providers::model::ReasoningRequestSource,
    /// `--add-dir` directories, granted to every session this process opens.
    pub(super) added_dirs: rho_sessions::added_dirs::AddedDirs,
}

// The daemon session an interactive launch follows.
#[path = "interactive_daemon.rs"]
mod daemon;

/// Session an interactive launch starts in, chosen from `--resume` / `--continue`.
enum StartupSession<'a> {
    Fresh,
    /// `--resume`: a new session under the list of sessions.
    List,
    /// `--resume <ID>`: local-then-global id prefix resolution.
    ById(&'a str),
    /// `rho bot chat`: the private chat of the machine's bot.
    BotChat(Option<&'a str>),
    /// `--continue`: the newest session in the current workspace.
    Latest(SessionTarget),
}

impl<'a> StartupSession<'a> {
    fn from_cli(cli: &'a Cli, cwd: &std::path::Path) -> anyhow::Result<Self> {
        if let Some(crate::cli::Command::Bot {
            id,
            command: Some(crate::cli::BotCommand::Chat),
            ..
        }) = &cli.command
        {
            return Ok(Self::BotChat(id.as_deref()));
        }
        if cli.continue_latest {
            // An empty workspace starts fresh so `rho -c` is always safe to run.
            let latest = Session::list(cwd)?
                .into_iter()
                .find(SessionSummary::has_messages);
            return Ok(latest.map_or(Self::Fresh, |summary| Self::Latest(summary.target())));
        }
        Ok(match &cli.resume {
            Some(Some(id)) => Self::ById(id),
            Some(None) => Self::List,
            None => Self::Fresh,
        })
    }
}

pub(super) fn run(
    startup: Startup<'_>,
) -> impl std::future::Future<Output = anyhow::Result<()>> + '_ {
    // Construct and box outside the caller's poll frame. Boxing inside an async
    // caller still reserves its large debug move temporary while polling input.
    Box::pin(run_inner(startup))
}

async fn run_inner(startup: Startup<'_>) -> anyhow::Result<()> {
    let Startup {
        keyring_notice,
        cli,
        config,
        settings,
        config_repository,
        cwd,
        first_run,
        missing_auth_error,
        pending_update_notice,
        pending_custom_models,
        pending_prompt_history,
        diagnostics,
        herdr,
        agent,
        reasoning_source,
        added_dirs,
    } = startup;
    // Name the workspace as the daemon does, canonicalized, so `--resume`
    // and `--continue` look in the directory the daemon saves its sessions
    // in. A short (8.3) Windows path otherwise names another workspace, and
    // `--resume` falls back to the all-workspace index, which can miss a
    // session whose turn the daemon is finishing (#1915).
    let cwd = rho_other_agents::paths::canonicalize(&cwd).unwrap_or(cwd);
    let startup_session = StartupSession::from_cli(cli, &cwd)?;
    // Before the daemon builds the session's options from the cache.
    #[cfg(debug_assertions)]
    rho_tui::seed_matrix_model_cache();
    let daemon = daemon::open(cli, &config, &agent, &startup_session, &cwd, &added_dirs).await?;
    let cwd = daemon.workspace().to_path_buf();
    let resume_launch = rho_tui::ResumeLaunchOptions {
        agent: cli.agent.clone(),
        // Only `--agent` is replayed, so only its binding is part of the baseline.
        definition: cli
            .agent
            .is_some()
            .then(|| std::sync::Arc::new(agent.definition().clone())),
        no_system_prompt: cli.no_system_prompt,
        no_tools: cli.no_tools,
        no_subagents: cli.no_subagents,
        minimal: cli.minimal,
    };
    // Background credential reads must stop writing to stderr before the TUI
    // takes ownership of the terminal.
    drop(keyring_notice);
    // Taken after this process's own upgrade and `daemon::open`, so an
    // upgrade this or any earlier rho process did (a daemon, `rho acp`)
    // shows here. An unknown home only means no note.
    let config_upgrade_note = rho_other_agents::paths::rho_dir()
        .ok()
        .and_then(|rho_dir| rho_sessions::config::take_upgrade_note(&rho_dir));
    // The TUI names no model, with empty strings, until its setup or the
    // daemon's session names one.
    let (provider, model, auth) = config
        .conversation_model
        .map_or_else(Default::default, |chosen| {
            (chosen.provider, chosen.model, chosen.auth)
        });
    let result = rho_tui::run(TuiBootstrap {
        runtime: RuntimeModelView {
            cwd,
            provider,
            model,
            model_aliases: config.model_aliases,
            reasoning: config.reasoning,
            service_tier: config
                .fast_mode
                .then_some(rho_sdk::model::ServiceTier::Priority),
            reasoning_source,
            permission_mode: config.permission_mode,
            added_dirs,
            show_reasoning_output: settings.show_reasoning_output,
            zen_mode: settings.zen_mode,
            bot: None,
            bot_details: false,
            advisor_mode: config.advisor_mode,
            show_header_hints: settings.show_header_hints,
            notifications: settings.notifications,
            auth,
            internal_agents: config.internal_agents,
            favorite_models: config.favorite_models,
            max_tool_output_lines: settings.max_tool_output_lines,
            icons: settings.icons,
            // The startup probe in `rho_tui::run` sets it.
            icon_screen: rho_tui::IconScreen::FontDependent,
            keybindings: settings.keybindings.clone(),
            config_prompt_templates: config.prompt_templates,
            prompt_template_home: rho_other_agents::paths::home_dir(),
        },
        session: SessionBootstrap {
            no_save: cli.no_save,
            session_id: daemon.saved_id().map(str::to_owned),
            open_sessions_at_start: matches!(startup_session, StartupSession::List),
            resume_launch,
            startup_prompt: cli.prompt.clone(),
            daemon,
        },
        services: ApplicationServices {
            config_repository,
            screen: if cli.minimal || settings.minimal_mode {
                rho_tui::TerminalScreen::Main
            } else {
                rho_tui::TerminalScreen::Alternate
            },
            settings,
            first_run,
            auth_unavailable: missing_auth_error,
            update_notice: None,
            config_upgrade_note,
            pending_update_notice,
            pending_custom_models,
            pending_syntax_warmup: Some(rho_tui::spawn_syntax_warmup(&[])),
            pending_prompt_history,
            diagnostics,
            herdr,
        },
    })
    .await;
    rho_tui::print_exit_report(&result?)?;
    Ok(())
}

#[cfg(test)]
#[path = "interactive_resume_tests.rs"]
mod resume_tests;
