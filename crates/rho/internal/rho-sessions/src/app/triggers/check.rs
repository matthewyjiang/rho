//! Running a trigger's check: the command a person or an agent gave it, as
//! the `bash` tool runs one, with the environment of the user's login shell.

use std::{path::Path, process::Output, time::Duration};

use rho_sdk::{ProcessEnvironment, ProcessExecution, ProcessOutputLimits};
use rho_tools::{apply_process_environment, program_command, shell_invocation};

use rho_host_process::supervised_command::{supervised_output_capped, CappedError, OutputCaps};

/// How long a check may run: a minute, the shortest time between two runs,
/// so a check that hangs never waits behind itself.
pub(super) const DEADLINE: Duration = Duration::from_secs(60);

/// The most a check may print. Rho reads all of it to remember its lines, so
/// this only stops a command that never ends: 2,000 lines, the most it is
/// sure to remember, of 2 KB each.
const PRINTS: usize = 4 * 1024 * 1024;

/// How much of the end of a failed check's errors is kept, for its last line.
const ERRORS: usize = 2 * 1024;

/// `command` as a check runs it, in `folder` with `environment`: what an
/// agent's permissions decide about, and what [`run`] takes.
pub(super) fn execution(
    command: &str,
    folder: &Path,
    environment: ProcessEnvironment,
) -> ProcessExecution {
    ProcessExecution::new(
        folder,
        shell_invocation(command),
        environment,
        ProcessOutputLimits::new(PRINTS, Some(DEADLINE)),
    )
}

/// What `check` prints.
///
/// # Errors
///
/// Why it failed, in a line: it did not start, exited with an error, ran
/// past [`DEADLINE`], or printed more than [`PRINTS`].
pub(super) async fn run(check: &ProcessExecution) -> Result<String, String> {
    let invocation = check.invocation();
    let mut shell = program_command(invocation.executable_path(), check);
    shell
        .args(invocation.arguments())
        .args(invocation.shell_command())
        .current_dir(check.working_directory())
        .kill_on_drop(true);
    apply_process_environment(&mut shell, check.environment())?;
    let caps = OutputCaps {
        stdout: PRINTS,
        stderr_tail: ERRORS,
    };
    let run = supervised_output_capped(&mut shell, Vec::new(), caps);
    match tokio::time::timeout(DEADLINE, run).await {
        Ok(Ok(output)) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        Ok(Ok(output)) => Err(failure(&output)),
        Ok(Err(CappedError::Io(error))) => Err(format!("could not run it: {error}")),
        Ok(Err(CappedError::TooLong)) => {
            Err(format!("it printed more than {} MiB", PRINTS / 1024 / 1024))
        }
        Err(_) => Err(format!("it ran longer than {} seconds", DEADLINE.as_secs())),
    }
}

/// How a check that exited with an error did, with the last line it wrote.
fn failure(output: &Output) -> String {
    let errors = String::from_utf8_lossy(&output.stderr);
    let last = errors.lines().map(str::trim).rfind(|line| !line.is_empty());
    match last {
        Some(line) => format!("{}: {line}", output.status),
        None => output.status.to_string(),
    }
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
