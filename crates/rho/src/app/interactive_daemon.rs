//! Opens the daemon session an interactive launch follows (#1667), from the
//! launch's CLI flags. A new session opens with its first prompt, so until
//! then the TUI shows the options this launch's config and agent give it.
//!
//! The daemon reads config for the session's workspace itself, so the
//! flags that override this process's settings (`--provider`, `--model`,
//! `--auth`, `--reasoning`, `--permission-mode`) are sent as changes to the
//! session once it is open, and one the daemon refuses fails the launch.
//! `--config` names a file the daemon does not read, so it is refused rather
//! than ignored. `--no-tools`, `--no-system-prompt`, `--no-subagents`, and
//! `--no-save` leave the same parts out of the daemon session.

use std::path::Path;

use crate::cli::Cli;
use rho_sessions::{added_dirs::AddedDirs, config::Config};

use super::StartupSession;
use rho_sessions::app::agent_binding::BoundAgent;

/// Resumes the session `startup` names in the daemon, which starts when
/// none runs, and attaches to it, or connects for a new one its first
/// prompt opens. `config` is this launch's, with the
/// CLI's overrides applied, and `bound` the agent it bound: `--agent`'s, or
/// the default.
pub(super) async fn open(
    cli: &Cli,
    config: &Config,
    bound: &BoundAgent,
    startup: &StartupSession<'_>,
    cwd: &Path,
    added_dirs: &AddedDirs,
    screen: rho_tui::TerminalScreen,
) -> anyhow::Result<rho_tui::DaemonSession> {
    use rho_protocol::{
        ChildThreads, IdleWake, ModelRef, SessionChange, SessionPart, SessionSetup, SignIn,
    };

    use rho_sessions::{
        app::{session_options::reasoning_to_wire, LaunchFlag, SettingOrigins},
        session::Session,
    };
    use rho_tui::LaunchChange;

    let Cli {
        provider,
        model,
        config: config_path,
        auth,
        no_system_prompt,
        no_tools,
        no_subagents,
        agent,
        reasoning,
        permission_mode,
        add_dirs: _,
        // Startup already wrote the overrides to the config the daemon reads.
        save: _,
        no_save,
        resume: _,
        continue_latest: _,
        // The TUI submits it from the composer, which sends it to the
        // session like any prompt.
        prompt: _,
        // Where the TUI draws; the session never sees it.
        minimal: _,
        // `None`, or `rho bot chat`, whose session `startup` names.
        command: _,
    } = cli;
    if config_path.is_some() {
        // The daemon's sessions share the config in its Rho home.
        anyhow::bail!(
            "--config is not supported in a daemon session: the daemon reads the config in its Rho home; set RHO_HOME to run on another"
        );
    }

    // A model first, since it decides which reasoning levels it may take.
    let mut changes = Vec::new();
    // Startup refuses model flags that set up no model.
    if let Some(chosen) = &config.conversation_model {
        let launch_model = || ModelRef {
            provider: chosen.provider.clone(),
            model: chosen.model.clone(),
        };
        match (provider.is_some() || model.is_some(), auth) {
            (true, _) => changes.push(LaunchChange::Change(SessionChange::Model {
                model: launch_model(),
                auth: auth.is_some().then(|| chosen.auth.clone()),
                setup: true,
            })),
            // The flag may name another provider's profile, which the
            // launch's config then holds.
            (false, Some(_)) => changes.push(LaunchChange::Auth {
                auth: chosen.auth.clone(),
                on: launch_model(),
            }),
            (false, None) => {}
        }
    }
    if reasoning.is_some() {
        changes.push(LaunchChange::Change(SessionChange::Reasoning {
            level: reasoning_to_wire(config.reasoning),
        }));
    }
    if permission_mode.is_some() {
        changes.push(LaunchChange::Change(SessionChange::PermissionMode {
            mode: config.permission_mode.into(),
        }));
    }

    let without = [
        (SessionPart::Tools, *no_tools),
        (SessionPart::SystemPrompt, *no_system_prompt),
        (SessionPart::Subagents, *no_subagents),
        (SessionPart::Saving, *no_save),
    ]
    .into_iter()
    .filter_map(|(part, left_out)| left_out.then_some(part))
    .collect();
    // Startup read it a moment ago; it loads unless edited since.
    let config_file = std::sync::Arc::new(rho_sessions::app::read_config_file()?);
    let launch = rho_tui::DaemonLaunch {
        screen,
        cwd: cwd.to_path_buf(),
        agent: agent.clone(),
        setup: SessionSetup {
            additional_directories: added_dirs.as_slice().to_vec(),
            mcp_servers: Vec::new(),
            without,
            child_threads: ChildThreads::Daemon,
            // The TUI follows the session, so it shows the turn the daemon
            // starts when a workflow or background process finishes.
            idle_wake: IdleWake::Turn,
            // A session without a login opens signed out, and the TUI
            // offers /login.
            sign_in: SignIn::Later,
            // The TUI draws A2UI surfaces, so its sessions have the `ui`
            // tool. It attaches with this setup too, which counts it among
            // the clients a waiting `ui` call can be answered in.
            surfaces: rho_protocol::Surfaces::Drawn,
            // It masks a secret ask for the session's commands, so its agent
            // may ask for one. It shows no MCP server's secret ask, which
            // `request_secret` replaced.
            secret_asks: rho_protocol::SecretAsks::Unsupported,
            session_secret_asks: rho_protocol::SecretAsks::Shown,
            system_prompt: None,
            model: None,
        },
        config: std::sync::Arc::new(config.clone()),
        definition: std::sync::Arc::new(bound.definition().clone()),
        flags: SettingOrigins::of_launch_flags(
            [
                match (provider.is_some() || model.is_some(), auth.is_some()) {
                    (true, _) => Some(LaunchFlag::Model),
                    (false, true) => Some(LaunchFlag::Auth),
                    (false, false) => None,
                },
                reasoning.is_some().then_some(LaunchFlag::Reasoning),
                permission_mode
                    .is_some()
                    .then_some(LaunchFlag::PermissionMode),
            ]
            .into_iter()
            .flatten(),
            std::sync::Arc::clone(&config_file),
        )
        .naming_auth(auth_flags_named(config, &config_file, auth.is_some())),
        config_file,
        capabilities: bound.rho_capabilities().cloned().map(std::sync::Arc::new),
    };

    // The list of sessions opens over a new session, which opens only if
    // prompted, and switches to its choice, which runs as it was saved: a flag for
    // the session has nothing to apply to yet.
    if matches!(startup, StartupSession::List) && !changes.is_empty() {
        anyhow::bail!(
            "--provider, --model, --auth, --reasoning, and --permission-mode need a session id with --resume"
        );
    }
    // A session the daemon still has loaded keeps the setup it opened
    // with, so it would go on saving while this TUI treated it as unsaved,
    // and cancel its turn on quit.
    if *no_save && matches!(startup, StartupSession::ById(_) | StartupSession::Latest(_)) {
        anyhow::bail!(
            "--no-save cannot be combined with --resume or --continue: a resumed session keeps saving"
        );
    }
    let id = match startup {
        // The flags are this launch's config, which the draft is built
        // from; chosen, the first prompt opens the session with them over
        // the config the daemon reads then, and `/new` carries them on.
        StartupSession::Fresh | StartupSession::List => {
            let mut options = new_options(&launch).await;
            options.set_launch_flags(launch.flags.clone());
            return rho_tui::DaemonSession::draft(launch, options).await;
        }
        // Resolve the id, but never take the writer lease from the daemon
        // that may still be running this session's turn.
        StartupSession::ById(prefix) => {
            resumed(Session::resolve_target(cwd, prefix)?, agent, bound)?
        }
        StartupSession::BotChat(id) => super::super::bot_cli::open_chat(*id).await?,
        StartupSession::Latest(target) => resumed(target.clone(), agent, bound)?,
    };
    rho_tui::DaemonSession::open(launch, id, rho_tui::InitialSettings::Required(changes)).await
}

/// The options a new session of `launch` starts with, as its config and
/// its agent give them: the commands it lists before its MCP servers
/// connect, as the daemon's would.
async fn new_options(
    launch: &rho_tui::DaemonLaunch,
) -> rho_sessions::app::session_options::DraftOptions {
    use rho_sessions::app::session_options::{available_auths, DraftOptions};

    // A session that lists none still opens, and its daemon lists them.
    let commands = launch.drafted_commands().await.unwrap_or_else(|error| {
        tracing::warn!(%error, "could not list a new session's commands");
        Vec::new()
    });
    DraftOptions::new(
        (*launch.config).clone(),
        available_auths(std::sync::Arc::new(
            rho_sessions::credential_store::AppCredentialStore,
        ))
        .await,
        commands,
        launch.setup.additional_directories.clone(),
    )
}

/// Resuming `session`. It runs as the agent it was saved as, so `--agent`
/// may only name that one.
fn resumed(
    session: rho_sessions::session::SessionTarget,
    agent: &Option<String>,
    bound: &BoundAgent,
) -> anyhow::Result<rho_protocol::SessionId> {
    if agent.is_some() {
        rho_sessions::session::Session::validate_launch_agent_of(&session, bound.definition())?;
    }
    Ok(rho_protocol::SessionId::new(session.id))
}

/// The auth the launch's flags named, which `config` settled on: by `--auth`,
/// or by a retired provider name such as `xai-oauth`, which chooses one that
/// `file`, `config.toml`, does not.
fn auth_flags_named(config: &Config, file: &Config, auth_flag: bool) -> Option<String> {
    let chosen = config.conversation_model.as_ref()?;
    let named = config.named_auth(&chosen.provider)?;
    (auth_flag || file.named_auth(&chosen.provider) != Some(named)).then(|| named.to_owned())
}

#[cfg(test)]
#[path = "interactive_daemon_tests.rs"]
mod tests;
