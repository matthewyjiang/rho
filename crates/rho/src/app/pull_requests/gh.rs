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

use rho_protocol::{methods::FORGE_DEADLINE_SECS, ClientEnvironment, GhFoundBy};
use tokio::process::Command;

use super::{
    gh_query,
    model::{Batch, FetchPlan},
};
use crate::{
    executable::{find_on, is_executable_file},
    process_tree::supervised_output,
};

/// Reads pull requests from a forge host.
///
/// The PR service's poller is the only caller, and it makes one read at a
/// time, so implementors need not queue. Which one reads a host is
/// [`super::registry::ForgeRegistry`]'s to say. `GhCli` is the one
/// production implementor; tests script answers. An implementor answers
/// what it could read, with parts it couldn't (a missing repository, a PR
/// number with no PR) inside the [`Batch`], and returns [`ReadError`] only
/// when nothing in the query was answered.
pub(crate) trait Forge: Send + Sync {
    /// Asks `host`, such as `github.com`, what `plan` asks, in one query.
    fn read<'a>(
        &'a self,
        host: &'a str,
        plan: &'a FetchPlan,
    ) -> Pin<Box<dyn Future<Output = Result<Batch, ReadError>> + Send + 'a>>;
}

/// Why a read got no answer. Each holds the reason in the words of `gh`, the
/// OS or GitHub.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ReadError {
    /// There is no `gh` to run on the daemon's machine.
    #[error("{0}")]
    NotInstalled(String),
    /// The host refused `gh`'s token, or `gh` has none for it: signing in
    /// with `gh auth login --hostname <host>` would help.
    #[error("{0}")]
    SignedOut(String),
    /// Anything else: the network, the deadline, GitHub refusing the query.
    #[error("{0}")]
    Failed(String),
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

/// How long `gh` may take to answer before a read fails: a tripwire, not a
/// guess. rho-ui measured a batched PR query at 0.6 to 0.9 s, and the
/// dearest query the poller sends (25 full details) answered in 4.9 s on
/// 2026-11-22, a twelfth of this. It covers finding `gh` through the login
/// shell too. The daemon's `rho/forge/*` calls on `gh` have the same
/// ([`FORGE_DEADLINE_SECS`]), from the same receipt.
pub(crate) const DEADLINE: Duration = Duration::from_secs(FORGE_DEADLINE_SECS);

/// How long the login shell may take to say where `gh` is before a read
/// looks among mise's shims instead: the 30 s `daemon_host::machine` gives
/// the same shell, from its receipt (`zsh -l -c env` took 10 ms or less),
/// which catches a login file that waits for input or a home that hangs.
/// Half of [`DEADLINE`], so the read still reaches mise's step.
const LOGIN_SHELL_DEADLINE: Duration = Duration::from_secs(30);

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

/// The production [`Forge`]: `gh api graphql` on the daemon's machine, as
/// the account `gh` is signed in to for each host.
pub(crate) struct GhCli {
    /// The `PATH` to look for `gh` on.
    path: Option<OsString>,
    /// The user's login shell, asked for `gh` when `path` lacks it: a daemon
    /// started from a desktop launcher or over ssh inherits a bare `PATH`.
    shell: Option<OsString>,
    /// `gh` among mise's shims, tried when the login shell doesn't find it
    /// either: mise usually activates from an interactive shell's rc file,
    /// which neither a desktop session nor a non-interactive ssh `sh` reads.
    mise_gh: Option<PathBuf>,
    /// Whether `shell` ran past [`LOGIN_SHELL_DEADLINE`]: it is not asked
    /// again, as one that hung would hang again.
    shell_hung: AtomicBool,
    /// Where `gh` was found; forgotten when it no longer starts, so a later
    /// read looks again.
    found: Mutex<Option<PathBuf>>,
}

impl GhCli {
    /// The daemon's reader: it looks for `gh` in the daemon's own
    /// environment, asking the account's login shell, as the passwd
    /// database names it, when that environment names no `SHELL`. An
    /// auto-started daemon's never does (`daemon::spawn_env`). A `SHELL`
    /// it names wins: whoever started the daemon by hand chose it.
    pub(crate) fn for_daemon() -> Self {
        let cli = Self::new(|name| std::env::var_os(name));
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

    /// A reader that looks for `gh` in the environment `var` reads, by name:
    /// its `PATH`, `SHELL`, and the variables [`mise_shims_dir`] reads. An
    /// empty variable counts as unset.
    pub(crate) fn new(var: impl Fn(&str) -> Option<OsString>) -> Self {
        let var = |name: &str| var(name).filter(|value| !value.is_empty());
        Self {
            path: var("PATH"),
            shell: var("SHELL"),
            mise_gh: mise_shims_dir(&var).map(|shims| {
                shims
                    .join("gh")
                    .with_extension(std::env::consts::EXE_EXTENSION)
            }),
            shell_hung: AtomicBool::new(false),
            found: Mutex::new(None),
        }
    }

    /// Where `gh` is, and how it was found: on the `PATH`, else where the
    /// login shell finds it, else among mise's shims; never
    /// [`GhFoundBy::Setting`]. rho-ui finds its own `gh` the same way, and
    /// `rho/forge/status` says how.
    pub(crate) async fn find(&self) -> Option<(PathBuf, GhFoundBy)> {
        if let Some(gh) = self.on_path() {
            return Some((gh, GhFoundBy::Path));
        }
        let shell = self.shell.as_ref();
        if let Some(shell) = shell.filter(|_| !self.shell_hung.load(Ordering::Relaxed)) {
            match tokio::time::timeout(LOGIN_SHELL_DEADLINE, login_shell_gh(shell, None)).await {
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
        self.among_mise().map(|gh| (gh, GhFoundBy::Mise))
    }

    /// `gh` on the `PATH`, [`Self::find`]'s first place.
    pub(crate) fn on_path(&self) -> Option<PathBuf> {
        find_on("gh", self.path.as_deref())
    }

    /// `gh` among mise's shims, [`Self::find`]'s last place.
    pub(crate) fn among_mise(&self) -> Option<PathBuf> {
        self.mise_gh.clone().filter(|gh| is_executable_file(gh))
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

    async fn read_now(&self, host: &str, plan: &FetchPlan) -> Result<Batch, ReadError> {
        let Some(gh) = self.program().await else {
            return Err(ReadError::NotInstalled(
                "gh is not on the daemon's PATH, nor found by its login shell or among mise's shims"
                    .to_owned(),
            ));
        };
        let query = gh_query::query(plan);
        let mut command = Command::new(&gh);
        quiet_gh(&mut command)
            .args(["api", "graphql", "--hostname", host, "-f"])
            .arg(format!("query={query}"));
        let output = match supervised_output(&mut command).await {
            Ok(output) => output,
            Err(error) => {
                if error.kind() == io::ErrorKind::NotFound {
                    *self.found.lock().unwrap_or_else(PoisonError::into_inner) = None;
                }
                return Err(classify(Ended::Unstarted(&error)));
            }
        };
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.stdout.trim_ascii().is_empty() && stderr.trim().is_empty() {
            return Err(ReadError::Failed(gh_failure(&output.stderr, output.status)));
        }
        // `gh` exits 1 when part of the query failed, as when a repository
        // isn't found, yet prints the rest of the answer: its status says
        // nothing the answer doesn't.
        gh_query::parse(plan, &output.stdout, &stderr)
    }
}

impl Forge for GhCli {
    fn read<'a>(
        &'a self,
        host: &'a str,
        plan: &'a FetchPlan,
    ) -> Pin<Box<dyn Future<Output = Result<Batch, ReadError>> + Send + 'a>> {
        Box::pin(async move {
            match tokio::time::timeout(DEADLINE, self.read_now(host, plan)).await {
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

/// Where the login shell `shell` finds `gh`: its last line, after whatever
/// its login files print, if that is an absolute path to a program (an
/// alias or function prints something else). Unix only, as `$SHELL` is. It
/// runs with `environment`, or the daemon's own when `None`, in a process
/// tree of its own, killed once it ends or the caller stops waiting, so
/// nothing its login files start outlives it.
pub(crate) async fn login_shell_gh(
    shell: &OsStr,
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
        .args(["-l", "-c", "command -v gh"])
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
