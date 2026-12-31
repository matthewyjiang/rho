//! What a launch asks of the daemon session it follows: how its sessions
//! open, which one it starts in, and the settings its flags name.

use rho_sessions::app::session_options::{CommandMenu, DAEMON_COMMANDS};

/// What a launch opens its sessions with: the one it starts in, and each
/// `/new` after it.
#[derive(Clone)]
pub(crate) struct DaemonLaunch {
    /// Where a new session opens: the followed session's workspace, which
    /// starts as the launch's and moves with each session the TUI follows
    /// (`DaemonSession::follow`). The fields below stay the launch's.
    pub(crate) cwd: std::path::PathBuf,
    /// The agent a new session runs as; a resumed one runs as it was saved.
    pub(crate) agent: Option<String>,
    pub(crate) setup: rho_protocol::SessionSetup,
    /// The launch's settled config, which the session it starts in shows
    /// its options from until its first prompt opens it in the daemon.
    pub(crate) config: std::sync::Arc<rho_sessions::config::Config>,
    /// The agent the launch bound, whose model policy a session `/new`
    /// opens takes over `config.toml` as it is then.
    pub(crate) definition: std::sync::Arc<rho_sessions::agent::AgentDefinition>,
    /// The settings the launch's flags chose, whose values `config` holds:
    /// every new session takes them over `config.toml`.
    pub(crate) flags: rho_sessions::app::SettingOrigins,
    /// `config.toml` as the launch read it ([`rho_sessions::app::read_config_file`]).
    pub(crate) config_file: std::sync::Arc<rho_sessions::config::Config>,
    /// The tools the launch bound its agent to, which decide the commands a
    /// new session lists; `None` for an agent on another runtime.
    pub(crate) capabilities: Option<std::sync::Arc<rho_sessions::agent::AgentCapabilities>>,
}

impl DaemonLaunch {
    /// Lists, without blocking, the commands a new session of the launch
    /// lists before it opens, as their files have them now; why not when
    /// the listing failed.
    pub(crate) async fn drafted_commands(
        &self,
    ) -> Result<Vec<rho_protocol::SessionCommand>, String> {
        let cwd = self.cwd.clone();
        let capabilities = self.capabilities.clone();
        let config = std::sync::Arc::clone(&self.config);
        // Discovery reads the disk.
        tokio::task::spawn_blocking(move || {
            CommandMenu::new_session(&cwd, capabilities.as_deref(), DAEMON_COMMANDS).list(&config)
        })
        .await
        .map_err(|error| format!("could not list the commands: {error}"))
    }

    /// `config.toml` as it is now, which a new session's options are
    /// built from, as the daemon will read it when the session opens, and
    /// the config it was settled to for the launch's agent. `None` when it
    /// does not load: the daemon refuses to open a new session on it and
    /// says why with its first prompt.
    pub(crate) fn config_now(
        &self,
    ) -> Option<(
        rho_sessions::config::Config,
        std::sync::Arc<rho_sessions::config::Config>,
    )> {
        let read = rho_sessions::app::read_config_file().and_then(|file| {
            let settled = rho_sessions::app::config_for_new_session(&file, &self.definition)?;
            Ok((settled, std::sync::Arc::new(file)))
        });
        read.inspect_err(|error| {
            tracing::warn!(
                error = format!("{error:#}"),
                "could not read config.toml for a new session"
            );
        })
        .ok()
    }

    /// What a choice `change` makes now is made against: `config.toml`
    /// as it is, else the launch's read of it; nothing for a change that
    /// moves no setting.
    pub(crate) fn made_on(
        &self,
        change: &rho_protocol::SessionChange,
    ) -> Option<std::sync::Arc<rho_sessions::config::Config>> {
        rho_sessions::app::SettingOrigins::moves_a_setting(change).then(|| {
            rho_sessions::app::read_config_file()
                .map(std::sync::Arc::new)
                .unwrap_or_else(|_| std::sync::Arc::clone(&self.config_file))
        })
    }
}

/// Which session the TUI follows.
pub(crate) enum DaemonTarget {
    /// A new session, which the daemon opens with its first prompt.
    New,
    /// The saved session with this id, which the daemon reopens unless it
    /// has it loaded.
    Resume(rho_protocol::SessionId),
}

/// A change a launch's flags ask of the session it follows.
pub(crate) enum LaunchChange {
    Change(rho_protocol::SessionChange),
    /// `--auth` with neither `--provider` nor `--model`: run the session's
    /// own model on `auth` when `on`, the model the flag resolved to, is of
    /// the same provider, so resuming keeps the model it had; else `on`,
    /// as the auth is another provider's.
    Auth {
        auth: String,
        on: rho_protocol::ModelRef,
    },
}

impl LaunchChange {
    /// The change to send a session that runs with `options`.
    pub(super) fn of(self, options: &rho_protocol::SessionOptions) -> rho_protocol::SessionChange {
        match self {
            Self::Change(change) => change,
            Self::Auth { auth, on } => {
                let current = &options.model.current;
                rho_protocol::SessionChange::Model {
                    model: if current.provider == on.provider {
                        current.clone()
                    } else {
                        on
                    },
                    auth: Some(auth),
                    setup: true,
                }
            }
        }
    }
}

/// The settings a session starts to be followed with.
pub(crate) enum InitialSettings {
    /// As the daemon opened it.
    Kept,
    /// Changes the launch asked for; one the daemon refuses fails the open,
    /// unless the session has a turn under way, which they wait for. A
    /// saved session's switch to another model, with the reasoning level
    /// and fast mode, waits instead for the person's answer to whether it
    /// may hand the conversation off, and a refusal then shows as a row.
    Required(Vec<LaunchChange>),
}
