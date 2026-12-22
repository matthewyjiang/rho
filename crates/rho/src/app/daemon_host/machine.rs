//! The daemon's machine, as host calls read it for a person's frontend
//! (`rho/host/*`; `docs/protocol.md`, "The daemon's machine"). Each call is
//! logged with the connection and client that made it, since host calls
//! read the user's files and environment outside any session's approvals.
//! Updating rho there is `machine_update.rs`'s, and installing a runtime's
//! program `runtime_installs.rs`'s.

use std::{
    ffi::OsString,
    future::Future,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use rho_protocol::{
    methods::{
        HostStreamId, DAEMON_RESTART, DAEMON_UPDATE, DAEMON_UPDATE_CHECK, DAEMON_UPDATE_RESULT,
        HOST_INFO, RUNTIME_INSTALL,
    },
    Caller, ClientEnvironment, DaemonUpdateCheck, DaemonUpdateCheckParams, DaemonUpdateParams,
    DaemonUpdateResponse, DaemonUpdateResult, DaemonUpdateResultParams, DeviceService, ErrorCode,
    ForgeService, FsService, GitService, HostInfo, HostInfoParams, HostPath, HostService,
    HostStreamWriter, RpcError, RuntimeInstallParams, RuntimeInstallResponse, ShellService,
};
use tokio::sync::Mutex;

use super::{
    devices::Devices,
    machine_forge::Web,
    machine_shell::Shells,
    machine_update::{self, Daemon, RhoInstall, Updates},
    mesh::Mesh,
    runtime_installs::{LoginEnvironment, RuntimeInstalls},
    sessions::session_environment,
};
use crate::{
    app::{mesh::identity::ThisMachine, pull_requests::ForgeRegistry},
    claude_runtime::install::has_npm,
};

/// How long the login shell may take to print its environment.
//
// rho-ui gives its ssh setup, which runs the same `$SHELL -l -c env`, 30 s.
// Here `zsh -l -c env` took 10 ms or less (5 runs), and 2.1 s over a fresh
// ssh connection; 30 s catches a login profile that waits for input or a
// home directory that hangs.
pub(super) const LOGIN_SHELL_DEADLINE: Duration = Duration::from_secs(30);

/// What the login shell prints before its `env`, after whatever its login
/// files print.
const ENV_MARKER: &str = "--rho-login-environment--";

/// The variables of the daemon's own environment a login shell starts
/// with, as one sshd or login(1) starts would: who and where the user is,
/// and the locale. The rest of the daemon's environment, such as a
/// session's depth or trust when an agent started the daemon, is the
/// daemon's and never a login's. `HOME` and `SHELL` come from the passwd
/// database, and `PATH` is the system's ([`standard_path`]).
const LOGIN_VARIABLES: &[&str] = &[
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "TZ",
    "TMPDIR",
    "XDG_RUNTIME_DIR",
];

/// The `PATH` a login shell starts from where `/etc/environment` sets none,
/// on Unix but macOS: the system's own folders, which login files build on.
/// Debian's login(1) and zsh fall back to these, plus games folders.
#[cfg(unix)]
const FALLBACK_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// launchd's `PATH` for a user's processes on macOS, which the system
/// login files' `path_helper` puts `/etc/paths` and `/etc/paths.d` before.
#[cfg(unix)]
const MACOS_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// The daemon's machine.
pub(super) struct Machine {
    rho_home: PathBuf,
    /// Where the environment its calls run programs with comes from.
    environment: Environment,
    /// How `rho/forge/fetch` reaches the web, its client made on the first
    /// fetch.
    forge_web: Web,
    /// Which forge serves a host, as the daemon's pull request reads ask.
    forges: std::sync::Arc<ForgeRegistry>,
    updates: Updates,
    /// Answers `rho/runtime/install`.
    runtime_installs: std::sync::Arc<RuntimeInstalls>,
    /// The shells `rho/host/shell/*` runs, by connection.
    shells: Shells,
    /// Answers `rho/device/*`, knowing the bridge devices connected now.
    devices: Devices,
    /// Answers `rho/mesh/*`.
    mesh: Mesh,
    sessions: std::sync::Weak<super::sessions::Sessions>,
    /// Shared with the sessions, which remove those of dropped ones.
    made_folders: std::sync::Arc<super::machine_fs::MadeFolders>,
    pub(super) uploads: super::sessions::uploads::Service,
}

impl Machine {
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

    /// The machine of the daemon `this_machine`, which its links name,
    /// whose sessions a linked machine controls are `sessions`.
    pub(super) fn with_mesh(
        mut self,
        this_machine: ThisMachine,
        sessions: std::sync::Arc<super::sessions::Sessions>,
    ) -> Self {
        self.mesh = Mesh::of(this_machine, sessions);
        self.devices.reach_mesh(self.mesh.reach());
        self
    }

    /// The links to other machines it keeps up; none for a test's machine,
    /// which links nothing.
    pub(super) fn links(&self) -> Option<&crate::app::mesh::supervisor::Links> {
        self.mesh.links()
    }
}

/// Where the environment a machine's calls run programs with comes from.
enum Environment {
    /// The user's login, as the passwd database names it, which sshd starts
    /// too: an auto-started daemon's environment has no `SHELL`. The lock
    /// keeps what its shell printed the first time a call needed it, until
    /// the daemon restarts or [`Machine::login_environment_finding`] reads it
    /// anew. A shell that failed fast is asked again; one that hung keeps
    /// its fallback, so no call waits on it twice.
    Login(Login, Mutex<Option<(ClientEnvironment, Origin)>>),
    /// No login, as on Windows or when the lookup failed: the daemon's own.
    Daemon,
    /// A test's, standing for what a login shell printed.
    #[cfg(test)]
    Given(ClientEnvironment),
}

/// Where a machine's environment came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    /// The login shell printed it, so its `PATH` finds what a login's
    /// does.
    LoginShell,
    /// The login shell failed fast, and this is what it starts from, or
    /// there is no login and this is the daemon's own: a terminal may find
    /// programs this `PATH` doesn't, and the shell is asked again next time.
    Fallback,
    /// The login shell hung, and this is what it starts from until the
    /// daemon restarts: only [`Machine::login_environment_finding`] asks that
    /// shell again.
    Hung,
}

/// Where the user logs in, and with what.
#[derive(Clone)]
struct Login {
    home: PathBuf,
    shell: PathBuf,
    /// The `PATH` its shell starts from ([`standard_path`]), read once.
    path: String,
}

/// Why the login shell printed no environment.
enum ShellFailed {
    /// It ran past [`LOGIN_SHELL_DEADLINE`]: asking again would wait as long.
    Hung,
    Failed(String),
}

impl Machine {
    /// The machine of `daemon`, whose home is `rho_home`.
    pub(super) fn new(
        rho_home: &Path,
        daemon: Daemon,
        uploads: super::sessions::uploads::Service,
        sessions: &std::sync::Arc<super::sessions::Sessions>,
    ) -> Self {
        #[cfg(unix)]
        let login = match crate::daemon::login_account() {
            Ok(account) => Some(Login {
                home: account.home,
                shell: account.shell,
                path: standard_path(),
            }),
            Err(error) => {
                tracing::warn!("host info names no login shell: {error:#}");
                None
            }
        };
        #[cfg(not(unix))]
        let login = None;
        Self {
            uploads,
            sessions: std::sync::Arc::downgrade(sessions),
            made_folders: std::sync::Arc::clone(sessions.made_folders()),
            forges: std::sync::Arc::clone(sessions.forges()),
            ..Self::with_login(rho_home, login, daemon)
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
        Self::with(rho_home, Environment::Given(environment), Daemon::idle())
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
            ..Self::without_login(rho_home)
        }
    }

    fn with_login(rho_home: &Path, login: Option<Login>, daemon: Daemon) -> Self {
        let environment = match login {
            Some(login) => Environment::Login(login, Mutex::default()),
            None => Environment::Daemon,
        };
        Self::with(rho_home, environment, daemon)
    }

    fn with(rho_home: &Path, environment: Environment, daemon: Daemon) -> Self {
        Self {
            rho_home: rho_home.to_path_buf(),
            environment,
            forge_web: Web::public(),
            // Its own; the daemon's machine asks the sessions'.
            forges: std::sync::Arc::new(ForgeRegistry::for_daemon()),
            // Its own; the daemon's machine is handed the daemon's.
            runtime_installs: std::sync::Arc::new(RuntimeInstalls::new(
                rho_home,
                daemon.shutdown.clone(),
            )),
            updates: Updates::new(RhoInstall, daemon),
            shells: Shells::default(),
            // Off; the daemon's machine hands over its push.
            devices: Devices::new(std::sync::Arc::default()),
            // None; the daemon's machine hands over its identity.
            mesh: Mesh::default(),
            sessions: Default::default(),
            made_folders: std::sync::Arc::new(super::machine_fs::MadeFolders::new(rho_home)),
            uploads: super::sessions::uploads::Service::default(),
        }
    }

    /// The updates of rho on the machine, which the upgrade watch follows.
    pub(super) fn updates(&self) -> &Updates {
        &self.updates
    }

    /// The user's login, if the daemon knows it.
    fn login(&self) -> Option<&Login> {
        match &self.environment {
            Environment::Login(login, _) => Some(login),
            _ => None,
        }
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

    /// This machine, asking `forges` which forge serves a host.
    #[cfg(test)]
    pub(super) fn with_forges(self, forges: ForgeRegistry) -> Self {
        Self {
            forges: std::sync::Arc::new(forges),
            ..self
        }
    }

    /// How `rho/forge/fetch` reaches the web.
    pub(super) fn forge_web(&self) -> &Web {
        &self.forge_web
    }

    /// The environment a login shell starts with: what the user's login
    /// shell printed or, when it failed, what it would have started from.
    /// With no login shell, the daemon's own. The `rho/fs/*`, `rho/git/*`
    /// and `rho/forge/*` calls run git and `gh` with it, so each is the one
    /// the user's shell would find.
    pub(super) async fn login_environment(&self) -> ClientEnvironment {
        self.login_environment_and_origin().await.0
    }

    /// [`Self::login_environment`], and where it came from.
    pub(super) async fn login_environment_and_origin(&self) -> (ClientEnvironment, Origin) {
        let (login, read) = match &self.environment {
            Environment::Login(login, read) => (login, read),
            Environment::Daemon => return (ClientEnvironment::of_this_process(), Origin::Fallback),
            #[cfg(test)]
            Environment::Given(environment) => return (environment.clone(), Origin::LoginShell),
        };
        // Held while the shell runs, so calls meanwhile wait for its answer.
        let mut read = read.lock().await;
        if let Some(read) = &*read {
            return read.clone();
        }
        let answer = read_login(login).await;
        if answer.1 != Origin::Fallback {
            *read = Some(answer.clone());
        }
        answer
    }

    /// The login's environment, for a call that needs a program in it. When
    /// `finds` misses that program in the environment kept from an earlier
    /// call, the login shell is asked anew, as the user may have installed
    /// it since; later calls get what it prints now.
    async fn login_environment_finding(
        &self,
        finds: impl Fn(&ClientEnvironment) -> bool,
    ) -> (ClientEnvironment, Origin) {
        let Environment::Login(login, read) = &self.environment else {
            return self.login_environment_and_origin().await;
        };
        let kept = read.lock().await.clone();
        match kept {
            None => return self.login_environment_and_origin().await,
            Some(kept) if finds(&kept.0) => return kept,
            Some(_) => {}
        }
        // Not under the lock: calls meanwhile have the kept answer.
        let answer = read_login(login).await;
        if answer.1 == Origin::LoginShell {
            *read.lock().await = Some(answer.clone());
        }
        answer
    }
}

/// What `login`'s shell prints as its environment, or what it starts from
/// when it prints none.
async fn read_login(login: &Login) -> (ClientEnvironment, Origin) {
    let (why, origin) = match login_shell_environment(login).await {
        Ok(environment) => return (environment, Origin::LoginShell),
        Err(ShellFailed::Hung) => (
            format!("nothing within {} s", LOGIN_SHELL_DEADLINE.as_secs()),
            Origin::Hung,
        ),
        Err(ShellFailed::Failed(why)) => (why, Origin::Fallback),
    };
    tracing::warn!(
        shell = %login.shell.display(),
        ?origin,
        "the login shell printed no environment, so calls get the one it starts from: {why}"
    );
    (starting_environment(login), origin)
}

impl Machine {
    /// The folders it made for sessions.
    pub(super) fn made_folders(&self) -> &std::sync::Arc<super::machine_fs::MadeFolders> {
        &self.made_folders
    }

    fn sessions(&self) -> Result<std::sync::Arc<super::sessions::Sessions>, RpcError> {
        self.sessions
            .upgrade()
            .ok_or_else(|| RpcError::new(ErrorCode::DaemonStopping, "daemon stopping"))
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

    fn restart_asked(&self, caller: &Caller) {
        log_call(caller, DAEMON_RESTART, []);
    }

    async fn host_info(&self, caller: Caller, _: HostInfoParams) -> Result<HostInfo, RpcError> {
        log_call(&caller, HOST_INFO, []);
        let home = crate::paths::home_dir()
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
        _: DaemonUpdateCheckParams,
    ) -> Result<DaemonUpdateCheck, RpcError> {
        log_call(&caller, DAEMON_UPDATE_CHECK, []);
        // How rho was installed is found as the update finds it.
        let environment = self.login_environment().await;
        machine_update::check(environment).await
    }

    async fn install_runtime(
        &self,
        caller: Caller,
        params: RuntimeInstallParams,
    ) -> Result<RuntimeInstallResponse, RpcError> {
        log_call(&caller, RUNTIME_INSTALL, []);
        RuntimeInstalls::check(params.runtime)?;
        // npm runs as in a login there, as an update's installer does.
        let (environment, origin) = self
            .login_environment_finding(|environment| {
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

    /// Answered from what this machine's `rho mcp serve` records.
    fn mcp_status(&self) -> &impl rho_protocol::McpStatusService {
        &super::mcp_status::McpStatus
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
    tracing::info!(
        connection = ?caller.connection,
        client = ?caller.client.name,
        client_version = ?caller.client.version,
        method,
        paths,
        "host call"
    );
}

/// Logs a host call that names a list of `paths`, as [`log_call`] does,
/// but with how many at info and which at debug, so a client asking about
/// many files at once doesn't fill the log.
pub(super) fn log_call_counted(caller: &Caller, method: &str, paths: &[HostPath]) {
    tracing::info!(
        connection = ?caller.connection,
        client = ?caller.client.name,
        client_version = ?caller.client.version,
        method,
        count = paths.len(),
        "host call"
    );
    tracing::debug!(
        connection = ?caller.connection,
        method,
        paths = ?paths.iter().map(HostPath::as_str).collect::<Vec<_>>(),
        "host call paths"
    );
}

/// Runs blocking file work off the runtime's threads.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("the work on the daemon's machine stopped: {error}"),
        )
    })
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

/// Kills the process group `leader` leads, with all it started in it: for
/// a child started in a group or session of its own, by the id it had
/// (`Child::id`, `None` once reaped), as the login shell and a clone stop.
#[cfg(unix)]
pub(super) fn kill_group(leader: Option<u32>) {
    signal_group(leader, libc::SIGKILL);
}

/// Sends `signal` to the process group `leader` leads, as [`kill_group`]
/// does; signal 0 sends none. Answers whether the group had a member.
#[cfg(unix)]
pub(super) fn signal_group(leader: Option<u32>, signal: libc::c_int) -> bool {
    let Some(group) = leader.and_then(|id| libc::pid_t::try_from(id).ok()) else {
        return false;
    };
    // SAFETY: killpg takes no pointers. The group is the child's: no
    // process takes its id while the group has members, and once it has
    // none, killpg finds nothing to signal.
    unsafe { libc::killpg(group, signal) == 0 }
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

/// What a login shell for `login` starts with ([`LOGIN_VARIABLES`]).
fn starting_variables(login: &Login) -> Vec<(OsString, OsString)> {
    let mut variables: Vec<(OsString, OsString)> = LOGIN_VARIABLES
        .iter()
        .filter_map(|name| Some((OsString::from(name), std::env::var_os(name)?)))
        .collect();
    variables.push(("HOME".into(), login.home.clone().into()));
    variables.push(("SHELL".into(), login.shell.clone().into()));
    variables.push(("PATH".into(), login.path.clone().into()));
    variables
}

/// The `PATH` a login shell starts from, as sshd and login(1) start one,
/// for its login files to build on: never the daemon's own, which holds
/// whatever the terminal that started the daemon had, such as a project's
/// virtualenv. On macOS, launchd's ([`MACOS_PATH`]); elsewhere the one
/// `/etc/environment` sets, which `pam_env` gives sshd's and login's
/// sessions, else [`FALLBACK_PATH`].
#[cfg(unix)]
fn standard_path() -> String {
    if cfg!(target_os = "macos") {
        return MACOS_PATH.to_owned();
    }
    std::fs::read_to_string("/etc/environment")
        .ok()
        .and_then(|file| environment_file_path(&file))
        .unwrap_or_else(|| FALLBACK_PATH.to_owned())
}

/// The `PATH` an `/etc/environment` sets, read as the plain `NAME=value`
/// lines `pam_env` reads there: the last `PATH=value` line, `export `
/// before it allowed, a `#` comment after it cut, and the value's enclosing
/// quotes removed. `None` for no line, or an empty value.
#[cfg(unix)]
fn environment_file_path(file: &str) -> Option<String> {
    file.lines()
        .rev()
        .find_map(|line| {
            // A comment starts a line or follows a space.
            let line = match line.find(" #").or_else(|| line.find("\t#")) {
                Some(comment) => &line[..comment],
                None => line,
            };
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            line.strip_prefix("PATH=")
        })
        .map(|value| {
            ['"', '\'']
                .into_iter()
                .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
                .unwrap_or(value)
                .to_owned()
        })
        .filter(|path| !path.is_empty())
}

/// [`starting_variables`] as a client sends them: a variable that is not
/// UTF-8 is left out.
fn starting_environment(login: &Login) -> ClientEnvironment {
    starting_variables(login)
        .into_iter()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// What `login`'s shell prints as its environment, after [`ENV_MARKER`],
/// started in the home with only [`starting_variables`], as a login is.
/// `env -0` would be easier to read, but macOS and the BSDs lack it.
#[cfg(unix)]
async fn login_shell_environment(login: &Login) -> Result<ClientEnvironment, ShellFailed> {
    let script = format!("printf '\\n%s\\n' {ENV_MARKER}; env");
    let child = tokio::process::Command::new(&login.shell)
        .arg("-l")
        .arg("-c")
        .arg(script)
        .env_clear()
        .envs(starting_variables(login))
        .current_dir(&login.home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Its own group, so whatever its login files started goes with it.
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| ShellFailed::Failed(format!("it did not start: {error}")))?;
    let group = child.id();
    let output = match tokio::time::timeout(LOGIN_SHELL_DEADLINE, child.wait_with_output()).await {
        Ok(output) => output.map_err(|error| ShellFailed::Failed(error.to_string()))?,
        Err(_) => {
            kill_group(group);
            return Err(ShellFailed::Hung);
        }
    };
    if !output.status.success() {
        return Err(ShellFailed::Failed(format!(
            "it exited with {}",
            output.status
        )));
    }
    let marker = format!("\n{ENV_MARKER}\n");
    let start = output
        .stdout
        .windows(marker.len())
        .position(|window| window == marker.as_bytes())
        .ok_or_else(|| ShellFailed::Failed("its output was cut short".to_owned()))?;
    Ok(parse_env(&output.stdout[start + marker.len()..]))
}

#[cfg(not(unix))]
async fn login_shell_environment(_: &Login) -> Result<ClientEnvironment, ShellFailed> {
    Err(ShellFailed::Failed("no login shell here".to_owned()))
}

/// Reads `env`'s output: `NAME=value` lines, where a line that does not
/// start with a word and `=` continues the value before it, which held a
/// newline. Entries whose name isn't a variable's, such as the
/// `BASH_FUNC_name%%=() {` lines of functions bash exports, are dropped
/// with the lines that continue them, and so are values that are not
/// UTF-8, which the wire cannot carry. A value whose own lines look like
/// `NAME=value` reads wrong; `env` gives no way to tell. rho-ui reads the
/// same over ssh the same way.
fn parse_env(output: &[u8]) -> ClientEnvironment {
    // Each variable's name and value, the value `None` once a line of it
    // was not UTF-8.
    let mut variables: Vec<(String, Option<String>)> = Vec::new();
    let output = output.strip_suffix(b"\n").unwrap_or(output);
    for line in output.split(|&byte| byte == b'\n') {
        let line = std::str::from_utf8(line).ok();
        match line.and_then(|line| line.split_once('=')) {
            Some((name, value)) if !name.is_empty() && !name.contains(char::is_whitespace) => {
                variables.push((name.to_owned(), Some(value.to_owned())));
            }
            _ => {
                if let Some((_, value)) = variables.last_mut() {
                    *value = value.take().zip(line).map(|(mut value, line)| {
                        value.push('\n');
                        value.push_str(line);
                        value
                    });
                }
            }
        }
    }
    variables
        .into_iter()
        .filter(|(name, _)| is_name(name))
        .filter_map(|(name, value)| Some((name, value?)))
        .collect()
}

/// Whether `name` is a shell variable name: `[A-Za-z_][A-Za-z0-9_]*`.
fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(all(test, unix))]
#[path = "machine_tests.rs"]
mod tests;
