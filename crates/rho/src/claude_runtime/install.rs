//! Installs Rho's own copy of `claude-agent-acp`, for a person who has none
//! on their `PATH` (`rho/runtime/install`).
//!
//! npm installs the package into a folder beside the one lookups read
//! ([`crate::paths::claude_adapter_dir`]), and only a copy that ran there is
//! renamed into it, so an install cut short is never found as an adapter.
//! The copy is an npm prefix of its own: nothing of the user's global npm
//! changes, and neither a prefix they cannot write nor one missing from
//! their `PATH` matters.

use std::{io, path::Path, process::Stdio, time::Duration};

use rho_sdk::CancellationToken;
use thiserror::Error;
use tokio::{process::Command, time::Instant};

use super::executable::{program_in, ADAPTER_PROGRAM, CLI, PACKAGE};
use crate::{
    cli_runtime::{CliExecutable, CliExecutableError, OwnedChild, StderrTail},
    session_environment::Ambient,
};

/// How long an install may take, the check that the adapter runs included.
//
// Tripwire: npm downloads 205 MB for adapter 0.119.0 (its cache after an
// install into an empty one, npm 11.20.0 on Linux, 2026-12-21), which took
// 5 s here. An hour still fits it at 0.46 Mbit/s, and frees an install npm
// hung.
const INSTALL_DEADLINE: Duration = Duration::from_secs(60 * 60);

/// Begins the name of the folder an install works in, beside the final one.
const WORK_PREFIX: &str = ".claude-agent-acp-";

/// Why an install failed, for a person; the end of what the program printed
/// is apart ([`Self::output`]), as a log must not hold it.
#[derive(Debug, Error)]
pub(crate) enum InstallError {
    #[error(
        "Node.js must be installed on this machine first: npm was not found on the login PATH"
    )]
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
    #[error("it ran past INSTALL_DEADLINE ({} min), so rho stopped it", INSTALL_DEADLINE.as_secs() / 60)]
    TimedOut,
    #[error("the daemon is stopping, so it stopped the install; ask again once it runs")]
    Stopped,
}

impl InstallError {
    /// The end of what the program that failed printed, if any did.
    pub(crate) fn output(&self) -> Option<&str> {
        match self {
            Self::Npm { output, .. } | Self::DoesNotRun { output, .. } => {
                Some(output.as_str()).filter(|output| !output.is_empty())
            }
            Self::NpmMissing
            | Self::Start { .. }
            | Self::Invocation { .. }
            | Self::Folder(_)
            | Self::TimedOut
            | Self::Stopped => None,
        }
    }
}

/// Installs the adapter in `rho_home` with the npm of `environment`, the
/// machine's login, unless the copy there already runs. Only one may run at
/// a time for a `rho_home`: it deletes what earlier ones left. Once `stop`
/// is cancelled it kills what it started and fails.
pub(crate) async fn install(
    rho_home: &Path,
    environment: &Ambient,
    stop: &CancellationToken,
) -> Result<(), InstallError> {
    let run = Run {
        environment,
        stop,
        deadline: Instant::now() + INSTALL_DEADLINE,
    };
    let installed = crate::paths::claude_adapter_dir(rho_home);
    let runtimes = installed
        .parent()
        .expect("the adapter's folder is in `runtimes`")
        .to_owned();
    let work = blocking(move || {
        std::fs::create_dir_all(&runtimes)?;
        remove_leftovers(&runtimes)?;
        tempfile::Builder::new()
            .prefix(WORK_PREFIX)
            .tempdir_in(&runtimes)
    })
    .await?;
    let result = install_through(&run, work.path(), &installed).await;
    // Hundreds of megabytes when the install failed. One that cannot be
    // deleted now is deleted by the next install.
    let _ = blocking(move || work.close()).await;
    result
}

/// [`install`], preparing the copy in the folder `work`.
async fn install_through(run: &Run<'_>, work: &Path, installed: &Path) -> Result<(), InstallError> {
    if crate::executable::is_executable_file(&program_in(installed)) {
        match run.check(installed).await {
            // Broken, as after a Node.js upgrade it cannot run on: replace it.
            Err(InstallError::DoesNotRun { .. } | InstallError::Start { .. }) => {}
            answered => return answered,
        }
    }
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
    deadline: Instant,
}

impl Run<'_> {
    async fn npm_install(&self, prefix: &Path) -> Result<(), InstallError> {
        const PROGRAM: &str = "npm";
        let npm = CliExecutable::resolve_in(PROGRAM, self.environment.path().as_deref())
            .ok_or(InstallError::NpmMissing)?;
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
                program: PROGRAM,
                source,
            })?;
        // Empty, so no project's `.npmrc` or tool versions apply.
        command.current_dir(prefix);
        let (status, output) = self.run(PROGRAM, command).await?;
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
        let (status, output) = self.run(ADAPTER_PROGRAM, command).await?;
        if status.success() {
            Ok(())
        } else {
            Err(InstallError::DoesNotRun { status, output })
        }
    }

    /// Runs `command` to its end, with nothing on its stdin, answering the
    /// end of its stderr, where npm and Node.js say what failed. Kills it,
    /// with all it started, at the deadline or once the install is stopped.
    async fn run(
        &self,
        program: &'static str,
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
        let ended = tokio::select! {
            biased;
            () = self.stop.cancelled() => Err(InstallError::Stopped),
            () = tokio::time::sleep_until(self.deadline) => Err(InstallError::TimedOut),
            (status, output) = async {
                tokio::join!(child.wait(), StderrTail::capture(stderr))
            } => status
                .map(|status| (status, output.finish()))
                .map_err(start),
        };
        if ended.is_err() {
            child.terminate().await;
        }
        ended
    }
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

/// Deletes the folders in `runtimes` that installs cut short worked in.
fn remove_leftovers(runtimes: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(runtimes)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(WORK_PREFIX) {
            std::fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

/// Runs `work` on files off the runtime's threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)))
}

#[cfg(all(test, unix))]
#[path = "install_test_support.rs"]
pub(crate) mod test_support;

#[cfg(all(test, unix))]
#[path = "install_tests.rs"]
mod tests;
