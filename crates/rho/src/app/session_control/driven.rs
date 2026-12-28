//! The sessions each holder started or prompted, on any machine, which its
//! session cap counts while their turns run (`SessionControl::admit`).
//!
//! A holder's own admission drops its sessions that no longer run, under
//! its admission lock. Every other holder's are dropped in the background
//! ([`Driven::prune`]), so a holder that never calls again, as a stdio
//! server that exited, leaves nothing behind once its turns ended. That
//! prune runs without their locks: it checks what ran after it looked, and
//! leaves alone a holder that added a session since, whose new turn it may
//! have missed.

use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
};

use super::Holder;
use crate::app::mesh::addressed::Addressed;

/// Every holder's driven sessions.
#[derive(Debug, Default)]
pub(super) struct Driven {
    holders: HashMap<Holder, Held>,
    /// How many sessions were added, ever: each addition's mark.
    added: u64,
}

#[derive(Debug, Default)]
struct Held {
    sessions: HashSet<Addressed>,
    /// The mark of the holder's last addition.
    added: u64,
}

/// What [`Driven::others`] saw of one holder, for [`Driven::prune`].
#[derive(Debug)]
pub(super) struct Seen {
    holder: Holder,
    added: u64,
    pub(super) sessions: HashSet<Addressed>,
}

impl Driven {
    /// `holder`'s sessions.
    pub(super) fn of(&self, holder: &Holder) -> HashSet<Addressed> {
        self.holders
            .get(holder)
            .map(|held| held.sessions.clone())
            .unwrap_or_default()
    }

    /// Counts `session` as `holder`'s, once its turn started.
    pub(super) fn add(&mut self, holder: &Holder, session: Addressed) {
        self.added += 1;
        let held = self.holders.entry(holder.clone()).or_default();
        held.sessions.insert(session);
        held.added = self.added;
    }

    /// Keeps `holder`'s sessions that `running` holds, as its admission
    /// found them while holding its lock, and returns them.
    pub(super) fn keep_running(
        &mut self,
        holder: &Holder,
        running: &HashSet<Addressed>,
    ) -> HashSet<Addressed> {
        let Some(held) = self.holders.get_mut(holder) else {
            return HashSet::new();
        };
        held.sessions.retain(|session| running.contains(session));
        let kept = held.sessions.clone();
        if kept.is_empty() {
            self.holders.remove(holder);
        }
        kept
    }

    /// Every holder's sessions but `holder`'s, as they are now.
    pub(super) fn others(&self, holder: &Holder) -> Vec<Seen> {
        self.holders
            .iter()
            .filter(|(other, _)| *other != holder)
            .map(|(other, held)| Seen {
                holder: other.clone(),
                added: held.added,
                sessions: held.sessions.clone(),
            })
            .collect()
    }

    /// Drops each `seen` holder's sessions that `running`, which was read
    /// after they were seen, lacks, and every holder left with none, but
    /// for a holder that added a session since it was seen.
    pub(super) fn prune(&mut self, seen: Vec<Seen>, running: &HashSet<Addressed>) {
        for Seen { holder, added, .. } in seen {
            let Some(held) = self.holders.get_mut(&holder) else {
                continue;
            };
            if held.added != added {
                continue;
            }
            held.sessions.retain(|session| running.contains(session));
            if held.sessions.is_empty() {
                self.holders.remove(&holder);
            }
        }
    }

    /// How many holders have sessions counted.
    #[cfg(test)]
    pub(super) fn holders(&self) -> usize {
        self.holders.len()
    }
}

/// A prune of other holders' sessions running, until dropped
/// (`SessionControl::prune_others`), however its task ends.
pub(super) struct Pruning(pub(super) &'static AtomicBool);

impl Drop for Pruning {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(test)]
#[path = "driven_tests.rs"]
mod tests;
