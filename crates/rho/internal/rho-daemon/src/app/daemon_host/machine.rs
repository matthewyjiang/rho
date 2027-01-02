//! The daemon's machine, as host calls read it for a person's frontend
//! (`rho/host/*`; `docs/protocol.md`, "The daemon's machine"). Each call is
//! logged with the connection and client that made it, since host calls
//! read the user's files and environment outside any session's approvals.
//! Updating rho there is `machine_update.rs`'s, and installing a runtime's
//! program `runtime_installs.rs`'s. Asking whether its agent is signed in
//! is `runtime_sign_in.rs`'s, and signing it in `runtime_logins.rs`'s.

use std::{
    future::Future,
    path::{Path, PathBuf},
};

use rho_protocol::{
    methods::{
        HostStreamId, DAEMON_RESTART, DAEMON_UPDATE, DAEMON_UPDATE_CHECK, DAEMON_UPDATE_RESULT,
        GUEST_INSTALL, HOST_INFO, RUNTIME_INSTALL, RUNTIME_LOGIN, RUNTIME_LOGIN_CODE,
        RUNTIME_LOGOUT, RUNTIME_SIGN_IN_STATUS,
    },
    Caller, ClientEnvironment, DaemonUpdateCheck, DaemonUpdateCheckParams, DaemonUpdateParams,
    DaemonUpdateResponse, DaemonUpdateResult, DaemonUpdateResultParams, DeviceService, ErrorCode,
    ForgeService, FsService, GitService, HostInfo, HostInfoParams, HostPath, HostService,
    HostStreamWriter, LoginStream, RpcError, RuntimeInstallParams, RuntimeInstallResponse,
    RuntimeLoginCodeParams, RuntimeLoginCodeResponse, RuntimeLoginParams, RuntimeLoginResponse,
    RuntimeLogoutParams, RuntimeLogoutResponse, RuntimeSignInStatusParams,
    RuntimeSignInStatusResponse, SessionQueueMessageParams, SessionQueueReadResponse,
    SessionQueueRemoveResponse, ShellService, SlowClose, TriggerRunAnswer, TriggerWatch,
    TriggersListParams, TriggersPauseParams, TriggersPauseResponse, TriggersRemoveParams,
    TriggersRemoveResponse, TriggersRunParams, TriggersSaveParams, TriggersSaveResponse,
    WorktreeDeleteParams, WorktreeDeleteResponse, WorktreeListParams, WorktreeListResponse,
};

use super::{
    devices::Devices,
    logins::Logins,
    machine_forge::Web,
    machine_shell::Shells,
    machine_update::{self, Daemon, RhoInstall, Updates},
    mesh::Mesh,
    runtime_installs::{LoginEnvironment, RuntimeInstalls},
    runtime_logins, runtime_sign_in,
    sessions::{session_environment, Asker, GuestInstalls},
};
use crate::app::mesh::identity::ThisMachine;
use rho_host_process::user_login::{Login, Origin, UserLogin};
use rho_other_agents::claude_runtime::install::has_npm;
use rho_pull_requests::ForgeRegistry;
use rho_sessions::app::triggers::By;

/// The daemon's machine.
pub(super) struct Machine {
    pub(super) rho_home: PathBuf,
    /// Gives the environment its calls run programs with.
    login: std::sync::Arc<UserLogin>,
    /// How `rho/forge/fetch` reaches the web, its client made on the first
    /// fetch.
    forge_web: Web,
    /// Which forge serves a host, as the daemon's pull request reads ask.
    forges: std::sync::Arc<ForgeRegistry>,
    updates: Updates,
    /// Answers `rho/runtime/install`.
    runtime_installs: std::sync::Arc<RuntimeInstalls>,
    /// Answers `rho/host/guest/install`.
    guest_installs: std::sync::Arc<GuestInstalls>,
    /// Runs `rho/runtime/login`.
    logins: std::sync::Arc<Logins>,
    /// The shells `rho/host/shell/*` runs, by connection.
    shells: Shells,
    /// Answers `rho/device/*`, knowing the bridge devices connected now.
    devices: Devices,
    /// Answers `rho/mesh/*`.
    mesh: Mesh,
    sessions: std::sync::Weak<super::sessions::Sessions>,
    /// Shared with the sessions, which remove those of dropped ones.
    made_folders: std::sync::Arc<super::machine_fs::MadeFolders>,
    /// The searches of folders for the repositories they hold, shared with
    /// the sessions, so a folder has one at a time.
    folder_repos: std::sync::Arc<super::machine_git::FolderRepos>,
    pub(super) uploads: super::sessions::uploads::Service,
    /// Answers `rho/mcp/get`.
    pub(super) mcp_status: super::mcp_status::McpStatus,
}

impl Machine {
    pub(super) fn with_shells(self, shells: Shells) -> Self {
        Self { shells, ..self }
    }

    /// The machine, whose `rho/device/push/reload` turns `push` on and off.
    pub(super) fn with_push(mut self, push: std::sync::Arc<crate::app::push::Push>) -> Self {
        self.devices.push_with(push);
        self
    }

    /// The machine, whose `rho/runtime/install` runs `installs`, which the
    /// daemon counts and waits for.
    pub(super) fn with_runtime_installs(self, installs: std::sync::Arc<RuntimeInstalls>) -> Self {
        Self {
            runtime_installs: installs,
            ..self
        }
    }

    /// The machine, whose `rho/host/guest/install` runs `installs`, which
    /// the daemon counts and waits for too.
    pub(super) fn with_guest_installs(self, installs: std::sync::Arc<GuestInstalls>) -> Self {
        Self {
            guest_installs: installs,
            ..self
        }
    }

    /// The machine, whose `rho/runtime/login` takes its place among
    /// `logins`, the daemon's.
    pub(super) fn with_logins(self, logins: std::sync::Arc<Logins>) -> Self {
        Self { logins, ..self }
    }

    /// The machine of the daemon `this_machine`, which its links name,
    /// whose sessions a linked machine controls are `sessions`, and which
    /// passes the settings `shared` holds on to linked machines.
    pub(super) fn with_mesh(
        mut self,
        this_machine: ThisMachine,
        sessions: std::sync::Arc<super::sessions::Sessions>,
        shared: std::sync::Arc<super::shared_setup::SharedStore>,
    ) -> Self {
        self.mesh = Mesh::of(this_machine, sessions, shared);
        self.devices.reach_mesh(self.mesh.reach());
        self
    }

    /// The links to other machines it keeps up; none for a test's machine,
    /// which links nothing.
    pub(super) fn links(&self) -> Option<&crate::app::mesh::supervisor::Links> {
        self.mesh.links()
    }
}

impl Machine {
    /// The machine of `daemon`, whose home is `rho_home` and whose user logs
    /// in as `login`.
    pub(super) fn new(
        rho_home: &Path,
        daemon: Daemon,
        uploads: super::sessions::uploads::Service,
        sessions: &std::sync::Arc<super::sessions::Sessions>,
        login: std::sync::Arc<UserLogin>,
    ) -> Self {
        Self {
            uploads,
            mcp_status: super::mcp_status::McpStatus::default(),
            sessions: std::sync::Arc::downgrade(sessions),
            made_folders: std::sync::Arc::clone(sessions.made_folders()),
            forges: std::sync::Arc::clone(sessions.forges()),
            folder_repos: std::sync::Arc::clone(sessions.folder_repos()),
            ..Self::with(rho_home, login, daemon)
        }
    }

    /// A machine with no login shell, whose calls run with the daemon's
    /// own environment: for tests of calls that need no login.
    #[cfg(test)]
    pub(super) fn without_login(rho_home: &Path) -> Self {
        Self::with_login(rho_home, None, Daemon::idle())
    }

    /// A machine whose calls run with `environment` alone, as if its login
    /// shell printed it, not the test process's: for tests of calls that
    /// run programs the login's `PATH` finds, as `gh`.
    #[cfg(test)]
    pub(super) fn with_environment(rho_home: &Path, environment: ClientEnvironment) -> Self {
        let login = std::sync::Arc::new(UserLogin::given(environment));
        Self::with(rho_home, login, Daemon::idle())
    }

    /// [`Self::without_login`], the machine of the daemon that hosts
    /// `sessions`: for tests of what its calls leave the sessions.
    #[cfg(test)]
    pub(super) fn hosting(
        rho_home: &Path,
        sessions: &std::sync::Arc<super::sessions::Sessions>,
    ) -> Self {
        Self {
            sessions: std::sync::Arc::downgrade(sessions),
            made_folders: std::sync::Arc::clone(sessions.made_folders()),
            folder_repos: std::sync::Arc::clone(sessions.folder_repos()),
            ..Self::without_login(rho_home)
        }
    }

    #[cfg(test)]
    fn with_login(rho_home: &Path, login: Option<Login>, daemon: Daemon) -> Self {
        Self::with(
            rho_home,
            std::sync::Arc::new(UserLogin::new(
                login,
                rho_sessions::caller_context::SESSION_NAMES,
            )),
            daemon,
        )
    }

    fn with(rho_home: &Path, login: std::sync::Arc<UserLogin>, daemon: Daemon) -> Self {
        Self {
            rho_home: rho_home.to_path_buf(),
            forge_web: Web::public(),
            // Its own; the daemon's machine asks the sessions'.
            forges: std::sync::Arc::new(ForgeRegistry::for_daemon(std::sync::Arc::clone(&login))),
            // Its own; the daemon's machine is handed the daemon's.
            runtime_installs: std::sync::Arc::new(RuntimeInstalls::new(rho_home, &daemon.shutdown)),
            guest_installs: std::sync::Arc::new(GuestInstalls::new(
                rho_home,
                std::sync::Arc::default(),
                daemon.shutdown.token().clone(),
            )),
            // Its own too.
            logins: std::sync::Arc::new(Logins::new(daemon.shutdown.clone())),
            updates: Updates::new(RhoInstall, daemon),
            shells: Shells::default(),
            // Off; the daemon's machine hands over its push.
            devices: Devices::new(std::sync::Arc::default()),
            // None; the daemon's machine hands over its identity.
            mesh: Mesh::default(),
            sessions: Default::default(),
            made_folders: std::sync::Arc::new(super::machine_fs::MadeFolders::new(rho_home)),
            // Its own; the daemon's machine shares the sessions' searches.
            folder_repos: std::sync::Arc::default(),
            uploads: super::sessions::uploads::Service::default(),
            mcp_status: super::mcp_status::McpStatus::default(),
            login,
        }
    }

    /// The updates of rho on the machine, which the upgrade watch follows.
    pub(super) fn updates(&self) -> &Updates {
        &self.updates
    }

    /// The user's login, if the daemon knows it.
    fn login(&self) -> Option<&Login> {
        self.login.account()
    }

    /// The shells `rho/host/shell/*` runs.
    pub(super) fn shells(&self) -> &Shells {
        &self.shells
    }

    /// The user's login shell, as the passwd database names it, if the
    /// daemon knows it.
    pub(super) fn login_shell(&self) -> Option<PathBuf> {
        Some(self.login()?.shell.clone())
    }

    /// Which forge serves a host.
    pub(super) fn forges(&self) -> &ForgeRegistry {
        &self.forges
    }

    /// This machine, with the forges whose entries `config` reads.
    #[cfg(test)]
    pub(super) fn with_forges(self, config: rho_pull_requests::ReadForges) -> Self {
        let forges = ForgeRegistry::for_daemon(std::sync::Arc::clone(&self.login));
        Self {
            forges: std::sync::Arc::new(
                forges
                    .following(config)
                    .with_scripts(super::sessions::read_scripts(&self.rho_home)),
            ),
            ..self
        }
    }

    /// How `rho/forge/fetch` reaches the web.
    pub(super) fn forge_web(&self) -> &Web {
        &self.forge_web
    }

    /// The environment its calls run programs with
    /// ([`UserLogin::environment`]). The `rho/fs/*`, `rho/git/*` and
    /// `rho/forge/*` calls run git and `gh` with it, so each is the one the
    /// user's shell would find.
    pub(super) async fn login_environment(&self) -> ClientEnvironment {
        self.login.environment().await
    }

    /// [`Self::login_environment`], and where it came from.
    pub(super) async fn login_environment_and_origin(&self) -> (ClientEnvironment, Origin) {
        self.login.environment_and_origin().await
    }

    /// The folders it made for sessions.
    pub(super) fn made_folders(&self) -> &std::sync::Arc<super::machine_fs::MadeFolders> {
        &self.made_folders
    }

    /// What the folder at `folder` holds, searched as the daemon's sessions
    /// search it.
    pub(super) async fn folder_repos(&self, folder: &Path) -> super::machine_git::Found {
        self.folder_repos.look(&self.forges, folder).await
    }

    pub(super) fn sessions(&self) -> Result<std::sync::Arc<super::sessions::Sessions>, RpcError> {
        self.sessions
            .upgrade()
            .ok_or_else(|| RpcError::new(ErrorCode::DaemonStopping, "daemon stopping"))
    }
}

impl rho_protocol::WorktreeService for Machine {
    async fn list(&self, params: WorktreeListParams) -> Result<WorktreeListResponse, RpcError> {
        let sessions = self.sessions()?;
        let WorktreeListParams { measure, names, .. } = params;
        let names = names.as_deref();
        let folders = sessions.list_worktree_folders(measure, names).await?;
        Ok(WorktreeListResponse::new(folders))
    }

    async fn delete(
        &self,
        params: WorktreeDeleteParams,
    ) -> Result<WorktreeDeleteResponse, RpcError> {
        let sessions = self.sessions()?;
        let results = sessions.delete_worktree_folders(params.worktrees).await?;
        Ok(WorktreeDeleteResponse::new(results))
    }
}

impl rho_protocol::TriggerService for Machine {
    async fn list(&self, _params: TriggersListParams) -> Result<TriggerWatch, RpcError> {
        Ok(TriggerWatch::new(self.sessions()?.triggers().follow()?))
    }

    async fn save(&self, params: TriggersSaveParams) -> Result<TriggersSaveResponse, RpcError> {
        let sessions = self.sessions()?;
        let by = params.session.as_ref().map_or(By::Person, By::Agent);
        let saved = sessions.triggers().save(params.trigger, by);
        let printed = sessions.answer_on_trigger(saved).await?;
        Ok(TriggersSaveResponse::new(printed))
    }

    async fn remove(
        &self,
        params: TriggersRemoveParams,
    ) -> Result<TriggersRemoveResponse, RpcError> {
        self.sessions()?.triggers().remove(&params.name)?;
        Ok(TriggersRemoveResponse::default())
    }

    async fn pause(&self, params: TriggersPauseParams) -> Result<TriggersPauseResponse, RpcError> {
        let sessions = self.sessions()?;
        let by = params.session.as_ref().map_or(By::Person, By::Agent);
        sessions.triggers().pause(&params.name, params.paused, by)?;
        Ok(TriggersPauseResponse::default())
    }

    async fn run(&self, params: TriggersRunParams) -> Result<TriggerRunAnswer, RpcError> {
        let sessions = self.sessions()?;
        let run = sessions
            .triggers()
            .run(&params.name, params.text.as_deref());
        sessions.answer_on_trigger(run).await
    }
}

impl rho_protocol::QueueService for Machine {
    async fn read(
        &self,
        params: SessionQueueMessageParams,
    ) -> Result<SessionQueueReadResponse, RpcError> {
        let asker = asker_of(&params)?;
        self.sessions()?
            .read_queued(&params.session, &params.turn, &asker)
    }

    async fn remove(
        &self,
        params: SessionQueueMessageParams,
    ) -> Result<SessionQueueRemoveResponse, RpcError> {
        let asker = asker_of(&params)?;
        self.sessions()?
            .remove_queued(&params.session, &params.turn, &asker)
            .await
    }

    async fn send_now(
        &self,
        params: SessionQueueMessageParams,
    ) -> Result<rho_protocol::SessionQueueSendNowResponse, RpcError> {
        if !params.from_person() {
            return Err(RpcError::new(
                rho_protocol::ErrorCode::InvalidParams,
                "only a person can send now",
            ));
        }
        self.sessions()?
            .send_now(&params.session, &params.turn)
            .await
    }

    async fn stop_turn(
        &self,
        params: rho_protocol::SessionCancelParams,
        turn: rho_protocol::TurnId,
    ) -> Result<rho_protocol::SessionCancelResponse, RpcError> {
        let query = rho_protocol::SessionCancelQuery::of_turn(params, turn);
        self.sessions()?.cancel(query).await
    }
}

/// Who asks for one queued message: the session it names, else a person's
/// client, else an agent's.
fn asker_of(params: &SessionQueueMessageParams) -> Result<Asker, RpcError> {
    match &params.from {
        Some(session) => Ok(Asker::Session(
            super::wire::session_from_wire(session).map_err(|_| {
                RpcError::new(rho_protocol::ErrorCode::InvalidParams, "not a session id")
            })?,
        )),
        None if params.from_person() => Ok(Asker::Person),
        None => Ok(Asker::Agent),
    }
}

impl HostService for Machine {
    async fn guest_create(
        &self,
        caller: Caller,
        params: rho_protocol::GuestCreateParams,
    ) -> Result<rho_protocol::GuestCreateResponse, RpcError> {
        self.sessions()?.guest_create(caller, params).await
    }
    async fn guest_status(
        &self,
        _caller: Caller,
        _params: rho_protocol::GuestStatusParams,
    ) -> Result<rho_protocol::GuestStatusResponse, RpcError> {
        Ok(self.sessions()?.guest_status().await)
    }
    async fn guest_revoke(
        &self,
        _caller: Caller,
        params: rho_protocol::GuestRevokeParams,
    ) -> Result<rho_protocol::GuestRevokeResponse, RpcError> {
        self.sessions()?.guest_revoke(Some(&params.id)).await;
        Ok(Default::default())
    }

    async fn guest_install(
        &self,
        caller: Caller,
        params: rho_protocol::GuestInstallParams,
    ) -> Result<rho_protocol::GuestInstallResponse, RpcError> {
        log_call(&caller, GUEST_INSTALL, []);
        let version = self
            .guest_installs
            .install(params.version.as_deref())
            .await?;
        Ok(rho_protocol::GuestInstallResponse::new(version))
    }

    async fn export_session(
        &self,
        caller: Caller,
        params: rho_protocol::SessionExportBeginParams,
    ) -> Result<rho_protocol::TranscriptStream, RpcError> {
        if caller.bridge_peer().is_some() {
            return Err(RpcError::new(
                ErrorCode::NotForLinkedMachines,
                "cannot forward transcript downloads",
            ));
        }
        self.sessions()?.export_session(params).await
    }

    fn uploads(&self) -> &impl rho_protocol::UploadService {
        &self.uploads
    }

    // By method alone, never a request's params.
    fn closing_slowly(&self, slow: SlowClose) {
        let SlowClose {
            abandoned, waiting, ..
        } = slow;
        if !abandoned.is_empty() {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::machine",
                methods = ?abandoned,
                "gave up on requests that only read, to stop serving"
            );
        }
        if !waiting.is_empty() {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::machine",
                methods = ?waiting,
                "still waiting for requests that may change something, to stop serving"
            );
        }
    }

    fn restart_asked(&self, caller: &Caller) {
        log_call(caller, DAEMON_RESTART, []);
    }

    async fn host_info(&self, caller: Caller, _: HostInfoParams) -> Result<HostInfo, RpcError> {
        log_call(&caller, HOST_INFO, []);
        let home = rho_other_agents::paths::home_dir()
            .or_else(|| Some(self.login()?.home.clone()))
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InternalError,
                    "neither the daemon's environment nor the passwd database names a home directory",
                )
            })?;
        let shell = self
            .login()
            .map(|login| host_path(&login.shell))
            .transpose()?;
        Ok(HostInfo::new(
            host_path(&home)?,
            host_path(&self.rho_home)?,
            self.login_environment().await,
        )
        .with_shell(shell))
    }

    async fn update(
        &self,
        caller: Caller,
        params: DaemonUpdateParams,
    ) -> Result<DaemonUpdateResponse, RpcError> {
        log_call(&caller, DAEMON_UPDATE, []);
        // The installer runs as in a login there, as `rho update` over ssh
        // would. Read once per daemon, so only the first host call waits.
        let environment = self.login_environment().await;
        self.updates.start(caller, params, environment)
    }

    async fn update_result(
        &self,
        caller: Caller,
        params: DaemonUpdateResultParams,
    ) -> Result<DaemonUpdateResult, RpcError> {
        log_call(&caller, DAEMON_UPDATE_RESULT, []);
        self.updates.result(&caller, params).await
    }

    async fn update_check(
        &self,
        caller: Caller,
        params: DaemonUpdateCheckParams,
    ) -> Result<DaemonUpdateCheck, RpcError> {
        log_call(&caller, DAEMON_UPDATE_CHECK, []);
        // How rho was installed is found as the update finds it.
        let environment = self.login_environment().await;
        machine_update::check(environment, self.updates.replaced(), params.channel).await
    }

    async fn install_runtime(
        &self,
        caller: Caller,
        params: RuntimeInstallParams,
    ) -> Result<RuntimeInstallResponse, RpcError> {
        log_runtime_call(&caller, RUNTIME_INSTALL, params.runtime);
        RuntimeInstalls::check(params.runtime)?;
        // npm runs as in a login there, as an update's installer does.
        let (environment, origin) = self
            .login
            .environment_finding(|environment| {
                session_environment(environment).is_ok_and(|environment| has_npm(&environment))
            })
            .await;
        // Asking again reads a login's environment anew, but a daemon that
        // reads none has the `PATH` it was started with, which one it
        // restarts into inherits.
        let without_npm = match (self.login(), origin) {
            (Some(_), Origin::LoginShell) => {
                "Node.js must be installed on this machine first: npm was not found on the PATH your login shell sets. If it is installed, add it to that PATH in the file a login shell reads (zsh: ~/.zprofile; bash: the first of ~/.bash_profile, ~/.bash_login and ~/.profile that exists): rho does not see what only interactive shells set up, as nvm does in ~/.zshrc or ~/.bashrc"
            }
            (Some(_), Origin::Fallback | Origin::Hung) => {
                "npm was not found, and your login shell did not print its PATH; check that the shell's login files work and that Node.js is installed, then try again"
            }
            (None, _) => {
                "npm was not found on the rho daemon's PATH; install Node.js if it is missing, then run `rho daemon stop` and open rho again from a new terminal or app"
            }
        };
        self.runtime_installs
            .claude(LoginEnvironment {
                variables: session_environment(&environment)?,
                without_npm,
            })
            .await?;
        Ok(RuntimeInstallResponse::default())
    }

    /// Runs the agent's own sign-in in the environment `params` carries,
    /// not the login's, since it is where that client's sessions look.
    async fn login_runtime(
        &self,
        caller: Caller,
        params: RuntimeLoginParams,
    ) -> Result<(RuntimeLoginResponse, LoginStream), RpcError> {
        log_runtime_call(&caller, RUNTIME_LOGIN, params.runtime);
        runtime_logins::start(&self.logins, params).await
    }

    async fn runtime_login_code(
        &self,
        caller: Caller,
        params: RuntimeLoginCodeParams,
    ) -> Result<RuntimeLoginCodeResponse, RpcError> {
        log_call(&caller, RUNTIME_LOGIN_CODE, []);
        runtime_logins::hand_code(&self.logins, params)
    }

    async fn runtime_logout(
        &self,
        caller: Caller,
        params: RuntimeLogoutParams,
    ) -> Result<RuntimeLogoutResponse, RpcError> {
        log_runtime_call(&caller, RUNTIME_LOGOUT, params.runtime);
        runtime_sign_in::logout(&self.logins, params).await
    }

    async fn runtime_sign_in_status(
        &self,
        caller: Caller,
        params: RuntimeSignInStatusParams,
    ) -> Result<RuntimeSignInStatusResponse, RpcError> {
        log_runtime_call(&caller, RUNTIME_SIGN_IN_STATUS, params.runtime);
        runtime_sign_in::status(params).await
    }

    /// Answered in `machine_fs/`.
    fn fs(&self) -> &impl FsService {
        self
    }

    /// Answered in `machine_git/`.
    fn git(&self) -> &impl GitService {
        self
    }

    /// Answered in `machine_forge/`.
    fn forge(&self) -> &impl ForgeService {
        self
    }

    /// Answered in `machine_shell/`.
    fn shell(&self) -> &impl ShellService {
        self
    }

    /// Answered in `devices.rs`.
    fn devices(&self) -> &impl DeviceService {
        &self.devices
    }

    /// Answered in `mesh.rs`.
    fn mesh(&self) -> &impl rho_protocol::MeshService {
        &self.mesh
    }

    /// Answered in `mesh/linked.rs`.
    fn linked(&self) -> &impl rho_protocol::LinkedService {
        &self.mesh
    }

    /// Answered by the session-control core, for `rho mcp serve`.
    fn control(&self) -> &impl rho_protocol::ControlService {
        &crate::app::session_control::FrontEnds
    }

    /// Answered from what this machine's MCP servers record.
    fn mcp_status(&self) -> &impl rho_protocol::McpStatusService {
        &self.mcp_status
    }

    fn worktrees(&self) -> &impl rho_protocol::WorktreeService {
        self
    }

    fn triggers(&self) -> &impl rho_protocol::TriggerService {
        self
    }

    fn queue(&self) -> &impl rho_protocol::QueueService {
        self
    }

    /// Answered in `machine_bot.rs`.
    fn bot(&self) -> &impl rho_protocol::BotService {
        self
    }
}

/// Logs a host call: which, who made it, and the `paths` it names, if
/// any, never what a file holds. The client names itself, so its name and
/// version are quoted.
pub(super) fn log_call<'a>(
    caller: &Caller,
    method: &str,
    paths: impl IntoIterator<Item = &'a HostPath>,
) {
    let paths: Vec<&str> = paths.into_iter().map(HostPath::as_str).collect();
    // None records no field, so a call that names no path logs none.
    let paths = (!paths.is_empty()).then(|| tracing::field::debug(paths));
    tracing::info!(target: "rho_coding_agent::app::daemon_host::machine",
        connection = ?caller.connection,
        client = ?caller.client.name,
        client_version = ?caller.client.version,
        method,
        paths,
        "host call"
    );
}

/// Logs a host call about `runtime`'s agent, as [`log_call`] does.
pub(super) fn log_runtime_call(caller: &Caller, method: &str, runtime: rho_protocol::AgentRuntime) {
    tracing::info!(target: "rho_coding_agent::app::daemon_host::machine",
        connection = ?caller.connection,
        client = ?caller.client.name,
        client_version = ?caller.client.version,
        method,
        ?runtime,
        "host call"
    );
}

/// Logs a host call that names a list of `paths`, as [`log_call`] does,
/// but with how many at info and which at debug, so a client asking about
/// many files at once doesn't fill the log.
pub(super) fn log_call_counted(caller: &Caller, method: &str, paths: &[HostPath]) {
    tracing::info!(target: "rho_coding_agent::app::daemon_host::machine",
        connection = ?caller.connection,
        client = ?caller.client.name,
        client_version = ?caller.client.version,
        method,
        count = paths.len(),
        "host call"
    );
    tracing::debug!(target: "rho_coding_agent::app::daemon_host::machine",
        connection = ?caller.connection,
        method,
        paths = ?paths.iter().map(HostPath::as_str).collect::<Vec<_>>(),
        "host call paths"
    );
}

/// Work on the machine that failed, for the reason `message` gives people.
pub(super) fn failed(message: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::HostCallFailed, message)
}

/// Opens a host stream for `caller` and starts `write` writing it, for an
/// answer that names the stream.
pub(super) fn spawn_stream<F>(
    caller: &Caller,
    write: impl FnOnce(HostStreamWriter) -> F,
) -> Result<HostStreamId, RpcError>
where
    F: Future<Output = ()> + Send + 'static,
{
    let writer = caller.open_stream()?;
    let stream = writer.id().clone();
    tokio::spawn(write(writer));
    Ok(stream)
}

/// `path` as a path, refusing a relative one, which would name a file in
/// wherever the daemon happens to run.
pub(super) fn absolute(path: &HostPath) -> Result<&Path, RpcError> {
    let local = Path::new(path.as_str());
    if local.is_absolute() {
        Ok(local)
    } else {
        Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!("{path} isn't an absolute path"),
        ))
    }
}

/// `path` as a host call spells it, if it is UTF-8.
pub(super) fn host_path(path: &Path) -> Result<HostPath, RpcError> {
    path.to_str().map(HostPath::new).ok_or_else(|| {
        RpcError::new(
            ErrorCode::InternalError,
            format!(
                "{} is not UTF-8, so a host call cannot name it",
                path.display()
            ),
        )
    })
}

#[cfg(all(test, unix))]
#[path = "machine_tests.rs"]
mod tests;
