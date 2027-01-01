//! What the manager keeps of one process.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio::sync::{mpsc, Notify};

use super::{handover::SilenceNotice, types::terminal, Chunk, ProcessRole, State};
use crate::app::lost_work::Got;
use rho_other_agents::cli_runtime::child_termination::ProcessTree;

pub(super) type SharedRecord = Arc<Mutex<Record>>;

pub(super) struct RetainedChunk {
    pub(super) chunk: Chunk,
    pub(super) byte_cost: usize,
}

/// Independent of `told`: a helper can disappear before a save, or still
/// hold the result when a saved conversation is reopened.
enum ResultCustody {
    Local,
    #[cfg(unix)]
    HelperHeld,
    #[cfg(unix)]
    HelperReleasedOrGone,
}

pub(super) struct Record {
    pub(super) id: String,
    custody: ResultCustody,
    pub(super) command: String,
    pub(super) title: Option<String>,
    pub(super) state: State,
    pub(super) started: Instant,
    /// When the process exited; its output can end later, at `completed`.
    pub(super) exited_at: Option<Instant>,
    pub(super) completed: Option<Instant>,
    pub(super) last_output_at: Option<Instant>,
    pub(super) chunks: VecDeque<RetainedChunk>,
    pub(super) bytes: usize,
    pub(super) next: u64,
    pub(super) exit_code: Option<i32>,
    /// The signal that ended it, on Unix.
    pub(super) signal: Option<i32>,
    pub(super) detail: Option<String>,
    pub(super) stop: Option<mpsc::UnboundedSender<Duration>>,
    /// The agent, a person or a host asked for its stop, not the shutdown
    /// of its session.
    pub(super) stop_asked: bool,
    pub(super) tree: Option<Arc<ProcessTree>>,
    pub(super) notify: Arc<Notify>,
    pub(super) observed: bool,
    pub(super) got: Got,
    /// The saved conversation has the exit: a daemon that ends now owes the
    /// agent nothing of it.
    pub(super) told: bool,
    /// Agent stops waiting to answer with the exit, which holds it back from
    /// every other delivery.
    pub(super) exit_claims: usize,
    /// The cursor up to which polls returned all output.
    pub(super) read_to: u64,
    /// Task or service; a task may also hold the prompt cache warm while live.
    pub(super) role: ProcessRole,
    /// The tool call that started it, when one did.
    pub(super) started_by: Option<String>,
    pub(super) silence: SilenceNotice,
    /// What the agent must know of all of the output, told with its end.
    pub(super) note: Option<String>,
}

impl Record {
    /// A process that is about to start, in `role`.
    pub(super) fn new(id: String, command: String, role: ProcessRole) -> Self {
        Self {
            id,
            custody: ResultCustody::Local,
            command,
            title: None,
            state: State::Starting,
            started: Instant::now(),
            exited_at: None,
            completed: None,
            last_output_at: None,
            chunks: VecDeque::new(),
            bytes: 0,
            next: 0,
            exit_code: None,
            signal: None,
            detail: None,
            stop: None,
            stop_asked: false,
            tree: None,
            notify: Arc::new(Notify::new()),
            observed: false,
            got: Got::NotYet,
            told: false,
            exit_claims: 0,
            read_to: 0,
            role,
            started_by: None,
            silence: SilenceNotice::Off,
            note: None,
        }
    }

    #[cfg(unix)]
    pub(super) fn bind_helper(&mut self) {
        self.custody = ResultCustody::HelperHeld;
    }

    #[cfg(unix)]
    pub(super) fn helper_released_or_gone(&mut self) {
        self.custody = ResultCustody::HelperReleasedOrGone;
        self.notify.notify_waiters();
    }

    pub(super) fn is_helper_backed(&self) -> bool {
        !matches!(self.custody, ResultCustody::Local)
    }

    pub(super) fn needs_helper_release(&self) -> bool {
        match self.custody {
            ResultCustody::Local => false,
            #[cfg(unix)]
            ResultCustody::HelperHeld => true,
            #[cfg(unix)]
            ResultCustody::HelperReleasedOrGone => false,
        }
    }

    /// An unsaved helper exit must outlive its output. Keeping `next`
    /// lets polls report the gap even after all chunks have expired.
    pub(super) fn evict(&mut self) -> bool {
        if self.is_helper_backed() && !self.told {
            self.chunks = VecDeque::new();
            self.bytes = 0;
            return false;
        }
        true
    }

    /// Finished, with a result not yet delivered to the parent (as a
    /// notification or through an agent poll). Drives both automatic delivery
    /// and the host rail row.
    pub(super) fn result_pending(&self) -> bool {
        terminal(self.state) && !self.observed && self.exit_claims == 0
    }

    /// Runs on, and the agent is to hear that it prints nothing. A stop that
    /// waits for the end comes first.
    pub(super) fn silence_due(&self) -> bool {
        !terminal(self.state) && self.silence == SilenceNotice::Due && self.exit_claims == 0
    }

    /// Has something the agent is to be told: its end, or that it is silent.
    pub(super) fn news_pending(&self) -> bool {
        self.result_pending() || self.silence_due()
    }

    /// The agent itself was answered with the exit, or its model took the
    /// notification, so nothing else tells it while the session stays
    /// loaded.
    pub(super) fn mark_answered(&mut self) {
        self.observed = true;
        self.got = self.got.max(Got::AsAnswer);
    }

    /// Notes that a stop of the running process is asked for, and returns
    /// where to send it.
    pub(super) fn ask_stop(&mut self) -> Result<mpsc::UnboundedSender<Duration>, String> {
        if terminal(self.state) {
            return Err("process has exited".into());
        }
        let stop = self.stop.clone().ok_or("process is starting")?;
        self.stop_asked = true;
        Ok(stop)
    }

    /// Live, or finished with its result not yet delivered: a host rail row.
    pub(super) fn on_rail(&self) -> bool {
        !terminal(self.state) || self.result_pending()
    }

    /// How long the process ran, or has run so far.
    pub(super) fn run_time(&self) -> Duration {
        let end = if terminal(self.state) {
            self.exited_at.or(self.completed)
        } else {
            None
        };
        end.unwrap_or_else(Instant::now)
            .saturating_duration_since(self.started)
    }

    pub(super) fn host_timing(&self) -> (u64, Option<u64>) {
        if terminal(self.state) {
            (self.run_time().as_secs(), None)
        } else {
            (
                self.started.elapsed().as_secs(),
                self.last_output_at.map(|at| at.elapsed().as_secs()),
            )
        }
    }
}
