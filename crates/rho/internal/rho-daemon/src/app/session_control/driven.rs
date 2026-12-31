//! The sessions each holder started or prompted, on any machine, which its
//! session cap counts while their turns run (`SessionControl::admit`).
//!
//! A start takes its slot before it is sent and gives it back if it fails,
//! so a holder's starts run side by side and two cannot both take the last
//! slot. Sessions that no longer run are dropped in the background, and
//! for a holder at its cap before it is refused. A prune checks what ran after
//! it looked, and leaves alone a session started since, whose new turn it may
//! have missed.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, PoisonError,
    },
};

use super::Holder;
use rho_sessions::app::session_address::Addressed;

/// Every holder's driven sessions.
#[derive(Debug, Default)]
pub(super) struct Driven {
    holders: HashMap<Holder, Held>,
    /// How many sessions were added, ever: each addition's mark.
    added: u64,
}

#[derive(Debug, Default)]
struct Held {
    /// Each session whose turn started, with the mark of its last start.
    sessions: HashMap<Addressed, u64>,
    /// The starts under way, `None` for a session that has no id yet.
    starting: Vec<Option<Addressed>>,
}

/// What [`Driven::seen`] saw, for [`Driven::prune`].
#[derive(Debug)]
pub(super) struct Seen {
    added: u64,
    pub(super) sessions: HashSet<Addressed>,
}

impl Held {
    fn has(&self, session: &Addressed) -> bool {
        self.sessions.contains_key(session)
            || self.starting.iter().flatten().any(|it| it == session)
    }

    fn count(&self) -> usize {
        let known: HashSet<_> = self
            .starting
            .iter()
            .flatten()
            .chain(self.sessions.keys())
            .collect();
        known.len() + self.starting.iter().filter(|it| it.is_none()).count()
    }
}

impl Driven {
    /// Takes a slot of `holder`'s for a turn on `session`, `None` for a new
    /// one, until [`Self::finish`]. A session it drives already takes no
    /// other.
    ///
    /// # Errors
    ///
    /// How many slots it would have, when that is more than `limit`.
    pub(super) fn start(
        &mut self,
        holder: &Holder,
        session: Option<&Addressed>,
        limit: Option<u32>,
    ) -> Result<(), u32> {
        let held = self.holders.entry(holder.clone()).or_default();
        if !session.is_some_and(|session| held.has(session)) {
            let asked = u32::try_from(held.count() + 1).unwrap_or(u32::MAX);
            if limit.is_some_and(|limit| asked > limit) {
                self.drop_if_empty(holder);
                return Err(asked);
            }
        }
        held.starting.push(session.cloned());
        Ok(())
    }

    /// Ends the start that took its slot for `session`, and counts
    /// `started`, the session whose turn it started, if it did.
    pub(super) fn finish(
        &mut self,
        holder: &Holder,
        session: Option<&Addressed>,
        started: Option<Addressed>,
    ) {
        let held = self.holders.entry(holder.clone()).or_default();
        if let Some(at) = held.starting.iter().position(|it| it.as_ref() == session) {
            held.starting.swap_remove(at);
        }
        if let Some(started) = started {
            self.added += 1;
            held.sessions.insert(started, self.added);
        }
        self.drop_if_empty(holder);
    }

    /// The sessions of `holder`, or of every holder, as they are now.
    pub(super) fn seen(&self, holder: Option<&Holder>) -> Seen {
        let of = self
            .holders
            .iter()
            .filter(|(it, _)| holder.is_none_or(|holder| *it == holder));
        Seen {
            added: self.added,
            sessions: of
                .flat_map(|(_, held)| held.sessions.keys().cloned())
                .collect(),
        }
    }

    /// Drops the `seen` sessions that `running`, which was read after they
    /// were seen, lacks, but for those started since, and every holder left
    /// with none.
    pub(super) fn prune(&mut self, seen: &Seen, running: &HashSet<Addressed>) {
        self.holders.retain(|_, held| {
            held.sessions.retain(|session, added| {
                *added > seen.added || running.contains(session) || !seen.sessions.contains(session)
            });
            held.count() > 0
        });
    }

    fn drop_if_empty(&mut self, holder: &Holder) {
        if self
            .holders
            .get(holder)
            .is_some_and(|held| held.count() == 0)
        {
            self.holders.remove(holder);
        }
    }

    /// How many sessions each holder has counted.
    #[cfg(test)]
    pub(super) fn counts(&self) -> HashMap<Holder, usize> {
        let counts = self.holders.iter();
        counts
            .map(|(holder, held)| (holder.clone(), held.count()))
            .collect()
    }
}

/// A turn the session cap let start, which holds its slot until dropped.
pub(super) struct Admitted<'a> {
    pub(super) driven: &'a Mutex<Driven>,
    pub(super) holder: Holder,
    pub(super) session: Option<Addressed>,
    /// The session whose turn started, once it has.
    pub(super) started: Option<Addressed>,
    /// Keeps the holder's other messages to the session from starting a turn.
    pub(super) _alone: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Drop for Admitted<'_> {
    fn drop(&mut self) {
        self.driven
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .finish(&self.holder, self.session.as_ref(), self.started.take());
    }
}

/// A background prune running, until dropped
/// (`SessionControl::prune_ended`), however its task ends.
pub(super) struct Pruning(pub(super) &'static AtomicBool);

impl Drop for Pruning {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(test)]
#[path = "driven_tests.rs"]
mod tests;
