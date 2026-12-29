//! Installs Rho's own copy of `claude-agent-acp`, for a person who has none
//! on their `PATH` (`rho/runtime/install`).
//!
//! npm installs the package into a folder beside the one lookups read
//! ([`crate::paths::claude_adapter_dir`]), and only a copy that ran there is
//! renamed into it, so an install cut short is never found as an adapter.
//! The copy is an npm prefix of its own: nothing of the user's global npm
//! changes, and neither a prefix they cannot write nor one missing from
//! their `PATH` matters.

use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use rho_sdk::CancellationToken;
use thiserror::Error;
use tokio::process::{ChildStderr, Command};

use super::executable::{program_in, ADAPTER_PROGRAM, CLI, PACKAGE};
use crate::{
    ambient::Ambient,
    cli_runtime::{CliExecutable, CliExecutableError, OwnedChild, StderrTail},
};

const NPM: &str = "npm";

/// How long npm may take.
//
// Tripwire: npm downloads 205 MB for adapter 0.119.0 (its cache after an
// install into an empty one, npm 11.20.0 on Linux, 2026-12-21), which took
// 5 s here. An hour still fits it at 0.46 Mbit/s, and frees an install npm
// hung.
const INSTALL_DEADLINE: Duration = Duration::from_secs(60 * 60);

/// How long the adapter may take to say its version.
//
// Tripwire: it took 0.3 s here. `auth::PROBE_TIMEOUT` gives the same command
// 10 s, for a cold start; this also fits a virus scanner reading a copy of
// 394 MB before its first run, as a wrong timeout costs a whole download.
const CHECK_DEADLINE: Duration = Duration::from_secs(60);

/// How long a program's stderr is still read once it exited.
//
// Tripwire, as `update_unattended::PIPE_DRAIN_AFTER_EXIT`: what it printed is
// in the pipe by then, at most 64 KiB; only a process it left running keeps
// the pipe open.
const PIPE_DRAIN_AFTER_EXIT: Duration = Duration::from_secs(1);

/// Begins the name of the folder an install works in, beside the final one.
const WORK_PREFIX: &str = ".claude-agent-acp-";

/// Why an install failed, for a person; the end of what the program printed
/// is apart ([`Self::output`]), as a log must not hold it.
#[derive(Debug, Error)]
pub enum InstallError {
    #[error("npm was not found on the login PATH")]
    NpmMissing,
    #[error("npm could not install {PACKAGE}: {why}")]
    Npm { why: String, output: String },
    #[error("npm installed {PACKAGE}, but {ADAPTER_PROGRAM} does not run: it ended with {status}")]
    DoesNotRun {
        status: std::process::ExitStatus,
        output: String,
    },
    #[error("could not start {program}: {source}")]
    Start {
        program: &'static str,
        source: io::Error,
    },
    #[error("could not run {program}: {source}")]
    Invocation {
        program: &'static str,
        source: CliExecutableError,
    },
    #[error("could not write rho's folder for {ADAPTER_PROGRAM}: {0}")]
    Folder(#[from] io::Error),
    #[error("{program} ran past its limit of {} s, so rho stopped it", limit.as_secs())]
    TimedOut {
        program: &'static str,
        limit: Duration,
    },
    #[error("the daemon is stopping, so it stopped the install; ask again once it runs")]
    Stopped,
}

impl InstallError {
    /// The end of what the program that failed printed, if any did.
    pub fn output(&self) -> Option<&str> {
        match self {
            Self::Npm { output, .. } | Self::DoesNotRun { output, .. } => {
                Some(output.as_str()).filter(|output| !output.is_empty())
            }
            Self::NpmMissing
            | Self::Start { .. }
            | Self::Invocation { .. }
            | Self::Folder(_)
            | Self::TimedOut { .. }
            | Self::Stopped => None,
        }
    }
}

/// Whether `environment` finds the npm an install runs.
pub fn has_npm(environment: &Ambient) -> bool {
    npm_in(environment).is_some()
}

fn npm_in(environment: &Ambient) -> Option<CliExecutable> {
    CliExecutable::resolve_in(NPM, environment.path().as_deref())
}

/// Installs the adapter in `rho_home` with the npm of `environment`, the
/// machine's login, unless the copy there already runs. Only one may run at
/// a time for a `rho_home`: it deletes what earlier ones left. Once `stop`
/// is cancelled it kills what it started and fails, leaving the folder it
/// worked in to the next install rather than holding up a stopping daemon.
pub async fn install(
    rho_home: &Path,
    environment: &Ambient,
    stop: &CancellationToken,
) -> Result<(), InstallError> {
    let run = Run { environment, stop };
    // The daemon's rho home is a verbatim path on Windows, `\\?\C:\...`. npm
    // is not known to take one as its `--prefix`, and `cmd.exe`, which runs
    // the `.cmd` scripts of npm and the adapter, refuses one as a working
    // directory where `std` does not strip it. So both get the plain path.
    let rho_home = crate::paths::without_verbatim_prefix(rho_home.to_owned());
    let installed = crate::paths::claude_adapter_dir(&rho_home);
    let runtimes = installed
        .parent()
        .expect("the adapter's folder is in `runtimes`");
    let keep = if crate::executable::is_executable_file(&program_in(&installed)) {
        match run.check(&installed).await {
            Ok(()) => true,
            // Broken, as after a Node.js upgrade it cannot run on: replace it.
            Err(
                InstallError::DoesNotRun { .. }
                | InstallError::Start { .. }
                | InstallError::TimedOut { .. },
            ) => false,
            Err(error) => return Err(error),
        }
    } else {
        false
    };
    std::fs::create_dir_all(runtimes)?;
    discard(leftovers(runtimes)?, stop).await;
    if keep {
        return Ok(());
    }
    let work = tempfile::Builder::new()
        .prefix(WORK_PREFIX)
        .tempdir_in(runtimes)?
        .keep();
    let result = replace(&run, &work, &installed).await;
    discard(vec![work], stop).await;
    result
}

/// Installs a new copy in the folder `work`, and once it ran there, moves it
/// to `installed` in place of the one there, if any.
async fn replace(run: &Run<'_>, work: &Path, installed: &Path) -> Result<(), InstallError> {
    let staged = work.join("new");
    std::fs::create_dir(&staged)?;
    run.npm_install(&staged).await?;
    run.check(&staged).await?;
    match std::fs::rename(installed, work.join("old")) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    std::fs::rename(&staged, installed)?;
    Ok(())
}

/// How an install runs its programs.
struct Run<'a> {
    environment: &'a Ambient,
    stop: &'a CancellationToken,
}

impl Run<'_> {
    async fn npm_install(&self, prefix: &Path) -> Result<(), InstallError> {
        let npm = npm_in(self.environment).ok_or(InstallError::NpmMissing)?;
        let args = [
            "install".as_ref(),
            "-g".as_ref(),
            "--prefix".as_ref(),
            prefix.as_os_str(),
            PACKAGE.as_ref(),
        ];
        let mut command = npm
            .try_command(args)
            .map_err(|source| InstallError::Invocation {
                program: NPM,
                source,
            })?;
        // Empty, so no project's `.npmrc` or tool versions apply.
        command.current_dir(prefix);
        let (status, output) = self.run(NPM, INSTALL_DEADLINE, command).await?;
        if status.success() {
            return Ok(());
        }
        let why = match npm_error_code(&output) {
            Some(code) => format!("it failed with {code}"),
            None => format!("it ended with {status}"),
        };
        Err(InstallError::Npm { why, output })
    }

    /// Checks that the adapter in the npm prefix `prefix` starts, by the
    /// version of the Claude CLI it bundles.
    async fn check(&self, prefix: &Path) -> Result<(), InstallError> {
        let mut command = CliExecutable::from_path(program_in(prefix))
            .try_command([CLI, "--version"])
            .map_err(|source| InstallError::Invocation {
                program: ADAPTER_PROGRAM,
                source,
            })?;
        command.current_dir(prefix);
        let (status, output) = self.run(ADAPTER_PROGRAM, CHECK_DEADLINE, command).await?;
        if status.success() {
            Ok(())
        } else {
            Err(InstallError::DoesNotRun { status, output })
        }
    }

    /// Runs `command` to its end, with nothing on its stdin, answering the
    /// end of its stderr, where npm and Node.js say what failed. Kills it,
    /// with all it started, past `limit` or once the install is stopped.
    async fn run(
        &self,
        program: &'static str,
        limit: Duration,
        mut command: Command,
    ) -> Result<(std::process::ExitStatus, String), InstallError> {
        self.environment.apply_full(&mut command);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let start = |source| InstallError::Start { program, source };
        let mut child = OwnedChild::spawn(command).map_err(start)?;
        let stderr = child.stderr();
        let mut tail = StderrTail::default();
        let ended = tokio::select! {
            biased;
            () = self.stop.cancelled() => Err(InstallError::Stopped),
            () = tokio::time::sleep(limit) => Err(InstallError::TimedOut { program, limit }),
            status = wait_reading(&mut child, stderr, &mut tail) => status.map_err(start),
        };
        match ended {
            Ok(status) => Ok((status, tail.finish())),
            Err(error) => {
                child.terminate().await;
                Err(error)
            }
        }
    }
}

/// Waits for `child` to exit, reading its `stderr` into `tail` until then
/// and for [`PIPE_DRAIN_AFTER_EXIT`] after, as a process it left running can
/// hold the pipe open.
async fn wait_reading(
    child: &mut OwnedChild,
    stderr: Option<ChildStderr>,
    tail: &mut StderrTail,
) -> io::Result<std::process::ExitStatus> {
    let mut reading = std::pin::pin!(tail.read(stderr));
    let mut read = false;
    let status = loop {
        tokio::select! {
            status = child.wait() => break status,
            () = &mut reading, if !read => read = true,
        }
    };
    if !read {
        let _ = tokio::time::timeout(PIPE_DRAIN_AFTER_EXIT, reading).await;
    }
    status
}

/// The code npm names its failure by, such as `EACCES`: its first line,
/// `npm error code EACCES`, or `npm ERR! code EACCES` before npm 10.
fn npm_error_code(output: &str) -> Option<&str> {
    output.lines().find_map(|line| {
        line.strip_prefix("npm error code ")
            .or_else(|| line.strip_prefix("npm ERR! code "))
            .map(str::trim)
    })
}

/// The folders in `runtimes` that installs cut short worked in.
fn leftovers(runtimes: &Path) -> io::Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(runtimes)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(WORK_PREFIX) {
            folders.push(entry.path());
        }
    }
    Ok(folders)
}

/// Deletes `folders`, of up to hundreds of megabytes each, or gives up once
/// `stop` is cancelled. One that cannot be deleted is left to the next
/// install: no lookup reads it, and no install works in it again.
async fn discard(folders: Vec<PathBuf>, stop: &CancellationToken) {
    if folders.is_empty() || stop.is_cancelled() {
        return;
    }
    let (done, deleted) = tokio::sync::oneshot::channel();
    // A thread of its own: the runtime waits for its blocking threads when
    // the daemon exits, however long a slow disk takes.
    let started = std::thread::Builder::new()
        .name("rho-install-cleanup".to_owned())
        .spawn(move || {
            for folder in folders {
                if let Err(error) = std::fs::remove_dir_all(&folder) {
                    tracing::warn!(target: "rho_coding_agent::claude_runtime::install", folder = %folder.display(), %error, "could not delete what an install left");
                }
            }
            let _ = done.send(());
        });
    if let Err(error) = started {
        tracing::warn!(target: "rho_coding_agent::claude_runtime::install", %error, "could not start deleting what an install left");
    }
    tokio::select! {
        () = stop.cancelled() => {}
        // An error is a thread that did not start.
        _ = deleted => {}
    }
}

#[cfg(all(any(test, feature = "test-support"), unix))]
#[path = "install_test_support.rs"]
pub mod test_support;

#[cfg(all(test, unix))]
#[path = "install_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
#[path = "install_windows_tests.rs"]
mod windows_tests;
