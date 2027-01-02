//! Running one hook program.
//!
//! Spawn without a shell, write exactly one bounded JSON event to stdin, read
//! bounded stdout and stderr, enforce the timeout, and terminate the whole
//! process tree on the way out.

use std::time::Duration;

use rho_host_process::child_env::DAEMON_RUNTIME_ENV;
use rho_host_process::supervised_command::{supervised_output_head, HeadError, OutputCaps};
use rho_other_agents::{
    ambient::Ambient,
    cli_runtime::{StderrTail, MAX_STDERR_BYTES},
};

use super::{config::HookDefinition, protocol::MAX_DECISION_BYTES};

/// What running one hook program produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookRunOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    /// Trimmed tail of stderr, ellipsis-prefixed when the head was dropped.
    pub stderr: String,
    pub duration: Duration,
    /// Whether either stream hit its capture bound.
    pub truncated: bool,
}

impl HookRunOutput {
    pub fn succeeded(&self) -> bool {
        self.exit_code == Some(0)
    }

    /// Sanitized one-line stderr summary for diagnostics.
    pub fn stderr_summary(&self) -> String {
        self.stderr
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .unwrap_or_default()
            .to_owned()
    }
}

/// Why a hook program did not produce usable output.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HookRunError {
    #[error("timed out after {}", humantime::format_duration(*timeout))]
    TimedOut { timeout: Duration },
    #[error("could not start: {0}")]
    Spawn(String),
    #[error("failed while running: {0}")]
    Io(String),
    #[error("was cancelled before it finished")]
    Cancelled,
}

/// Runs `hook` with `event` on stdin, its environment taken from `environment`,
/// its session's (#1659).
///
/// Cancellation and timeout both kill the supervised tree before returning. A
/// process that left the tree, as a daemon does, is let be: what the hook
/// printed counts all the same, though that process still holds its output.
pub async fn run_hook(
    hook: &HookDefinition,
    event: &str,
    environment: &Ambient,
    cancellation: rho_sdk::CancellationToken,
) -> Result<HookRunOutput, HookRunError> {
    let started = std::time::Instant::now();
    let mut command = build_command(
        hook,
        environment,
        rho_host_process::child_env::rho_home().as_deref(),
    );
    // Of the decision, the first bytes matter: one that is too long is
    // rejected. Of the error output the closing lines do, and with more than
    // `StderrTail` keeps, it says that it cut some.
    let caps = OutputCaps {
        stdout: MAX_DECISION_BYTES + 1,
        stderr_tail: 2 * MAX_STDERR_BYTES,
    };
    let stop = async {
        tokio::select! {
            () = cancellation.cancelled() => HookRunError::Cancelled,
            () = tokio::time::sleep(hook.timeout()) => {
                HookRunError::TimedOut { timeout: hook.timeout() }
            }
        }
    };
    let output = supervised_output_head(&mut command, event.as_bytes(), caps, stop)
        .await
        .map_err(|error| match error {
            HeadError::Spawn(error) => HookRunError::Spawn(error.to_string()),
            HeadError::Io(error) => HookRunError::Io(error.to_string()),
            HeadError::Stopped(why) => why,
        })?;
    let mut stderr = StderrTail::default();
    stderr.push(&output.stderr);
    Ok(HookRunOutput {
        exit_code: output.status.code(),
        truncated: output.stdout.len() > MAX_DECISION_BYTES || stderr.elided(),
        stdout: output.stdout,
        stderr: stderr.finish(),
        duration: started.elapsed(),
    })
}

/// The command that runs `hook`, with exactly the environment the spawn
/// contract promises, read from `environment`, its session's (#1659), and
/// `rho_home` as the home of the daemon serving it.
///
/// Nothing else of `environment` reaches a hook: the child gets the documented
/// base set of [`rho_host_process::child_env`], which says where the session's daemon is
/// so a hook's `rho` reaches it, plus the names the hook allowlisted, so
/// provider credentials and unrelated secrets cannot reach a hook program by
/// accident. A name that is unset is simply absent from the child. A hook that
/// needs one must handle its absence; the runtime does not invent a value or
/// fail the spawn, because a missing optional token is a hook concern.
///
/// [`super::IN_HOOK_ENV`] is always set last, so an allowlist cannot override
/// it; it is Rho's own marker rather than an inherited value.
fn build_command(
    hook: &HookDefinition,
    environment: &Ambient,
    rho_home: Option<&std::path::Path>,
) -> tokio::process::Command {
    let argv = hook.command();
    let mut command = tokio::process::Command::new(hook.executable());
    command
        .args(&argv[1..])
        .current_dir(hook.working_directory())
        .kill_on_drop(true);
    rho_host_process::child_env::apply_base(&mut command, rho_home, |name| {
        environment.read_os(name)
    });
    // Before the client's `XDG_RUNTIME_DIR`, which may not be the daemon's.
    if let Some(dir) = environment.read_os(DAEMON_RUNTIME_ENV) {
        command.env(DAEMON_RUNTIME_ENV, dir);
    }
    for name in hook.env() {
        if let Some(value) = environment.read_os(name) {
            command.env(name, value);
        }
    }
    // Stops a hook that runs `rho` from re-entering the hooks that invoked it.
    command.env(super::IN_HOOK_ENV, "1");
    command
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod tests;
