//! The environment a session's children see (#1659): this process's own, or
//! the variables of the daemon client that last opened or prompted the
//! session. One [`SessionEnvironment`] reaches a session's tools, MCP
//! servers, hooks, OpenAPI sources, and CLI agents (Claude Code,
//! Antigravity), and each takes the environment current when it starts a
//! child or reads a variable. A workflow run the session starts or resumes
//! instead gets its own handle of the environment current then, which no
//! later prompt replaces (see [`SessionEnvironment::snapshot`]).
//!
//! Project trust (`RHO_TRUST_PROJECT_*`) is read from the same environment,
//! once: a session keeps the trust of the environment it opened with, and so
//! do the workflow runs it starts (#1779). A host refuses a prompt whose
//! environment grants other trust (see [`SessionEnvironment::trust_mismatch`])
//! instead of running it under the session's. Only a [`SessionEnvironment`]
//! says what is trusted; an [`Ambient`] is variables. Its project's hooks
//! may be trusted by Rho's setting instead, where the opening client sent no
//! `RHO_TRUST_PROJECT_HOOKS` (see [`HooksSaid`]).
//!
//! Credentials are the opening environment's as well (#1779): an API key in
//! one of its variables, and the credential store its `RHO_CREDENTIAL_STORE`
//! chooses, are what the session's providers and tools read for as long as
//! it is open (see [`SessionEnvironment::credentials`]). A later prompt's
//! environment changes neither.
//!
//! The daemon names each session it runs in its environment
//! ([`SessionEnvironment::name_session`]), so a command says which session's
//! it is. No client can: the variable it sent is dropped.

use std::{
    ffi::OsString,
    fmt,
    sync::{Arc, OnceLock, PoisonError, RwLock},
};

use rho_protocol::ClientEnvironment;
use rho_providers::credentials::CredentialStore;
use rho_sdk::ProcessEnvironment;

use crate::{
    caller_context::SESSION_ID_ENV,
    client_variables::{self, ClientVariables},
    config::Config,
    credential_store::{AppCredentialStore, ClientCredentialStore},
    daemon::DaemonPaths,
    hooks::{Presence, Watch},
    session_secrets::{EnvName, GiveRefused, SecretFilter, SecretTurn, SessionSecrets},
    session_temp_dir::SessionTempDir,
    tools::mcp::McpAuthorizationMode,
    workspace::{HooksSaid, ProjectTrust, ProjectTrusts, TRUST_PROJECT_HOOKS_ENV},
};

/// The environment a session's children see (#1659): this process's own,
/// or a daemon client's variables.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Ambient {
    /// This process's environment, read when a child starts.
    ThisProcess,
    /// A daemon client's variables, all of them, provider credentials
    /// included.
    Client(Arc<ClientVariables>),
}

impl Ambient {
    /// Variable `name`, for a list of names the user configured, such as a
    /// hook's `env` or an MCP server's `env_from_env`. Provider credentials
    /// are included: the user named them deliberately.
    pub(crate) fn read(&self, name: &str) -> Option<String> {
        match self {
            Self::ThisProcess => std::env::var(name).ok(),
            Self::Client(variables) => variables.get(name).map(str::to_owned),
        }
    }

    /// The project trust this environment's `RHO_TRUST_PROJECT_*` variables
    /// grant.
    pub(crate) fn project_trusts(&self) -> ProjectTrusts {
        ProjectTrusts::read(|name| self.read(name))
    }

    /// This environment with its variables changed by `edit`; this
    /// process's own is never a daemon session's, and stays as it is.
    pub(crate) fn edited(&self, edit: impl FnOnce(&mut ClientVariables)) -> Self {
        match self {
            Self::ThisProcess => Self::ThisProcess,
            Self::Client(variables) => {
                let mut variables = ClientVariables::clone(variables);
                edit(&mut variables);
                Self::Client(Arc::new(variables))
            }
        }
    }

    /// This environment, with `opened`'s `RHO_TRUST_PROJECT_HOOKS` where it
    /// sends none.
    fn keeping_hooks_variable_of(self, opened: &Self) -> Self {
        let said = |ambient: &Self| {
            ambient
                .read(TRUST_PROJECT_HOOKS_ENV)
                .filter(|value| !value.is_empty())
        };
        match (said(&self), said(opened)) {
            (None, Some(opened)) => {
                self.edited(|variables| variables.insert(TRUST_PROJECT_HOOKS_ENV.into(), opened))
            }
            (Some(_), _) | (None, None) => self,
        }
    }

    /// This environment naming `session`, or none, whatever it named.
    fn naming(self, session: Option<&str>) -> Self {
        if session.is_none() && self.read_os(SESSION_ID_ENV).is_none() {
            return self;
        }
        self.edited(|variables| match session {
            Some(session) => variables.insert(SESSION_ID_ENV.into(), session.to_owned()),
            None => variables.remove(SESSION_ID_ENV),
        })
    }

    /// Clears `command`'s environment and installs the sanitized base set of
    /// [`crate::child_env`], read from this environment, with `rho_home` as
    /// the daemon's home (see [`crate::child_env::apply_base`]).
    pub(crate) fn apply_base(
        &self,
        command: &mut tokio::process::Command,
        rho_home: Option<&std::path::Path>,
    ) {
        crate::child_env::apply_base(command, rho_home, |name| self.read_os(name));
    }

    /// Gives `command` this whole environment, provider credentials
    /// included, for CLI agents such as Claude Code that sign in and run
    /// commands themselves: a local rho gives them its own environment, and
    /// a daemon session gives them its client's (#1659). This process's is
    /// inherited as is; a client's replaces it. Overrides set afterwards
    /// still apply.
    pub(crate) fn apply_full(&self, command: &mut tokio::process::Command) {
        match self {
            Self::ThisProcess => {}
            Self::Client(variables) => {
                command.env_clear().envs(variables.iter());
            }
        }
    }

    /// The credentials of whoever this environment belongs to: this
    /// process's own, or a daemon client's, which never include a variable
    /// or a store choice of the daemon's (see [`ClientCredentialStore`]).
    pub(crate) fn credentials(&self) -> Arc<dyn CredentialStore> {
        match self {
            Self::ThisProcess => Arc::new(AppCredentialStore),
            Self::Client(variables) => Arc::new(ClientCredentialStore::new(Arc::clone(variables))),
        }
    }

    /// [`Self::credentials`] for secrets no provider reads, such as an MCP
    /// server's OAuth tokens, whose writes rebuild no session's provider.
    pub(crate) fn untracked_credentials(&self) -> Arc<dyn CredentialStore> {
        match self {
            Self::ThisProcess => Arc::new(crate::credential_store::UntrackedCredentialStore),
            Self::Client(variables) => {
                Arc::new(ClientCredentialStore::new(Arc::clone(variables)).untracked())
            }
        }
    }

    /// The `PATH` executables are looked up on.
    pub(crate) fn path(&self) -> Option<OsString> {
        self.read_os("PATH")
    }

    /// Whose [`Self::path`] it is, for an error saying a program is not on
    /// it: a daemon client's may differ from the one its user's terminal
    /// has, as a desktop app's does.
    pub(crate) fn path_owner(&self) -> PathOwner {
        match self {
            Self::ThisProcess => PathOwner::ThisProcess,
            Self::Client(_) => PathOwner::Client,
        }
    }

    /// The environment tools' processes start with: this one without
    /// provider credentials, so commands cannot read API keys, with
    /// `dirs` set by the serving daemon, and with `secrets`, the session's
    /// secrets for this turn, over all of it. This process's credential
    /// names are the ones set when this is called.
    fn process_environment(
        &self,
        dirs: Option<&CommandDirs>,
        secrets: Vec<(String, String)>,
    ) -> ProcessEnvironment {
        match self {
            // Only a daemon session has command directories or secrets
            // (`SessionEnvironment::give_secret` refuses them here), and each
            // runs in a client's variables.
            Self::ThisProcess => {
                ProcessEnvironment::inherit_except(rho_providers::credential_env_vars())
            }
            Self::Client(variables) => ProcessEnvironment::Explicit {
                variables: variables
                    .iter()
                    .filter(|(name, _)| !client_variables::is_credential(name))
                    .filter(|(name, _)| dirs.is_none() || !CommandDirs::replaces(name))
                    .map(|(name, value)| (name.to_owned(), value.to_owned()))
                    // Later pairs win.
                    .chain(dirs.into_iter().flat_map(CommandDirs::variables))
                    .chain(secrets)
                    .collect(),
            },
        }
    }

    /// This environment as a daemon client sends it, the inverse of how the
    /// daemon takes one (`daemon_host::sessions::open`): what the sessions
    /// a session starts through session control run with.
    pub(crate) fn to_client(&self) -> rho_protocol::ClientEnvironment {
        match self {
            Self::ThisProcess => rho_protocol::ClientEnvironment::of_this_process(),
            Self::Client(variables) => variables
                .iter()
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
        }
    }

    /// Variable `name` as [`Self::read`] reads it, keeping a value of this
    /// process's that is not UTF-8, for passing straight to a child.
    pub(crate) fn read_os(&self, name: &str) -> Option<OsString> {
        match self {
            Self::ThisProcess => std::env::var_os(name),
            Self::Client(variables) => variables.get(name).map(OsString::from),
        }
    }

    /// A client environment of exactly `variables`, for tests that stand in
    /// for a daemon client.
    #[cfg(test)]
    pub(crate) fn client(variables: &[(&str, &str)]) -> Self {
        Self::Client(Arc::new(
            variables
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        ))
    }
}

/// Whose `PATH` a program was looked up on ([`Ambient::path_owner`]), as
/// an error about a missing program names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathOwner {
    /// This process's own.
    ThisProcess,
    /// The one a daemon client sent, which the daemon searched in its place.
    Client,
}

impl fmt::Display for PathOwner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ThisProcess => "PATH",
            Self::Client => "the PATH the client sent",
        })
    }
}

/// Shows how many variables a client sent, never their values.
impl fmt::Debug for Ambient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ThisProcess => formatter.write_str("ThisProcess"),
            Self::Client(variables) => formatter
                .debug_struct("Client")
                .field("len", &variables.len())
                .finish_non_exhaustive(),
        }
    }
}

/// Only local commands get the serving daemon's directories. Keep them out
/// of the client's [`Ambient`], which also goes to agents and other sessions.
struct CommandDirs {
    rho_home: String,
    runtime_dir: Option<String>,
    temp_dir: Option<SessionTempDir>,
}

impl CommandDirs {
    fn replaces(name: &str) -> bool {
        if cfg!(windows) {
            name.eq_ignore_ascii_case("RHO_HOME")
        } else {
            name == "RHO_HOME"
        }
    }

    fn variables(&self) -> impl Iterator<Item = (String, String)> + '_ {
        let temp_dir = self.temp_dir.as_ref().filter(|temp_dir| match temp_dir.ensure() {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(
                    error = %format!("{error:#}"),
                    "could not make the session's temp dir again; its processes keep the client's"
                );
                false
            }
        });
        std::iter::once(("RHO_HOME".to_owned(), self.rho_home.clone()))
            .chain(self.runtime_dir.iter().flat_map(|dir| {
                [
                    (DaemonPaths::RUNTIME_ENV.to_owned(), dir.clone()),
                    // Restored by rho_tools::login_shell_script after Bash startup.
                    ("RHO_PARENT_HOME".to_owned(), self.rho_home.clone()),
                    ("RHO_PARENT_RUNTIME_DIR".to_owned(), dir.clone()),
                ]
            }))
            .chain(temp_dir.into_iter().flat_map(SessionTempDir::variables))
    }
}

/// The session's [`Ambient`], which its host may replace between turns;
/// clones share it. A daemon session's is replaced by each prompt with the
/// prompting client's (#1659).
#[derive(Clone)]
pub(crate) struct SessionEnvironment {
    ambient: Arc<RwLock<Ambient>>,
    /// The session's id, once the daemon named it, which every `ambient`
    /// carries.
    session: Arc<OnceLock<String>>,
    /// `ambient`'s process environment, the handle process tools snapshot.
    process: rho_tools::SharedProcessEnvironment,
    /// Shared by clones and snapshots across prompt replacements.
    dirs: Arc<OnceLock<CommandDirs>>,
    /// The trust the opening [`Ambient`] granted, which [`Self::replace`]
    /// keeps.
    project_trust: ProjectTrusts,
    /// Whether Rho withheld the session's trust in its project's hooks
    /// ([`HooksSaid::Withheld`]), so a client that still grants it may
    /// prompt the session, which goes on without.
    hooks_withheld: bool,
    /// Who sees what hooks the session misses.
    watch: Watch,
    /// The [`Ambient`] the session opened with, whose credentials it keeps
    /// through every [`Self::replace`].
    opened_with: Ambient,
    /// Secrets a person gave the session, which its processes get on top of
    /// `ambient` until the turn that asked ends. Shared with clones, which
    /// delegated agents run in; a [`Self::snapshot`] has none.
    secrets: SessionSecrets,
}

impl SessionEnvironment {
    /// A session's environment, starting as `ambient`, with the project
    /// trust `ambient` grants for as long as the session is open, and nobody
    /// there until [`Self::watched`] says otherwise.
    pub(crate) fn new(ambient: Ambient) -> Self {
        // Whatever a client sent: only the daemon names it.
        let ambient = ambient.naming(/*session*/ None);
        Self {
            session: Arc::default(),
            process: ambient.process_environment(None, Vec::new()).into(),
            dirs: Arc::default(),
            project_trust: ambient.project_trusts(),
            hooks_withheld: false,
            watch: Watch::new(Presence::NobodyThere),
            opened_with: ambient.clone(),
            ambient: Arc::new(RwLock::new(ambient)),
            secrets: SessionSecrets::default(),
        }
    }

    /// This process's environment, for a session a terminal command such as
    /// `rho run` runs itself, whose hooks `config` decides unless the
    /// command's environment does. A person is there when it runs in a
    /// terminal, not in CI or a script.
    pub(crate) fn of_terminal(config: &Config) -> Self {
        let said = HooksSaid::of(&ClientEnvironment::of_this_process().knowing_hooks_setting());
        let presence = match McpAuthorizationMode::from_process() {
            McpAuthorizationMode::Interactive => Presence::PersonThere,
            McpAuthorizationMode::NonInteractive => Presence::NobodyThere,
        };
        Self::default()
            .with_hooks(
                said,
                ProjectTrust::of_hooks_setting(config.trust_project_hooks),
            )
            .watched(Watch::new(presence))
    }

    /// This environment, just opened, watched as `watch` says.
    pub(crate) fn watched(self, watch: Watch) -> Self {
        Self { watch, ..self }
    }

    /// This environment for a subagent or a workflow this session runs, whose
    /// missing hooks are listed for as long as it runs ([`Watch::of_started`]).
    pub(crate) fn of_started(&self) -> Self {
        self.clone().watched(self.watch.of_started())
    }

    pub(crate) fn watch(&self) -> &Watch {
        &self.watch
    }

    /// This environment, just opened, with its project's hooks trusted as
    /// `said`, or else the setting's word `setting`, whatever its variables
    /// grant.
    pub(crate) fn with_hooks(mut self, said: HooksSaid, setting: ProjectTrust) -> Self {
        self.project_trust.hooks = said.decide(setting);
        self.hooks_withheld = said == HooksSaid::Withheld;
        self
    }

    /// What opens the session again with the trust in its project's hooks it
    /// has now.
    pub(crate) fn hooks_said(&self) -> HooksSaid {
        match self.hooks_withheld {
            true => HooksSaid::Withheld,
            false => HooksSaid::Trust(self.project_trust.hooks),
        }
    }

    /// It, trusting no project whatever `RHO_TRUST_PROJECT_*` it has.
    pub(crate) fn trusting_no_project(self) -> Self {
        Self {
            project_trust: ProjectTrusts::UNTRUSTED,
            ..self
        }
    }

    /// This environment as it is now, on a handle of its own that no later
    /// prompt replaces, with the session's project trust: what a workflow
    /// run the session starts or resumes runs in (#1659). Without the
    /// session's secrets: a run outlives the turn they are given for, and
    /// keeps what its commands print.
    pub(crate) fn snapshot(&self) -> Self {
        let current = self.current();
        Self {
            session: Arc::clone(&self.session),
            process: self
                .process_environment_of(&current, /*secrets*/ Vec::new())
                .into(),
            dirs: Arc::clone(&self.dirs),
            project_trust: self.project_trust,
            hooks_withheld: self.hooks_withheld,
            watch: self.watch.clone(),
            opened_with: self.opened_with.clone(),
            ambient: Arc::new(RwLock::new(current)),
            secrets: SessionSecrets::default(),
        }
    }

    /// Names session `id` to every child it starts from now on, as
    /// [`SESSION_ID_ENV`], through every later [`Self::replace`]. The first
    /// name stays.
    pub(crate) fn name_session(&self, id: &str) {
        let mut current = self.ambient.write().unwrap_or_else(PoisonError::into_inner);
        if self.session.set(id.to_owned()).is_ok() {
            *current = current.clone().naming(Some(id));
            self.process.replace(self.process_environment_now(&current));
        }
    }

    /// Bind the session's temp directory and the paths a nested `rho` uses
    /// to find this daemon, even when the client sent neither (#2424).
    pub(crate) fn use_daemon_dirs(
        &self,
        rho_home: &std::path::Path,
        temp_dir: Option<SessionTempDir>,
    ) -> anyhow::Result<()> {
        // ProcessEnvironment::Explicit takes UTF-8. A missing or lossy path
        // could silently direct a nested rho to a different daemon.
        let dirs = CommandDirs {
            rho_home: rho_home
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("the daemon's rho home is not UTF-8"))?
                .to_owned(),
            runtime_dir: if cfg!(unix) {
                Some(
                    DaemonPaths::runtime_root(|key| std::env::var_os(key))
                        .filter(|root| std::path::Path::new(root).is_absolute())
                        .unwrap_or_default()
                        .into_string()
                        .map_err(|_| {
                            anyhow::anyhow!("the daemon's runtime directory is not UTF-8")
                        })?,
                )
            } else {
                None
            },
            temp_dir,
        };
        let current = self.ambient.write().unwrap_or_else(PoisonError::into_inner);
        if self.dirs.set(dirs).is_ok() {
            self.process.replace(self.process_environment_now(&current));
        }
        Ok(())
    }

    /// Gives every process the session starts from now until the turn ends
    /// `value` as the variable `name` ([`crate::session_secrets`]), when
    /// `turn`, the turn that asked, still runs. Refused for a session in
    /// this process's own environment, whose processes inherit it rather
    /// than take a list of variables: only daemon sessions, which run in a
    /// client's, may take a secret.
    pub(crate) fn give_secret(
        &self,
        name: EnvName,
        value: zeroize::Zeroizing<String>,
        turn: SecretTurn,
    ) -> Result<(), SecretRefused> {
        // Written, so a turn's end cannot rebuild the processes'
        // environment between this give and its own.
        let current = self.ambient.write().unwrap_or_else(PoisonError::into_inner);
        if matches!(*current, Ambient::ThisProcess) {
            return Err(SecretRefused::ThisProcess);
        }
        self.secrets.give(name, value, turn)?;
        self.process.replace(self.process_environment_now(&current));
        Ok(())
    }

    /// Ends the session's secrets with the turn: once the returned guard
    /// drops, however the turn ended, processes started from then on run
    /// without them and the turn's asks take none. Tool text keeps masking
    /// them. Only the session that asks for secrets holds one; a delegated
    /// agent's turn shares the environment and must leave them.
    pub(crate) fn secrets_end_with_turn(&self) -> SecretTurnEnd {
        SecretTurnEnd(self.clone())
    }

    /// What the session's tools see of its secrets: the mask, and the turn
    /// an ask names.
    pub(crate) fn secrets_view(&self) -> SecretsView {
        SecretsView(self.secrets.clone())
    }

    /// [`Self::process_environment_of`] with the secrets given this turn.
    fn process_environment_now(&self, ambient: &Ambient) -> ProcessEnvironment {
        self.process_environment_of(ambient, self.secrets.variables())
    }

    /// `ambient`'s process environment, with the session's temp dir when it
    /// is there, made again if a temp cleaner removed it, and `secrets`.
    fn process_environment_of(
        &self,
        ambient: &Ambient,
        secrets: Vec<(String, String)>,
    ) -> ProcessEnvironment {
        ambient.process_environment(self.dirs.get(), secrets)
    }

    /// The environment of a session opened only to read what it saved: no
    /// client's variables, since nothing of the session starts, and the
    /// `project_trust` its host reads the project's definitions under.
    pub(crate) fn for_reading(project_trust: ProjectTrusts) -> Self {
        Self {
            project_trust,
            ..Self::new(Ambient::Client(Arc::default()))
        }
    }

    /// The session's project trust: what the environment it opened with
    /// granted, not what a later prompt's does, since the session loads its
    /// hooks, plugins, and agents when it opens (#1779).
    pub(crate) fn project_trust(&self) -> ProjectTrusts {
        self.project_trust
    }

    /// The session's credentials: those of the environment it opened with,
    /// not of a later prompt's, as its project trust is (#1779). Every
    /// provider the session builds and every key its tools read comes from
    /// here, so a daemon session never uses a key from the daemon's own
    /// environment or from another client's.
    pub(crate) fn credentials(&self) -> Arc<dyn CredentialStore> {
        self.opened_with.credentials()
    }

    /// [`Self::credentials`] for secrets no provider reads, such as an MCP
    /// server's OAuth tokens: saving or refreshing one rebuilds no session's
    /// provider (#1662).
    pub(crate) fn untracked_credentials(&self) -> Arc<dyn CredentialStore> {
        self.opened_with.untracked_credentials()
    }

    /// The environment a child started now sees.
    pub(crate) fn current(&self) -> Ambient {
        self.ambient
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The environment a hook started now sees: [`Self::current`], and where
    /// the daemon that runs it listens, so that its `rho` finds that daemon.
    pub(crate) fn for_hook(&self) -> Ambient {
        let current = self.current();
        let runtime_dir = self.dirs.get().and_then(|dirs| dirs.runtime_dir.clone());
        match runtime_dir {
            Some(dir) => {
                current.edited(|variables| variables.insert(DaemonPaths::RUNTIME_ENV.into(), dir))
            }
            None => current,
        }
    }

    /// The handle the session's process tools take their environment from.
    pub(crate) fn process(&self) -> rho_tools::SharedProcessEnvironment {
        self.process.clone()
    }

    /// How the project trust `ambient` grants, with `hooks` said of the
    /// project's hooks, differs from the session's, or `None` when they
    /// agree, as they do on hooks nothing was said of, and on trust in them
    /// that Rho withheld. A host asks before a client's prompt
    /// replaces the environment, and refuses the prompt on a difference: the
    /// session cannot change its trust while it is open, and would otherwise
    /// run the prompt with trust that client did not grant, or without
    /// trust it did (#1779).
    pub(crate) fn trust_mismatch(
        &self,
        ambient: &Ambient,
        hooks: HooksSaid,
    ) -> Option<TrustMismatch> {
        let hooks = match hooks {
            HooksSaid::Trust(ProjectTrust::Trusted) if self.hooks_withheld => HooksSaid::Withheld,
            said => said,
        };
        let theirs = ProjectTrusts {
            hooks: hooks.decide(self.project_trust.hooks),
            ..ambient.project_trusts()
        };
        (theirs != self.project_trust).then(|| TrustMismatch {
            session_only: self.project_trust.variables_beyond(theirs),
            other_only: theirs.variables_beyond(self.project_trust),
        })
    }

    /// Makes `ambient` the environment every later child sees, process
    /// tools' included. The session's project trust stays as it opened, so
    /// a host first refuses an `ambient` with a [`Self::trust_mismatch`].
    /// One that says nothing of the project's hooks keeps the
    /// `RHO_TRUST_PROJECT_HOOKS` the session opened with, if any, so the
    /// session's children are told what its client said. It never says that
    /// the setting trusted them, which may be off by the time a child starts,
    /// nor passes on trust that Rho withheld.
    pub(crate) fn replace(&self, mut ambient: Ambient) {
        if self.hooks_withheld {
            ambient = ambient.edited(|variables| self.project_trust.set_in(variables));
        }
        let ambient = ambient.keeping_hooks_variable_of(&self.opened_with);
        let mut current = self.ambient.write().unwrap_or_else(PoisonError::into_inner);
        let ambient = ambient.naming(self.session.get().map(String::as_str));
        self.process.replace(self.process_environment_now(&ambient));
        *current = ambient;
    }
}

/// Why a session took no secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SecretRefused {
    #[error("this session's commands run in rho's own environment, which takes no secret; only a daemon session can")]
    ThisProcess,
    #[error(transparent)]
    Give(#[from] GiveRefused),
}

/// Ends a session's secrets with its turn when dropped (see
/// [`SessionEnvironment::secrets_end_with_turn`]).
pub(crate) struct SecretTurnEnd(SessionEnvironment);

impl Drop for SecretTurnEnd {
    fn drop(&mut self) {
        let environment = &self.0;
        let current = environment
            .ambient
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if environment.secrets.end_turn() {
            environment
                .process
                .replace(environment.process_environment_now(&current));
        }
    }
}

/// What a session's tools see of its secrets: which turn runs now, and the
/// filter that masks them; never a value. The default sees none.
#[derive(Clone, Debug, Default)]
pub(crate) struct SecretsView(SessionSecrets);

impl SecretsView {
    /// The turn running now, which a secret ask names.
    pub(crate) fn turn(&self) -> SecretTurn {
        self.0.turn()
    }

    /// The filter that masks every secret given to the session.
    pub(crate) fn filter(&self) -> SecretFilter {
        self.0.filter()
    }

    /// The variables that hold the secrets the session's processes get now.
    pub(crate) fn names(&self) -> Vec<EnvName> {
        self.0.names()
    }
}

/// How an environment's project trust differs from a session's (see
/// [`SessionEnvironment::trust_mismatch`]), as the `RHO_TRUST_PROJECT_*`
/// variables that grant what only one of them trusts. At least one list has
/// a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TrustMismatch {
    /// What the session trusts and the other environment does not.
    pub(crate) session_only: Vec<&'static str>,
    /// What the other environment trusts and the session does not.
    pub(crate) other_only: Vec<&'static str>,
}

/// Shows the current [`Ambient`]'s redacted form, never a variable's value.
impl fmt::Debug for SessionEnvironment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionEnvironment")
            .field("ambient", &self.current())
            .finish_non_exhaustive()
    }
}

/// This process's own environment, which every session outside the daemon
/// keeps.
impl Default for SessionEnvironment {
    fn default() -> Self {
        Self::new(Ambient::ThisProcess)
    }
}

#[cfg(test)]
#[path = "session_environment_tests.rs"]
mod tests;
