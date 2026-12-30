//! The background work a daemon's end took from a session before its agent
//! heard how it ended, told to that agent once: processes (see
//! `app::lost_processes`), subagents (see `app::lost_subagents`) and workflows.
//!
//! The daemon keeps on disk which of a session's work its agent has yet to
//! be told of (see `daemon_host::sessions::background_history`). What an
//! earlier daemon left there waits in the session's [`LostInbox`], and goes
//! the way every result of a session's background work does (see
//! `app::boundary_sources`): the next turn, whoever starts it, takes it at
//! its first boundary. Only a restart may wake the session for a task,
//! a workflow or a subagent; after a crash or a stop the work is held.
//! Work leaves the disk once the conversation is saved with it (see [`ReadEnds`]),
//! so a daemon that ends before then tells it after all.
//!
//! A result still untold as this daemon unloads its idle session, as a
//! service's, waits here too, for the session's next turn.

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use super::{lost_processes::LostProcess, lost_subagents::LostSubagent};
use crate::{
    app::{subagent_manager::SubagentManager, triggers::TriggerInbox},
    session::settled_turn::TurnMark,
    tools::process::ProcessManager,
};

/// One piece of work its agent has yet to be told of.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LostWork {
    Process(LostProcess),
    Subagent(Box<LostSubagent>),
    Workflow {
        run: String,
        status: rho_protocol::BackgroundStatus,
        held: bool,
    },
}

impl LostWork {
    /// Whether its end would have woken the session.
    pub(crate) fn wakes(&self) -> bool {
        match self {
            Self::Process(process) => process.wakes(),
            Self::Subagent(subagent) => !subagent.held,
            Self::Workflow { held, .. } => !held,
        }
    }

    /// Whether `other` is about the same work.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Process(process), Self::Process(other)) => process.id == other.id,
            (Self::Subagent(subagent), Self::Subagent(other)) => subagent.run == other.run,
            (Self::Workflow { run, .. }, Self::Workflow { run: other, .. }) => run == other,
            (Self::Process(_) | Self::Subagent(_) | Self::Workflow { .. }, _) => false,
        }
    }

    pub(crate) fn set_held(&mut self, value: bool) {
        match self {
            Self::Process(process) => process.held = value,
            Self::Subagent(subagent) => subagent.held = value,
            Self::Workflow { held, .. } => *held = value,
        }
    }
}

/// How the agent got the end of a piece of its work, which then nothing else
/// tells it while the session stays loaded. Only ever raised: an end it has as a
/// notice it still has once a call answers with it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Got {
    NotYet,
    /// A call answered with it. A turn that is cut off may be saved without
    /// that answer, as one a script got.
    AsAnswer,
    /// A notice the conversation took.
    AsNotice,
}

/// A session's lost work until a turn takes it. Cheap to clone;
/// clones, and every load of the session, share them.
#[derive(Clone)]
pub(crate) struct LostInbox(Arc<Shared>);

/// Runs with the work the saved conversation has.
type OnTold = dyn Fn(&[LostWork]) + Send + Sync;

struct Shared {
    waiting: Mutex<Waiting>,
    /// Records that the saved conversation has these.
    told: Box<OnTold>,
}

#[derive(Default)]
struct Waiting {
    work: Vec<LostWork>,
    /// Those a turn read, until the conversation is saved with them.
    read: Vec<LostWork>,
}

impl LostInbox {
    /// `work` waits. `told` runs with those a turn read, once that is saved.
    pub(crate) fn new(
        work: Vec<LostWork>,
        told: impl Fn(&[LostWork]) + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Shared {
            waiting: Mutex::new(Waiting {
                work,
                read: Vec::new(),
            }),
            told: Box::new(told),
        }))
    }

    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        // Each change is one field write or one append.
        self.0
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether anything waits for the session's next turn.
    pub(crate) fn has_any(&self) -> bool {
        !self.waiting().work.is_empty()
    }

    /// Whether what waits wakes the idle session.
    pub(crate) fn has_waking(&self) -> bool {
        self.waiting().work.iter().any(LostWork::wakes)
    }

    /// Takes what waits, for a turn to read.
    pub(crate) fn take(&self) -> LostBatch {
        LostBatch(std::mem::take(&mut self.waiting().work))
    }

    /// `work` waits as well.
    pub(crate) fn add(&self, mut work: Vec<LostWork>) {
        self.waiting().work.append(&mut work);
    }

    /// The subagents that wait.
    pub(crate) fn subagents(&self) -> Vec<LostSubagent> {
        let waiting = self.waiting();
        let subagents = waiting.work.iter().filter_map(|work| match work {
            LostWork::Subagent(subagent) => Some((**subagent).clone()),
            LostWork::Process(_) | LostWork::Workflow { .. } => None,
        });
        subagents.collect()
    }

    /// Takes in what the runs of `subagents` wrote, for those that still
    /// wait.
    pub(crate) fn set_read(&self, subagents: Vec<LostSubagent>) {
        let mut waiting = self.waiting();
        for read in subagents {
            for work in &mut waiting.work {
                if let LostWork::Subagent(subagent) = work {
                    if subagent.run == read.run {
                        let held = subagent.held;
                        **subagent = LostSubagent {
                            held,
                            ..read.clone()
                        };
                    }
                }
            }
        }
    }

    /// Puts back what no turn read.
    pub(crate) fn restore(&self, batch: &mut LostBatch) {
        self.waiting().work.append(&mut batch.0);
    }

    /// A turn read them.
    pub(crate) fn commit(&self, batch: &mut LostBatch) {
        self.waiting().read.append(&mut batch.0);
    }

    /// Whether what waits is left for the session's next turn, waking nobody:
    /// a client asked that, the person is through with the session, or a turn
    /// ended without taking it.
    pub(crate) fn set_held(&self, held: bool) {
        for work in &mut self.waiting().work {
            work.set_held(held);
        }
    }

    /// The conversation was saved with what turns read so far.
    fn conversation_saved(&self) {
        let read = std::mem::take(&mut self.waiting().read);
        if !read.is_empty() {
            (self.0.told)(&read);
        }
    }
}

/// Where a session's agent reads how its background work ended, this daemon's
/// and an earlier one's, and its triggers' runs. A save of its conversation settles those it read, which
/// a later daemon then does not tell again. Settling them as the agent reads
/// them would lose those of a daemon that dies before the save.
#[derive(Clone)]
pub(crate) struct ReadEnds {
    pub(crate) processes: Option<ProcessManager>,
    pub(crate) subagents: Option<SubagentManager>,
    pub(crate) lost: Option<LostInbox>,
    pub(crate) triggers: Option<TriggerInbox>,
}

impl ReadEnds {
    /// Commit helper claims with the result. Only settle those exact IDs,
    /// not whatever happens to be pending by the time the append returns.
    pub(crate) fn save_with_processes(
        &self,
        turn: TurnMark,
        save: impl FnOnce(TurnMark) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        #[cfg(unix)]
        if let Some(processes) = &self.processes {
            let mut turn = turn;
            let ids = processes.pending_helper_results(turn.interrupted());
            turn.consumed_processes = ids.clone();
            save(turn)?;
            processes.helper_results_saved(&ids);
            return Ok(());
        }
        save(turn)
    }

    /// The conversation was saved with all the agent read so far.
    pub(crate) fn conversation_saved(&self) {
        if let Some(processes) = &self.processes {
            processes.conversation_saved();
        }
        if let Some(subagents) = &self.subagents {
            subagents.conversation_saved();
        }
        if let Some(lost) = &self.lost {
            lost.conversation_saved();
        }
        if let Some(triggers) = &self.triggers {
            triggers.conversation_saved();
        }
    }

    /// The conversation was saved with the notices it took, but maybe not
    /// with every answer its calls got. Those stay untold, so when the
    /// daemon ends or the idle session is unloaded before the next whole save,
    /// an end the agent may have is told again: told twice costs a few tokens,
    /// lost the work.
    pub(crate) fn notices_saved(&self) {
        if let Some(processes) = &self.processes {
            processes.notices_saved();
        }
        if let Some(subagents) = &self.subagents {
            subagents.notices_saved();
        }
        if let Some(lost) = &self.lost {
            lost.conversation_saved();
        }
        if let Some(triggers) = &self.triggers {
            triggers.conversation_saved();
        }
    }
}

impl fmt::Debug for LostInbox {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("LostInbox").finish_non_exhaustive()
    }
}

/// The lost work one turn takes at once.
#[derive(Debug, Default)]
pub(crate) struct LostBatch(Vec<LostWork>);

impl LostBatch {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn workflows(&self) -> impl Iterator<Item = (&str, rho_protocol::BackgroundStatus)> {
        self.0.iter().filter_map(|work| match work {
            LostWork::Workflow { run, status, .. } => Some((run.as_str(), *status)),
            LostWork::Process(_) | LostWork::Subagent(_) => None,
        })
    }

    pub(crate) fn processes(&self) -> Vec<&LostProcess> {
        let processes = self.0.iter().filter_map(|work| match work {
            LostWork::Process(process) => Some(process),
            LostWork::Subagent(_) | LostWork::Workflow { .. } => None,
        });
        processes.collect()
    }

    pub(crate) fn subagents(&self) -> Vec<&LostSubagent> {
        let subagents = self.0.iter().filter_map(|work| match work {
            LostWork::Subagent(subagent) => Some(&**subagent),
            LostWork::Process(_) | LostWork::Workflow { .. } => None,
        });
        subagents.collect()
    }
}

#[cfg(test)]
#[path = "lost_work_tests.rs"]
mod tests;
