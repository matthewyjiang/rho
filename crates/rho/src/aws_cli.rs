//! Runs the AWS CLI for Bedrock's AWS login, as `credential_command` runs a
//! custom host's command: no shell, no terminal, empty input, and a process
//! group of its own that is killed at the deadline or once nobody waits.
//!
//! The CLI gets the whole environment of whoever signs in, unlike a
//! credential command: which profile, config files, proxy and credential
//! helper it uses all come from there.

use std::sync::{Arc, LazyLock};

use futures_util::future::BoxFuture;
use rho_providers::auth::aws_cli::{
    register_aws_cli, AwsCli, AwsCliError, AwsCliOutput, AwsCliRun,
};
use tokio::{
    process::Command,
    sync::{mpsc, watch},
};

use crate::{
    client_variables::ClientVariables,
    credential_command::{run_within, RunFailure, RunLimits},
    executable::find_on,
    session_environment::Ambient,
};

/// The most standard output a run may print; credentials take a few KiB.
const OUTPUT_MAX_BYTES: usize = 64 << 10;
/// How much of the end of its error output is looked at for an expired SSO
/// session, which the CLI says last.
const STDERR_TAIL_BYTES: usize = 16 << 10;

/// Has the providers run the AWS CLI through this process.
pub(crate) fn register() {
    register_aws_cli(Arc::new(InstalledAwsCli));
}

static RUNS: LazyLock<Runs> = LazyLock::new(Runs::default);

/// Ends every run, waits until what they started is killed, and refuses new
/// ones. For a daemon about to re-execute itself: that drops no task still
/// under way, such as a session's title, so its `aws` would outlive it.
pub(crate) async fn stop_all() {
    RUNS.stop().await;
}

/// The runs under way, so all of them can be ended at once.
#[derive(Default)]
struct Runs(watch::Sender<RunsState>);

#[derive(Default)]
struct RunsState {
    under_way: usize,
    stopping: bool,
}

impl Runs {
    /// Counts a run until the answer is dropped. `None` once stopping.
    fn begin(&self) -> Option<UnderWay<'_>> {
        self.0
            .send_if_modified(|state| {
                state.under_way += usize::from(!state.stopping);
                !state.stopping
            })
            .then(|| UnderWay(self))
    }

    async fn stop(&self) {
        self.0.send_modify(|state| state.stopping = true);
        // Never fails: `self` holds the sender.
        let _ = self
            .0
            .subscribe()
            .wait_for(|state| state.under_way == 0)
            .await;
    }

    async fn stopping(&self) {
        let _ = self.0.subscribe().wait_for(|state| state.stopping).await;
    }
}

struct UnderWay<'a>(&'a Runs);

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        self.0 .0.send_modify(|state| state.under_way -= 1);
    }
}

/// The `aws` on the `PATH` of whoever signs in.
struct InstalledAwsCli;

impl AwsCli for InstalledAwsCli {
    fn run(&self, run: AwsCliRun) -> BoxFuture<'static, Result<AwsCliOutput, AwsCliError>> {
        Box::pin(run_among(run, &RUNS))
    }
}

/// [`run_once`] as one of `runs`, which can end it.
async fn run_among(run: AwsCliRun, runs: &Runs) -> Result<AwsCliOutput, AwsCliError> {
    let stopped = || AwsCliError::NotRun("rho is restarting".into());
    // Held until the run is dropped, which kills what it started.
    let _under_way = runs.begin().ok_or_else(stopped)?;
    tokio::select! {
        ended = run_once(run) => ended,
        () = runs.stopping() => Err(stopped()),
    }
}

async fn run_once(run: AwsCliRun) -> Result<AwsCliOutput, AwsCliError> {
    let AwsCliRun {
        arguments,
        environment,
        deadline,
        lines,
    } = run;
    let environment = environment.map_or(Ambient::ThisProcess, |variables| {
        Ambient::Client(Arc::new(variables.into_iter().collect::<ClientVariables>()))
    });
    let program = find_on("aws", environment.path().as_deref()).ok_or(AwsCliError::NotFound)?;
    let mut command = Command::new(program);
    environment.apply_full(&mut command);
    command.args(arguments);
    let mut lines = lines.map(Lines::new);
    let printed = |piece: &[u8]| {
        if let Some(lines) = &mut lines {
            lines.feed(piece);
        }
    };
    let limits = RunLimits {
        deadline,
        output_max_bytes: OUTPUT_MAX_BYTES,
    };
    match run_within(command, limits, STDERR_TAIL_BYTES, printed).await {
        Ok(output) => Ok(AwsCliOutput::new(
            output.status.code(),
            output.stdout,
            &output.stderr,
        )),
        Err(RunFailure::Io(error)) => Err(AwsCliError::NotRun(error.to_string())),
        Err(RunFailure::TooLong) => Err(AwsCliError::TooLong(OUTPUT_MAX_BYTES)),
        Err(RunFailure::TimedOut) => Err(AwsCliError::TimedOut(deadline)),
    }
}

/// Splits what a run prints into lines and sends each once it is whole, the
/// last one when the run ends.
struct Lines {
    sender: mpsc::UnboundedSender<String>,
    unfinished: Vec<u8>,
}

impl Lines {
    fn new(sender: mpsc::UnboundedSender<String>) -> Self {
        Self {
            sender,
            unfinished: Vec::new(),
        }
    }

    fn feed(&mut self, piece: &[u8]) {
        self.unfinished.extend_from_slice(piece);
        while let Some(end) = self.unfinished.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.unfinished.drain(..=end).collect();
            self.send(&line[..end]);
        }
    }

    fn send(&self, line: &[u8]) {
        // Fails once the login stopped reading, having its prompt.
        let _ = self.sender.send(String::from_utf8_lossy(line).into_owned());
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        if !self.unfinished.is_empty() {
            self.send(&self.unfinished);
        }
    }
}

#[cfg(all(test, unix))]
#[path = "aws_cli_tests.rs"]
mod tests;
