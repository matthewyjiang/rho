//! The background work a daemon's end took from a session before its agent
//! heard how it ended, told to that agent once: processes (see
//! `app::lost_processes`) and subagents (see `app::lost_subagents`).
//!
//! The daemon keeps on disk which of a session's work its agent has yet to
//! be told of (see `daemon_host::sessions::background_history`). What an
//! earlier daemon left there waits in the session's [`LostInbox`], and goes
//! the way every result of a session's background work does (see
//! `app::boundary_sources`): the next turn takes it at its first boundary,
//! except that crash and stop results wait for a person's prompt. A clean
//! restart may wake the session for a task or subagent. Work leaves the
//! disk once the conversation is saved with it (see [`ReadEnds`]), so a
//! daemon that ends before then tells it after all.
//!
//! A result still untold as this daemon unloads its idle session, as a
//! service's, waits here too, for the session's next turn.

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use super::{lost_processes::LostProcess, lost_subagents::LostSubagent};
use crate::{app::subagent_manager::SubagentManager, tools::process::ProcessManager};

/// One piece of work its agent has yet to be told of.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LostWork {
    Process(LostProcess),
    Subagent(Box<LostSubagent>),
}

impl LostWork {
    /// Whether its end would have woken the session.
    pub(crate) fn wakes(&self) -> bool {
        match self {
            Self::Process(process) => process.wakes(),
            Self::Subagent(subagent) => !subagent.held,
        }
    }

    /// Whether `other` is about the same work.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Process(process), Self::Process(other)) => process.id == other.id,
            (Self::Subagent(subagent), Self::Subagent(other)) => subagent.run == other.run,
            (Self::Process(_), Self::Subagent(_)) | (Self::Subagent(_), Self::Process(_)) => false,
        }
    }

    fn set_held(&mut self, value: bool) {
        match self {
            Self::Process(process) => process.held = value,
            Self::Subagent(subagent) => subagent.held = value,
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
    deferred: Vec<LostWork>,
    /// Those a turn read, until the conversation is saved with them.
    read: Vec<LostWork>,
    may_wake: bool,
}

impl LostInbox {
    /// `work` waits, and wakes nothing before [`Self::set_may_wake`].
    /// `told` runs with those a turn read, once that is saved.
    pub(crate) fn new(
        work: Vec<LostWork>,
        told: impl Fn(&[LostWork]) + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Shared {
            waiting: Mutex::new(Waiting {
                work,
                deferred: Vec::new(),
                read: Vec::new(),
                may_wake: false,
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

    pub(crate) fn defer_until_prompt(&self, work: Vec<LostWork>) {
        self.waiting().deferred = work;
    }

    pub(crate) fn prompted(&self) {
        let mut waiting = self.waiting();
        let deferred = std::mem::take(&mut waiting.deferred);
        waiting.work.extend(deferred);
        waiting.may_wake = false;
    }

    /// Whether anything waits for the session's next turn.
    pub(crate) fn has_any(&self) -> bool {
        !self.waiting().work.is_empty()
    }

    /// Whether something waits whose end would have woken the session.
    pub(crate) fn has_waking(&self) -> bool {
        self.waiting().work.iter().any(LostWork::wakes)
    }

    /// Whether the session may be woken for what it lost: not one the
    /// person is through with.
    pub(crate) fn set_may_wake(&self, may_wake: bool) {
        self.waiting().may_wake = may_wake;
    }

    /// Whether what waits wakes the idle session.
    pub(crate) fn wakes(&self) -> bool {
        let waiting = self.waiting();
        waiting.may_wake && waiting.work.iter().any(LostWork::wakes)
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
        let subagents =
            waiting
                .work
                .iter()
                .chain(&waiting.deferred)
                .filter_map(|work| match work {
                    LostWork::Subagent(subagent) => Some((**subagent).clone()),
                    LostWork::Process(_) => None,
                });
        subagents.collect()
    }

    /// Takes in what the runs of `subagents` wrote, for those that still
    /// wait.
    pub(crate) fn set_read(&self, subagents: Vec<LostSubagent>) {
        let mut waiting = self.waiting();
        let Waiting { work, deferred, .. } = &mut *waiting;
        for read in subagents {
            for work in work.iter_mut().chain(deferred.iter_mut()) {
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

    /// Whether a client asked that the session's results wait for its next
    /// turn.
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

/// Where a session's agent reads how its background work ended: this daemon's
/// and an earlier one's. A save of its conversation settles those it read, which
/// a later daemon then does not tell again. Settling them as the agent reads
/// them would lose those of a daemon that dies before the save.
#[derive(Clone)]
pub(crate) struct ReadEnds {
    pub(crate) processes: Option<ProcessManager>,
    pub(crate) subagents: Option<SubagentManager>,
    pub(crate) lost: Option<LostInbox>,
}

impl ReadEnds {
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

    pub(crate) fn processes(&self) -> Vec<&LostProcess> {
        let processes = self.0.iter().filter_map(|work| match work {
            LostWork::Process(process) => Some(process),
            LostWork::Subagent(_) => None,
        });
        processes.collect()
    }

    pub(crate) fn subagents(&self) -> Vec<&LostSubagent> {
        let subagents = self.0.iter().filter_map(|work| match work {
            LostWork::Subagent(subagent) => Some(&**subagent),
            LostWork::Process(_) => None,
        });
        subagents.collect()
    }
}

#[cfg(test)]
#[path = "lost_work_tests.rs"]
mod tests;
