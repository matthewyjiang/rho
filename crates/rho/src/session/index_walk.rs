//! The walk over every saved session that a list of them all waits for, but
//! not for long: on a cold disk it takes minutes.
//!
//! One walk serves every list that asked before it began. A list whose walk
//! does not end in time answers from the rows as they are, and hears
//! ([`Late`]) if it lacked a session, or showed one that is gone.

use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

/// Told once the rows have a session an answer lacked, or no longer one it
/// showed though it was gone.
pub(crate) type Late = Arc<dyn Fn() + Send + Sync>;

/// How long a list waits for its walk.
pub(super) const ANSWER_WITHIN: Duration = Duration::from_secs(1);
/// A walk that got no further for this long no longer holds up the next.
const STALLED_AFTER: Duration = Duration::from_secs(30);
/// Walks at once, all but one of them stalled.
const MAX_WALKS: usize = 3;

pub(super) type Walk = Arc<dyn Fn(&Progress) -> anyhow::Result<()> + Send + Sync>;

/// When a walk last got further.
pub(super) struct Progress {
    began: Instant,
    millis: AtomicU64,
}

impl Progress {
    pub(super) fn new() -> Self {
        Self {
            began: Instant::now(),
            millis: AtomicU64::new(0),
        }
    }

    pub(super) fn made(&self) {
        let millis = u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.millis.store(millis, Ordering::Relaxed);
    }

    fn is_stalled(&self, after: Duration) -> bool {
        let last = Duration::from_millis(self.millis.load(Ordering::Relaxed));
        self.began.elapsed().saturating_sub(last) >= after
    }
}

/// What a list's rows were compared with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Waited {
    /// Every file, since the list asked.
    Whole,
    /// Not every file yet: [`Late`] tells the rest.
    InTime,
}

pub(super) struct Walks {
    state: Mutex<State>,
    /// Told whenever a list may have waited long enough.
    ended: Condvar,
    stalled_after: Duration,
}

/// Walks are numbered from 1 as they begin.
#[derive(Default)]
struct State {
    begun: u64,
    /// The last walk a list waits for, begun or not.
    wanted: u64,
    running: Vec<(u64, Arc<Progress>)>,
    /// The latest walk that ended, and why it failed if it did.
    ended: (u64, Option<String>),
    /// Whether the rows were ever compared with every file, by this process
    /// or one before it. Until then they can lack any number of sessions.
    compared: bool,
    /// Who answered without its walk, and the walk that covers it.
    owed: Option<(u64, Late)>,
}

impl Default for Walks {
    fn default() -> Self {
        Self::stalling_after(STALLED_AFTER)
    }
}

impl Walks {
    fn stalling_after(stalled_after: Duration) -> Self {
        Self {
            state: Mutex::default(),
            ended: Condvar::new(),
            stalled_after,
        }
    }

    /// Waits for a `walk` that began after this call, but no longer than
    /// `within` once a whole walk has ended for this index.
    pub(super) fn wait(
        self: &Arc<Self>,
        walk: &Walk,
        within: Duration,
        late: &Late,
    ) -> anyhow::Result<Waited> {
        let asked = Instant::now();
        let mut state = self.lock();
        let mine = state.begun + 1;
        state.wanted = mine;
        loop {
            if state.ended.0 >= mine {
                return match &state.ended.1 {
                    None => Ok(Waited::Whole),
                    Some(error) => Err(anyhow::anyhow!("{error}")),
                };
            }
            let left = within.saturating_sub(asked.elapsed());
            if state.begun < mine && self.may_begin(&state) {
                self.begin(&mut state, walk)?;
            }
            if state.compared && left.is_zero() {
                // Before the rows are read, so a change after that is told.
                state.owed = Some((mine, Arc::clone(late)));
                return Ok(Waited::InTime);
            }
            let look_again = if state.compared {
                left
            } else {
                self.stalled_after
            };
            state = self
                .ended
                .wait_timeout(state, look_again)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// The rows lacked a session, or had one that was gone, until now.
    pub(super) fn found_mislisted(&self) {
        let owed = self.lock().owed.as_ref().map(|(_, late)| Arc::clone(late));
        if let Some(late) = owed {
            late();
        }
    }

    pub(super) fn has_compared(&self) -> bool {
        self.lock().compared
    }

    /// The rows match every file as it was, by a walk or anything else.
    pub(super) fn compared_all(&self) {
        self.lock().compared = true;
        self.ended.notify_all();
    }

    #[cfg(test)]
    pub(super) fn is_idle(&self) -> bool {
        self.lock().running.is_empty()
    }

    fn may_begin(&self, state: &State) -> bool {
        state.running.len() < MAX_WALKS
            && state
                .running
                .iter()
                .all(|(_, progress)| progress.is_stalled(self.stalled_after))
    }

    fn begin(self: &Arc<Self>, state: &mut State, walk: &Walk) -> anyhow::Result<()> {
        let first = state.begin_next();
        let (walks, walk) = (Arc::clone(self), Arc::clone(walk));
        let spawned = std::thread::Builder::new()
            .name("session-walk".into())
            .spawn(move || {
                let mut next = Some(first);
                while let Some((number, progress)) = next {
                    let mut ending = Ending::of(&walks, number);
                    ending.failed = walk(&progress).err().map(|error| format!("{error:#}"));
                    drop(ending);
                    next = walks.begin_wanted();
                }
            });
        if let Err(error) = spawned {
            state.running.pop();
            state.begun -= 1;
            return Err(error.into());
        }
        Ok(())
    }

    /// Begins the walk that lists asked for during the last one. Those that
    /// answered without it are not here to begin it.
    fn begin_wanted(&self) -> Option<(u64, Arc<Progress>)> {
        let mut state = self.lock();
        (state.wanted > state.begun && self.may_begin(&state)).then(|| state.begin_next())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn begin_next(&mut self) -> (u64, Arc<Progress>) {
        self.begun += 1;
        let begun = (self.begun, Arc::new(Progress::new()));
        self.running.push(begun.clone());
        begun
    }
}

/// Records the end of a walk as it drops, so one that panics ends too.
struct Ending<'a> {
    walks: &'a Walks,
    number: u64,
    failed: Option<String>,
}

impl<'a> Ending<'a> {
    fn of(walks: &'a Walks, number: u64) -> Self {
        Self {
            walks,
            number,
            failed: Some("the walk over the saved sessions panicked".into()),
        }
    }
}

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        let mut state = self.walks.lock();
        state.running.retain(|(number, _)| *number != self.number);
        let failed = self.failed.take();
        if let Some(error) = &failed {
            tracing::warn!(error, "could not compare the session index with its files");
        } else {
            state.owed = state.owed.take().filter(|(walk, _)| *walk > self.number);
        }
        // One that stalled can end after its replacement.
        if self.number > state.ended.0 {
            state.ended = (self.number, failed);
        }
        self.walks.ended.notify_all();
    }
}

#[cfg(test)]
#[path = "index_walk_tests.rs"]
mod tests;
