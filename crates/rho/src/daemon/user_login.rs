//! The environment the user's login shell gives, which the daemon runs
//! programs for the user with: git, `gh`, forge adapters and installers. The
//! daemon's own may lack what the user's shell finds, as one started from a
//! desktop launcher does.

use std::{ffi::OsString, path::PathBuf, process::Stdio, time::Duration};

use rho_protocol::ClientEnvironment;
use tokio::sync::Mutex;

#[cfg(unix)]
use crate::process_tree::kill_group;
use crate::{caller_context, client_variables};

/// How long the login shell may take to print its environment.
//
// rho-ui gives its ssh setup, which runs the same `$SHELL -l -c env`, 30 s.
// Here `zsh -l -c env` took 10 ms or less (5 runs), and 2.1 s over a fresh
// ssh connection; 30 s catches a login profile that waits for input or a
// home directory that hangs.
pub(crate) const LOGIN_SHELL_DEADLINE: Duration = Duration::from_secs(30);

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

/// Where a login's environment comes from.
enum Environment {
    /// The user's login, as the passwd database names it, which sshd starts
    /// too: an auto-started daemon's environment has no `SHELL`. The lock
    /// keeps what its shell printed the first time a call needed it, until
    /// the daemon restarts or [`UserLogin::environment_finding`] reads it
    /// anew. A shell that failed fast is asked again; one that hung keeps
    /// its fallback, so no call waits on it twice.
    Login(Login, Mutex<Option<(ClientEnvironment, Origin)>>),
    /// No login, as on Windows or when the lookup failed: the daemon's own,
    /// [outside any session](outside_sessions).
    Daemon,
    /// A test's, standing for what a login shell printed.
    #[cfg(test)]
    Given(ClientEnvironment),
}

/// Where a login's environment came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The login shell printed it, so its `PATH` finds what a login's
    /// does.
    LoginShell,
    /// The login shell failed fast, and this is what it starts from, or
    /// there is no login and this is the daemon's own: a terminal may find
    /// programs this `PATH` doesn't, and the shell is asked again next time.
    Fallback,
    /// The login shell hung, and this is what it starts from until the
    /// daemon restarts: only [`UserLogin::environment_finding`] asks that
    /// shell again.
    Hung,
}

/// Where the user logs in, and with what.
#[derive(Clone)]
pub(crate) struct Login {
    pub(crate) home: PathBuf,
    pub(crate) shell: PathBuf,
    /// The `PATH` its shell starts from ([`standard_path`]), read once.
    pub(crate) path: String,
}

/// Why the login shell printed no environment.
enum ShellFailed {
    /// It ran past [`LOGIN_SHELL_DEADLINE`]: asking again would wait as long.
    Hung,
    Failed(String),
}

/// The user's login on this machine, and the environment its shell gives,
/// read once and kept.
pub(crate) struct UserLogin(Environment);

impl UserLogin {
    /// The login of the account this process runs as.
    pub(crate) fn of_this_account() -> Self {
        #[cfg(unix)]
        let login = match super::login_account() {
            Ok(account) => Some(Login {
                home: account.home,
                shell: account.shell,
                path: standard_path(),
            }),
            Err(error) => {
                tracing::warn!("found no login shell: {error:#}");
                None
            }
        };
        #[cfg(not(unix))]
        let login = None;
        Self::new(login)
    }

    /// [`Self::of_this_account`], one per process, for what runs programs
    /// for the user outside a daemon call, such as credential commands: its
    /// login shell is read once, when the first of them runs.
    pub(crate) fn of_this_process() -> std::sync::Arc<Self> {
        static LOGIN: std::sync::OnceLock<std::sync::Arc<UserLogin>> = std::sync::OnceLock::new();
        std::sync::Arc::clone(LOGIN.get_or_init(|| std::sync::Arc::new(Self::of_this_account())))
    }

    /// `login`, or with none this process's own environment, outside any
    /// session.
    pub(crate) fn new(login: Option<Login>) -> Self {
        Self(match login {
            Some(login) => Environment::Login(login, Mutex::default()),
            None => Environment::Daemon,
        })
    }

    /// One whose shell printed `environment`, for tests.
    #[cfg(test)]
    pub(crate) fn given(environment: ClientEnvironment) -> Self {
        Self(Environment::Given(environment))
    }

    /// Where the user logs in, if this process knows it.
    pub(crate) fn account(&self) -> Option<&Login> {
        match &self.0 {
            Environment::Login(login, _) => Some(login),
            _ => None,
        }
    }

    /// The environment a login shell starts with: what the user's login
    /// shell printed or, when it failed, what it would have started from.
    /// With no login shell, the daemon's own, outside any session. The
    /// `rho/fs/*`, `rho/git/*` and `rho/forge/*` calls run git and `gh` with
    /// it, so each is the one the user's shell would find.
    pub(crate) async fn environment(&self) -> ClientEnvironment {
        self.environment_and_origin().await.0
    }

    /// [`Self::environment`], and where it came from.
    pub(crate) async fn environment_and_origin(&self) -> (ClientEnvironment, Origin) {
        let (login, read) = match &self.0 {
            Environment::Login(login, read) => (login, read),
            Environment::Daemon => {
                return (
                    outside_sessions(ClientEnvironment::of_this_process()),
                    Origin::Fallback,
                )
            }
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
    pub(crate) async fn environment_finding(
        &self,
        finds: impl Fn(&ClientEnvironment) -> bool,
    ) -> (ClientEnvironment, Origin) {
        let Environment::Login(login, read) = &self.0 else {
            return self.environment_and_origin().await;
        };
        let kept = read.lock().await.clone();
        match kept {
            None => return self.environment_and_origin().await,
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

/// `environment` without what says which session a process is of, which the
/// daemon's own has when a command of one started it: a login is in none.
fn outside_sessions(environment: ClientEnvironment) -> ClientEnvironment {
    let of_session = |name: &str| {
        let context = caller_context::ENV_NAMES;
        let mut names = context.iter().chain([&caller_context::SESSION_ID_ENV]);
        names.any(|of_session| client_variables::same_name(name, of_session))
    };
    environment
        .into_iter()
        .filter(|(name, _)| !of_session(name))
        .collect()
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
pub(crate) fn starting_environment(login: &Login) -> ClientEnvironment {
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
#[path = "user_login_tests.rs"]
mod tests;
