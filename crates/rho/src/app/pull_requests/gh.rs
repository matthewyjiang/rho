//! Reading pull requests through GitHub's CLI, `gh`, on the daemon's
//! machine: finding it, running one GraphQL query under [`DEADLINE`], and
//! telling why a read failed.

use std::{
    ffi::{OsStr, OsString},
    future::Future,
    io,
    path::{Path, PathBuf},
    pin::Pin,
    process::{ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, PoisonError,
    },
    time::Duration,
};

use rho_protocol::{
    methods::{PullRequestActionKind, FORGE_DEADLINE_SECS},
    ClientEnvironment, GhFoundBy,
};
use tokio::process::Command;

use super::{
    adapter::run::{AdapterFailed, FailedAs},
    gh_query,
    model::{Batch, FetchPlan},
};
use crate::{
    config::ForgeProgram,
    executable::{find_on, is_executable_file},
    process_tree::{supervised_output, supervised_status},
};

/// Reads pull requests from a forge host.
///
/// The PR service's poller is the only caller, and it reads one host at a
/// time through each, though several hosts at once. Which one reads a host is
/// [`super::registry::ForgeRegistry`]'s to say: `GhCli`, or
/// [`super::adapter::ExternalForge`] for a host with an adapter; tests
/// script answers. An implementor answers
/// what it could read, with parts it couldn't (a missing repository, a PR
/// number with no PR) inside the [`Batch`], and returns [`ReadError`] only
/// when nothing in the query was answered.
pub(crate) trait Forge: Send + Sync {
    /// Asks `host`, such as `github.com`, what `plan` asks.
    fn read<'a>(
        &'a self,
        host: &'a str,
        plan: &'a FetchPlan,
    ) -> Pin<Box<dyn Future<Output = Result<Batch, ReadError>> + Send + 'a>>;

    /// Whether it holds a sign-in for `host`, without asking the host:
    /// what lets it serve a host with no entry of its own (see
    /// [`super::registry::ForgeRegistry::serving`]). An error when it
    /// couldn't tell.
    fn signed_in<'a>(
        &'a self,
        host: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, ReadError>> + Send + 'a>>;
}

/// Why a read got no answer. Each holds the reason in the words of `gh`, the
/// OS, GitHub or an adapter.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ReadError {
    /// There is no `gh` to run on the daemon's machine.
    #[error("{0}")]
    NotInstalled(String),
    /// The host refused `gh`'s token, or `gh` has none for it: signing in
    /// with `gh auth login --hostname <host>` would help.
    #[error("{0}")]
    SignedOut(String),
    /// No forge on the daemon's machine serves the host
    /// ([`super::registry::no_forge`]).
    #[error("{0}")]
    NoForge(String),
    /// The host's adapter gave no answer.
    #[error(transparent)]
    Adapter(AdapterFailed),
    /// Anything else: the network, the deadline, GitHub refusing the query.
    #[error("{0}")]
    Failed(String),
}

impl ReadError {
    /// Why asking again gets no answer either, until someone installs or
    /// signs in what is missing; `None` when the next try may get one.
    pub(crate) fn definite(&self) -> Option<&str> {
        match self {
            Self::NotInstalled(why) | Self::SignedOut(why) | Self::NoForge(why) => Some(why),
            Self::Adapter(AdapterFailed {
                kind:
                    FailedAs::NoProgram
                    | FailedAs::NoVariable
                    | FailedAs::SignedOut
                    | FailedAs::NotFound,
                message,
            }) => Some(message),
            Self::Failed(_)
            | Self::Adapter(AdapterFailed {
                kind:
                    FailedAs::NotStarted | FailedAs::TimedOut | FailedAs::BadAnswer | FailedAs::Failed,
                ..
            }) => None,
        }
    }
}

/// How a `gh` run failed to give an answer that reads, for [`classify`].
#[derive(Debug)]
pub(crate) enum Ended<'a> {
    /// The OS couldn't start it.
    Unstarted(&'a io::Error),
    /// It ran and said this, on its error output or in GitHub's errors.
    Said(&'a str),
}

/// Why a run that ended as `ended` got no answer. A token GitHub refused
/// reaches `gh` as a raw 401, and a missing sign-in makes `gh` suggest
/// `gh auth login`: both read as signed out.
pub(crate) fn classify(ended: Ended<'_>) -> ReadError {
    match ended {
        Ended::Unstarted(error) if error.kind() == io::ErrorKind::NotFound => {
            ReadError::NotInstalled(error.to_string())
        }
        Ended::Unstarted(error) => ReadError::Failed(error.to_string()),
        Ended::Said(why) => {
            let line = gh_said(why).to_owned();
            let signed_out = why.contains("401")
                || why.contains("Bad credentials")
                || why.contains("gh auth login");
            if signed_out {
                ReadError::SignedOut(line)
            } else {
                ReadError::Failed(line)
            }
        }
    }
}

/// What `gh` said, in a line: the first of `why` that isn't blank, without
/// the `gh: ` it may start with, as its errors do. A read's failure and
/// `rho/forge/pull_request/act`'s say this.
pub(crate) fn gh_said(why: &str) -> &str {
    let line = why.lines().map(str::trim).find(|line| !line.is_empty());
    let line = line.unwrap_or_default();
    line.strip_prefix("gh: ").unwrap_or(line)
}

/// Why a `gh` that exited as `status` failed, for people: [`gh_said`] of
/// its `stderr`, or how it exited when that is blank. A read's failure and
/// `rho/forge/pull_request/act`'s say this.
pub(crate) fn gh_failure(stderr: &[u8], status: ExitStatus) -> String {
    let said = String::from_utf8_lossy(stderr);
    match gh_said(&said) {
        "" => match status.code() {
            Some(code) => format!("gh exited with status {code} and said nothing."),
            None => "gh was stopped by a signal and said nothing.".to_owned(),
        },
        said => said.to_owned(),
    }
}

/// Whether `why`, what [`gh_failure`] gave for a `gh api`, is the forge's
/// refusal rather than the network's or `gh`'s own failure. `gh` ends the
/// forge's message with `(HTTP 422)`, and says `HTTP 502` alone when the
/// answer isn't the forge's JSON, as from a proxy.
pub(crate) fn is_http_refusal(why: &str) -> bool {
    why.starts_with("HTTP ") || why.contains("(HTTP ")
}

/// How long `gh` may take to answer before a read fails: a tripwire, not a
/// guess. rho-ui measured a batched PR query at 0.6 to 0.9 s, and the
/// dearest query the poller sends (100 branches and 25 full details)
/// answered in 6.2 s on 2026-12-23, a tenth of this. It covers finding `gh` through the login
/// shell too. The daemon's `rho/forge/*` calls on `gh` have the same
/// ([`FORGE_DEADLINE_SECS`]), from the same receipt.
pub(crate) const DEADLINE: Duration = Duration::from_secs(FORGE_DEADLINE_SECS);

/// How long the login shell may take to say where `gh` is before a read
/// looks among mise's shims instead: the 30 s `daemon_host::machine` gives
/// the same shell, from its receipt (`zsh -l -c env` took 10 ms or less),
/// which catches a login file that waits for input or a home that hangs.
/// Half of [`DEADLINE`], so the read still reaches mise's step.
const LOGIN_SHELL_DEADLINE: Duration = Duration::from_secs(30);

/// What a `gh` forge can do to a pull request.
pub(crate) const GH_ACTIONS: [PullRequestActionKind; 4] = [
    PullRequestActionKind::Comment,
    PullRequestActionKind::Ready,
    PullRequestActionKind::Draft,
    PullRequestActionKind::Merge,
];

/// What `gh` runs with: never asking, without update notices, spinners or
/// colors.
const QUIET: [(&str, &str); 4] = [
    ("GH_PROMPT_DISABLED", "1"),
    ("GH_NO_UPDATE_NOTIFIER", "1"),
    ("GH_SPINNER_DISABLED", "1"),
    ("NO_COLOR", "1"),
];

/// Makes `command`, a `gh`, run as rho always runs it: [`QUIET`], with no
/// input, and killed when dropped. A command that sets its environment
/// whole (`env_clear`) does so first, which would forget [`QUIET`].
pub(crate) fn quiet_gh(command: &mut Command) -> &mut Command {
    command.envs(QUIET).stdin(Stdio::null()).kill_on_drop(true)
}

/// How long `gh auth token` may take before rho takes it that `gh` gave no
/// token: a fetch then goes unsigned, as the wire's `ForgeFetchParams::gh`
/// says, and whether it holds a sign-in stays unknown.
//
// rho-ui's `TOKEN_DEADLINE`: it took 0.08 s there, so this only stops one
// that hangs.
pub(crate) const GH_TOKEN_DEADLINE: Duration = Duration::from_secs(10);

/// The variables whose token `gh` gives for every host but GitHub's own, so
/// they say nothing of a sign-in for one.
const ANY_HOST_TOKENS: [&str; 2] = ["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"];

/// Whether `gh`, a command that runs it quietly with no arguments yet,
/// holds a sign-in for `host` itself, [`ANY_HOST_TOKENS`] aside. It asks for
/// the token, which `gh` reads on this machine without asking the host, and
/// discards it unread.
///
/// # Errors
///
/// When `gh` didn't start, or didn't say within [`GH_TOKEN_DEADLINE`].
pub(crate) async fn holds_sign_in(mut gh: Command, host: &str) -> Result<bool, ReadError> {
    gh.args(["auth", "token"]).arg(format!("--hostname={host}"));
    for variable in ANY_HOST_TOKENS {
        gh.env_remove(variable);
    }
    match tokio::time::timeout(GH_TOKEN_DEADLINE, supervised_status(&mut gh)).await {
        Ok(Ok(status)) => Ok(status.success()),
        Ok(Err(error)) => Err(classify(Ended::Unstarted(&error))),
        Err(_) => Err(ReadError::Failed(format!(
            "gh didn't say whether it is signed in to {host} within {} s (GH_TOKEN_DEADLINE)",
            GH_TOKEN_DEADLINE.as_secs()
        ))),
    }
}

/// Where [`GhCli`] gets its program.
pub(crate) enum Sought<'a> {
    /// From the path the user set; `None` when no program is there.
    Set(Option<PathBuf>),
    /// By looking for this name.
    Named(&'a str),
}

/// The production [`Forge`]: `gh api graphql` on the daemon's machine, as
/// the account `gh` is signed in to for each host.
pub(crate) struct GhCli {
    program: ForgeProgram,
    /// The user's home, which a [`ForgeProgram::InHome`] is in.
    home: Option<PathBuf>,
    /// The `PATH` to look for `gh` on.
    path: Option<OsString>,
    /// The user's login shell, asked for `gh` when `path` lacks it: a daemon
    /// started from a desktop launcher or over ssh inherits a bare `PATH`.
    shell: Option<OsString>,
    /// mise's shims, tried when the login shell doesn't find it
    /// either: mise usually activates from an interactive shell's rc file,
    /// which neither a desktop session nor a non-interactive ssh `sh` reads.
    mise_shims: Option<PathBuf>,
    /// Whether `shell` ran past [`LOGIN_SHELL_DEADLINE`]: it is not asked
    /// again, as one that hung would hang again.
    shell_hung: AtomicBool,
    /// Where `gh` was found; forgotten when it no longer starts, so a later
    /// read looks again.
    found: Mutex<Option<PathBuf>>,
}

impl GhCli {
    /// The daemon's reader, running `program`: it looks for it in the daemon's own
    /// environment, asking the account's login shell, as the passwd
    /// database names it, when that environment names no `SHELL`. An
    /// auto-started daemon's never does (`daemon::spawn_env`). A `SHELL`
    /// it names wins: whoever started the daemon by hand chose it.
    pub(crate) fn for_daemon(program: ForgeProgram) -> Self {
        let cli = Self::new(program, |name| std::env::var_os(name));
        #[cfg(unix)]
        let cli = if cli.shell.is_some() {
            cli
        } else {
            match crate::daemon::login_account() {
                Ok(account) => cli.or_login_shell(account.shell.into()),
                Err(error) => {
                    tracing::warn!(
                        "pull request reads can't ask the login shell for gh: {error:#}"
                    );
                    cli
                }
            }
        };
        cli
    }

    /// This reader, asking `shell` for `gh` when its environment names no
    /// `SHELL`.
    #[cfg(unix)]
    fn or_login_shell(mut self, shell: OsString) -> Self {
        self.shell.get_or_insert(shell);
        self
    }

    /// A reader that looks for `program` in the environment `var` reads, by
    /// name: its `PATH`, `SHELL`, `HOME`, and the variables
    /// [`mise_shims_dir`] reads. An empty variable counts as unset.
    pub(crate) fn new(program: ForgeProgram, var: impl Fn(&str) -> Option<OsString>) -> Self {
        let var = |name: &str| var(name).filter(|value| !value.is_empty());
        Self {
            program,
            home: crate::paths::home_dir_from_env(var),
            path: var("PATH"),
            shell: var("SHELL"),
            mise_shims: mise_shims_dir(&var),
            shell_hung: AtomicBool::new(false),
            found: Mutex::new(None),
        }
    }

    /// Where its program is, and how it was found: where the user set it, or
    /// for a name on the `PATH`, else where the login shell finds it, else
    /// among mise's shims. rho-ui finds its own `gh` the same way, and
    /// `rho/forge/status` says how.
    pub(crate) async fn find(&self) -> Option<(PathBuf, GhFoundBy)> {
        let name = match self.sought() {
            Sought::Set(set) => return set.map(|gh| (gh, GhFoundBy::Setting)),
            Sought::Named(name) => name,
        };
        if let Some(gh) = self.on_path(name) {
            return Some((gh, GhFoundBy::Path));
        }
        let shell = self.shell.as_ref();
        if let Some(shell) = shell.filter(|_| !self.shell_hung.load(Ordering::Relaxed)) {
            match tokio::time::timeout(LOGIN_SHELL_DEADLINE, login_shell_finds(shell, name, None))
                .await
            {
                Ok(Some(gh)) => return Some((gh, GhFoundBy::LoginShell)),
                Ok(None) => {}
                Err(_) => {
                    self.shell_hung.store(true, Ordering::Relaxed);
                    tracing::warn!(
                        shell = %Path::new(shell).display(),
                        "the login shell didn't say where gh is within {} s (LOGIN_SHELL_DEADLINE), so pull request reads stop asking it until the daemon restarts",
                        LOGIN_SHELL_DEADLINE.as_secs()
                    );
                }
            }
        }
        self.among_mise(name).map(|gh| (gh, GhFoundBy::Mise))
    }

    /// The program at the path the user set, or the name to look for.
    pub(crate) fn sought(&self) -> Sought<'_> {
        let set = match &self.program {
            ForgeProgram::Named(name) => return Sought::Named(name),
            ForgeProgram::At(path) => Some(path.clone()),
            ForgeProgram::InHome(rest) => self.home.as_ref().map(|home| home.join(rest)),
        };
        Sought::Set(set.filter(|gh| is_executable_file(gh)))
    }

    /// The program `name` on the `PATH`, [`Self::find`]'s first place.
    pub(crate) fn on_path(&self, name: &str) -> Option<PathBuf> {
        find_on(name, self.path.as_deref())
    }

    /// The program `name` among mise's shims, [`Self::find`]'s last place.
    pub(crate) fn among_mise(&self, name: &str) -> Option<PathBuf> {
        let shim = self.mise_shims.as_ref()?.join(name);
        // Windows names a program without its extension.
        let shim = match shim.extension() {
            Some(_) => shim,
            None => shim.with_extension(std::env::consts::EXE_EXTENSION),
        };
        is_executable_file(&shim).then_some(shim)
    }

    /// Where `gh` is, found once and then remembered.
    async fn program(&self) -> Option<PathBuf> {
        let remembered = self
            .found
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if remembered.is_some() {
            return remembered;
        }
        let (found, _) = self.find().await?;
        *self.found.lock().unwrap_or_else(PoisonError::into_inner) = Some(found.clone());
        Some(found)
    }

    /// What `run` answers, given where `gh` is. When it isn't there any
    /// more, as after an upgrade moved it, the next call looks again.
    async fn with_program<T, Run>(&self, run: impl FnOnce(PathBuf) -> Run) -> Result<T, ReadError>
    where
        Run: Future<Output = Result<T, ReadError>>,
    {
        let Some(gh) = self.program().await else {
            return Err(ReadError::NotInstalled(match self.sought() {
                Sought::Set(_) => format!("there is no program at {}", self.program),
                Sought::Named(name) => format!(
                    "{name} is not on the daemon's PATH, nor found by its login shell or among mise's shims"
                ),
            }));
        };
        let answer = run(gh).await;
        if matches!(answer, Err(ReadError::NotInstalled(_))) {
            *self.found.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
        answer
    }
}

/// Asks `host` what `plan` asks through the program `gh`.
async fn read_through(gh: PathBuf, host: &str, plan: &FetchPlan) -> Result<Batch, ReadError> {
    let query = gh_query::query(plan);
    let mut command = Command::new(&gh);
    quiet_gh(&mut command)
        .args(["api", "graphql", "--hostname", host, "-f"])
        .arg(format!("query={query}"));
    let output = supervised_output(&mut command)
        .await
        .map_err(|error| classify(Ended::Unstarted(&error)))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.stdout.trim_ascii().is_empty() && stderr.trim().is_empty() {
        return Err(ReadError::Failed(gh_failure(&output.stderr, output.status)));
    }
    // `gh` exits 1 when part of the query failed, as when a repository
    // isn't found, yet prints the rest of the answer: its status says
    // nothing the answer doesn't.
    gh_query::parse(plan, &output.stdout, &stderr)
}

impl Forge for GhCli {
    fn read<'a>(
        &'a self,
        host: &'a str,
        plan: &'a FetchPlan,
    ) -> Pin<Box<dyn Future<Output = Result<Batch, ReadError>> + Send + 'a>> {
        Box::pin(async move {
            let read = self.with_program(|gh| read_through(gh, host, plan));
            match tokio::time::timeout(DEADLINE, read).await {
                Ok(read) => read,
                Err(_) => {
                    let seconds = DEADLINE.as_secs();
                    Err(ReadError::Failed(format!(
                        "gh didn't answer within {seconds} s"
                    )))
                }
            }
        })
    }

    fn signed_in<'a>(
        &'a self,
        host: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, ReadError>> + Send + 'a>> {
        Box::pin(self.with_program(move |gh| {
            let mut command = Command::new(gh);
            quiet_gh(&mut command);
            holds_sign_in(command, host)
        }))
    }
}

/// The folder mise keeps its shims in, as mise's own `mise-util/src/env.rs`
/// resolves it: `MISE_SHIMS_DIR`; else `shims` in `MISE_DATA_DIR`; else in
/// `mise` in `XDG_DATA_HOME`, which defaults to `~/.local/share`, or on
/// Windows to `LOCALAPPDATA`, else `~/AppData/Local`. A `shims_dir` set in
/// mise's config file goes unread. `var` reads a variable, empty as unset.
/// A relative folder, which mise refuses, finds nothing: it would resolve
/// against the daemon's working directory, as relative `PATH` entries would.
fn mise_shims_dir(var: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let shims = if let Some(shims) = var("MISE_SHIMS_DIR") {
        PathBuf::from(shims)
    } else if let Some(data) = var("MISE_DATA_DIR") {
        PathBuf::from(data).join("shims")
    } else {
        default_mise_data(var)?.join("shims")
    };
    shims.is_absolute().then_some(shims)
}

/// mise's data folder when `MISE_DATA_DIR` is unset: `mise` in the XDG data
/// home, or its default, as [`mise_shims_dir`] describes.
fn default_mise_data(var: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let data_home = match var("XDG_DATA_HOME") {
        Some(dir) => PathBuf::from(dir),
        None if cfg!(windows) => match var("LOCALAPPDATA") {
            Some(dir) => PathBuf::from(dir),
            None => crate::paths::home_dir_from_env(var)?
                .join("AppData")
                .join("Local"),
        },
        None => crate::paths::home_dir_from_env(var)?
            .join(".local")
            .join("share"),
    };
    Some(data_home.join("mise"))
}

/// Where the login shell `shell` finds `name`, a
/// [`ForgeProgram::Named`]'s: its last line, after whatever
/// its login files print, if that is an absolute path to a program (an
/// alias or function prints something else). Unix only, as `$SHELL` is. It
/// runs with `environment`, or the daemon's own when `None`, in a process
/// tree of its own, killed once it ends or the caller stops waiting, so
/// nothing its login files start outlives it.
pub(crate) async fn login_shell_finds(
    shell: &OsStr,
    name: &str,
    environment: Option<&ClientEnvironment>,
) -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let mut command = Command::new(shell);
    if let Some(environment) = environment {
        command.env_clear().envs(environment.iter());
    }
    command
        .args(["-l", "-c"])
        .arg(format!("command -v {name}"))
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = supervised_output(&mut command).await.ok()?;
    let line = output
        .stdout
        .split(|&byte| byte == b'\n')
        .rfind(|line| !line.trim_ascii().is_empty())?;
    let gh = PathBuf::from(std::str::from_utf8(line).ok()?.trim());
    (gh.is_absolute() && is_executable_file(&gh)).then_some(gh)
}

#[cfg(test)]
#[path = "gh_tests.rs"]
mod tests;
