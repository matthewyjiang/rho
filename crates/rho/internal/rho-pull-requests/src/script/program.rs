//! Adapter programs: one process for each call, in the user's home and with
//! no shell.

// NEXT_MAJOR(config): remove adapter programs with `[forges]`; an extension answers the same questions (#3528).

use std::process::ExitStatus;

use rho_protocol::forge_adapter::{read_failure, FailureKind, OrLater};
use serde::{de::IgnoredAny, Serialize};
use tokio::process::Command;

use super::call::{CallFailed, FailedAs, Ready, Verb, ANSWER_MAX_BYTES, CALL_DEADLINE};
use crate::forges::AdapterConfig;
use rho_host_process::supervised_command::{supervised_output_capped, CappedError, OutputCaps};
use rho_other_agents::ambient::Ambient;

/// How much of the end of an adapter's stderr rho keeps, to say why a call
/// that printed no JSON failed. Only its last line is shown.
const STDERR_TAIL_BYTES: usize = 16 << 10;

/// What one call printed and how it ended.
struct Ran {
    status: ExitStatus,
    stdout: Vec<u8>,
    /// The end of it.
    stderr: Vec<u8>,
}

/// The variables `config` names, with their values.
pub(super) fn variables(
    config: &AdapterConfig,
    environment: &Ambient,
) -> Result<Vec<(String, String)>, CallFailed> {
    let value_of = |(name, source): (&String, &String)| {
        let value = environment.read(source).ok_or_else(|| {
            let why = format!(
                "{source} isn't set in your login environment, and the adapter needs it as {name}. \
                 Set it in a file your login shell reads."
            );
            CallFailed::new(FailedAs::NoVariable, why)
        })?;
        Ok((name.clone(), value))
    };
    config.env_from_env.iter().map(value_of).collect()
}

/// What the program prints for `verb`.
pub(super) async fn answer(
    ready: &Ready<'_>,
    config: &AdapterConfig,
    verb: Verb,
    request: &impl Serialize,
) -> Result<Vec<u8>, CallFailed> {
    let ran = run(ready, config, verb, request).await?;
    match ran.refusal(verb) {
        Some(refused) => Err(refused),
        None => Ok(ran.stdout),
    }
}

/// Runs `verb` once, with `request` on its stdin alone.
async fn run(
    ready: &Ready<'_>,
    config: &AdapterConfig,
    verb: Verb,
    request: &impl Serialize,
) -> Result<Ran, CallFailed> {
    let input = serde_json::to_vec(request).map_err(|error| {
        CallFailed::new(
            FailedAs::NotStarted,
            format!("Couldn't write the request: {error}"),
        )
    })?;
    let mut command = Command::new(&ready.program);
    // First: it clears the environment.
    rho_host_process::child_env::apply_base(
        &mut command,
        rho_host_process::child_env::rho_home().as_deref(),
        |name| ready.environment.read_os(name),
    );
    command
        .envs(variables(config, &ready.environment)?)
        .args(&config.args)
        .arg(verb.word())
        .current_dir(&ready.home)
        .kill_on_drop(true);
    let caps = OutputCaps {
        stdout: ANSWER_MAX_BYTES,
        stderr_tail: STDERR_TAIL_BYTES,
    };
    let run = supervised_output_capped(&mut command, input, caps);
    match tokio::time::timeout(CALL_DEADLINE, run).await {
        Ok(Ok(output)) => Ok(Ran {
            status: output.status,
            stdout: output.stdout,
            stderr: output.stderr,
        }),
        Ok(Err(CappedError::Io(error))) => Err(CallFailed::new(
            FailedAs::NotStarted,
            format!("Couldn't run {}: {error}", ready.program.display()),
        )),
        Ok(Err(CappedError::TooLong)) => Err(CallFailed::new(
            FailedAs::BadAnswer,
            format!(
                "The adapter's {} answer is over {ANSWER_MAX_BYTES} bytes (ANSWER_MAX_BYTES), \
                 so rho stopped it.",
                verb.word()
            ),
        )),
        Err(_) => Err(CallFailed::timed_out(verb)),
    }
}

impl Ran {
    /// Why it holds no answer to read, if it doesn't. An error it printed
    /// is one also when it exited 0.
    fn refusal(&self, verb: Verb) -> Option<CallFailed> {
        if self.status.success() && self.is_json() {
            self.said()
        } else {
            Some(self.failure(verb))
        }
    }

    /// Why the call failed: the error it printed, else the last line of its
    /// stderr, else how it ended.
    fn failure(&self, verb: Verb) -> CallFailed {
        if let Some(said) = self.said() {
            return said;
        }
        let failed = |message| CallFailed::new(FailedAs::Failed, message);
        let stderr = String::from_utf8_lossy(&self.stderr);
        if let Some(line) = stderr.lines().map(str::trim).rfind(|line| !line.is_empty()) {
            return failed(line.to_owned());
        }
        let verb = verb.word();
        failed(match self.status.code() {
            Some(0) => format!("The adapter's {verb} printed no JSON."),
            Some(code) => {
                format!("The adapter's {verb} exited with status {code} and didn't say why.")
            }
            None => format!("The adapter's {verb} was stopped by a signal."),
        })
    }

    /// The error it printed in the format, if it did.
    fn said(&self) -> Option<CallFailed> {
        let error = read_failure(&self.stdout).ok()?.error;
        let kind = match error.kind {
            OrLater::Known(FailureKind::SignedOut) => FailedAs::SignedOut,
            OrLater::Known(FailureKind::NotFound) => FailedAs::NotFound,
            // `Failed`, and a kind a later rho knows.
            OrLater::Known(_) | OrLater::Later(_) => FailedAs::Failed,
        };
        Some(CallFailed::new(kind, error.message))
    }

    fn is_json(&self) -> bool {
        serde_json::from_slice::<IgnoredAny>(&self.stdout).is_ok()
    }
}
