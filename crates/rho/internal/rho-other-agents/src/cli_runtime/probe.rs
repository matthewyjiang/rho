//! Bounded child probes for external CLI binaries.
//!
//! Short timeout, capped stdout/stderr, and kill-on-timeout. Callers own
//! program-specific exit interpretation and output parsing.

use std::{io, time::Duration};

use rho_host_process::supervised_command::{supervised_output_capped, CappedError, OutputCaps};
use thiserror::Error;
use tokio::process::Command;

use super::{CliExecutable, CliExecutableError};
use crate::ambient::Ambient;

/// Most a probe may print to stdout, and how much of the end of its stderr is
/// kept.
pub const PROBE_OUTPUT_CAP_BYTES: usize = 64 * 1024;

/// Captured stdout/stderr from a bounded probe, including non-zero exits.
#[derive(Debug)]
pub struct BoundedOutput {
    pub status: std::process::ExitStatus,
    pub stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

impl BoundedOutput {
    pub(crate) fn stderr_lossy_trimmed(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_string()
    }
}

/// Failures from spawning or bounding a CLI probe. Callers wrap this with
/// program-specific labels and parse errors.
#[derive(Debug, Error)]
pub enum ProbeError {
    #[error("binary not found on PATH")]
    BinaryMissing,
    #[error("failed to run `{program}`: {source}")]
    Spawn {
        program: String,
        #[source]
        source: io::Error,
    },
    #[error("`{program}` timed out after {timeout:?}")]
    Timeout { program: String, timeout: Duration },
    #[error("`{program}` produced more than {cap} bytes of stdout")]
    OutputTooLarge { program: String, cap: usize },
    #[error("`{program}` cannot be invoked safely: {source}")]
    Invocation {
        program: String,
        #[source]
        source: CliExecutableError,
    },
}

impl ProbeError {
    #[cfg(all(test, unix))]
    pub(crate) fn is_binary_missing(&self) -> bool {
        matches!(self, Self::BinaryMissing)
    }
}

/// Run `executable` with `args` under the standard probe bounds.
pub(crate) async fn run_bounded_probe(
    executable: &CliExecutable,
    args: &[&str],
    timeout: Duration,
) -> Result<BoundedOutput, ProbeError> {
    run_bounded_probe_in(executable, args, timeout, &Ambient::ThisProcess).await
}

/// [`run_bounded_probe`], in `environment`'s whole environment: the one an
/// agent the probe asks about runs in.
pub(crate) async fn run_bounded_probe_in(
    executable: &CliExecutable,
    args: &[&str],
    timeout: Duration,
    environment: &Ambient,
) -> Result<BoundedOutput, ProbeError> {
    let program = executable.display();
    let command = executable
        .command_in(args.iter().copied(), environment)
        .map_err(|source| ProbeError::Invocation {
            program: program.clone(),
            source,
        })?;
    run_bounded_command_with_timeout(command, program, timeout).await
}

/// Run an already-built probe command with the standard bounds.
///
/// Production helpers build the command from a resolved [`CliExecutable`].
/// Tests inject a stable system shell (`/bin/sh -c …`) so they never exec a
/// freshly written file (which can race with `ETXTBSY` under parallel load).
pub async fn run_bounded_command_with_timeout(
    mut command: Command,
    program: String,
    timeout: Duration,
) -> Result<BoundedOutput, ProbeError> {
    command.kill_on_drop(true);
    let caps = OutputCaps {
        stdout: PROBE_OUTPUT_CAP_BYTES,
        stderr_tail: PROBE_OUTPUT_CAP_BYTES,
    };
    // Kills the whole process tree at the timeout too: an npm shim or an
    // adapter starts the real CLI as a child, which outlives a kill of the
    // shim alone.
    let run = supervised_output_capped(&mut command, Vec::new(), caps);
    match tokio::time::timeout(timeout, run).await {
        Ok(Ok(output)) => Ok(BoundedOutput {
            status: output.status,
            stdout: output.stdout,
            stderr: output.stderr,
        }),
        Ok(Err(CappedError::TooLong)) => Err(ProbeError::OutputTooLarge {
            program,
            cap: PROBE_OUTPUT_CAP_BYTES,
        }),
        Ok(Err(CappedError::Io(source))) if source.kind() == io::ErrorKind::NotFound => {
            Err(ProbeError::BinaryMissing)
        }
        Ok(Err(CappedError::Io(source))) => Err(ProbeError::Spawn { program, source }),
        Err(_) => Err(ProbeError::Timeout { program, timeout }),
    }
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
