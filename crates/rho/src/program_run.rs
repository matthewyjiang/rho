//! Runs a program for a credential it prints: a custom host's credential
//! command, or the AWS CLI. Its limits, its process group and its end are
//! the same for both.

use std::{process::Output, sync::LazyLock, time::Duration};

use tokio::{process::Command, sync::watch};

use rho_host_process::supervised_command::{supervised_output_streamed, CappedError, OutputCaps};

/// How long a program may run and how much of what it prints rho reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RunLimits {
    /// Past this, the program and everything it started are killed.
    pub(crate) deadline: Duration,
    /// One byte more of standard output kills it too.
    pub(crate) output_max_bytes: usize,
}

/// Why [`run_within`] has no output.
#[derive(Debug)]
pub(crate) enum RunFailure {
    Io(std::io::Error),
    TooLong,
    TimedOut,
    /// [`stop_all`] ended it, or let it not start.
    Restarting,
}

/// What [`RunFailure::Restarting`] says.
pub(crate) const RESTARTING: &str = "rho is restarting";

/// Runs `command` with empty input, in a process group of its own (a job on
/// Windows) that is killed whole when it passes `limits` or the caller stops
/// waiting. Keeps the last `stderr_tail` bytes of its error output, and
/// hands `on_printed` its standard output as it comes.
pub(crate) async fn run_within(
    command: Command,
    limits: RunLimits,
    stderr_tail: usize,
    on_printed: impl FnMut(&[u8]),
) -> Result<Output, RunFailure> {
    RUNS.run(command, limits, stderr_tail, on_printed).await
}

async fn run_alone(
    mut command: Command,
    limits: RunLimits,
    stderr_tail: usize,
    on_printed: impl FnMut(&[u8]),
) -> Result<Output, RunFailure> {
    command.kill_on_drop(true);
    let caps = OutputCaps {
        stdout: limits.output_max_bytes,
        stderr_tail,
    };
    let run = supervised_output_streamed(&mut command, Vec::new(), caps, on_printed);
    match tokio::time::timeout(limits.deadline, run).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(CappedError::Io(error))) => Err(RunFailure::Io(error)),
        Ok(Err(CappedError::TooLong)) => Err(RunFailure::TooLong),
        Err(_) => Err(RunFailure::TimedOut),
    }
}

static RUNS: LazyLock<Runs> = LazyLock::new(Runs::default);

/// Ends every run, waits until what they started is killed, and refuses new
/// ones. For a daemon about to re-execute itself: that drops no task still
/// under way, such as a session's title, so its program would outlive it.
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
    /// [`run_alone`] as one of these, which [`Self::stop`] can end.
    async fn run(
        &self,
        command: Command,
        limits: RunLimits,
        stderr_tail: usize,
        on_printed: impl FnMut(&[u8]),
    ) -> Result<Output, RunFailure> {
        // Held until the run is dropped, which kills what it started.
        let _under_way = self.begin().ok_or(RunFailure::Restarting)?;
        tokio::select! {
            ended = run_alone(command, limits, stderr_tail, on_printed) => ended,
            () = self.stopping() => Err(RunFailure::Restarting),
        }
    }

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

#[cfg(all(test, unix))]
#[path = "program_run_tests.rs"]
mod tests;
