//! The sessions each holder started or prompted, on any machine, which its
//! session cap counts while their turns run (`SessionControl::admit`).
//!
//! A holder's own admission drops its sessions that no longer run, under
//! its admission lock. Every other holder's are dropped in the background
//! ([`Driven::prune`]), so what a holder that never calls again leaves
//! behind, as a stdio server that exited, goes with the next clean-up. That
//! prune runs without their locks: it checks what ran after it looked, and
//! leaves alone a holder that added a session since, whose new turn it may
//! have missed.
//!
//! What runs is read from the daemon's whole job list, so [`admit`] asks for
//! it only when the record alone does not settle the cap, names a session on
//! another machine, or has grown enough to clean up.

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::{Mutex, MutexGuard, PoisonError},
};

use super::Holder;
use crate::app::mesh::addressed::Addressed;

/// How many recorded sessions are always left alone, so that a small record
/// does not double, and ask what runs, every few turns.
const CLEAN_UP_FROM: usize = 1_000;

/// What the cap says of one more turn of a holder's.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Admission {
    /// Admitted whatever runs, so nothing was asked.
    Unasked,
    /// Admitted by what runs.
    Asked,
    /// Past `limit`, with `asked` turns.
    Refused { limit: u32, asked: u32 },
}

/// Whether `holder` may start a turn on `adding`, or on a new session, with
/// at most `limit` of its sessions running. `running` tells which of the
/// sessions it is given run. The caller holds the holder's admission lock
/// until the turn's session is added.
pub(super) async fn admit<Running, E>(
    driven: &Mutex<Driven>,
    holder: &Holder,
    adding: Option<&Addressed>,
    limit: Option<u32>,
    running: impl FnOnce(HashSet<Addressed>) -> Running,
) -> Result<Admission, E>
where
    Running: Future<Output = Result<HashSet<Addressed>, E>>,
{
    let recorded = {
        let driven = lock(driven);
        if driven.settles(holder, limit) && !driven.needs_clean_up() {
            return Ok(Admission::Unasked);
        }
        driven.of(holder)
    };
    let running = running(recorded).await?;
    // The admission lock keeps the holder's own starts out of `running`'s
    // blind spot, so its ended sessions leave at once.
    let mine = lock(driven).keep_running(holder, &running);
    // A session whose turn already runs starts no new one: the daemon
    // refuses that prompt itself.
    let adds = adding.is_none_or(|session| !mine.contains(session));
    let asked = count(mine.len()).saturating_add(u32::from(adds));
    Ok(match limit.filter(|limit| adds && asked > *limit) {
        Some(limit) => Admission::Refused { limit, asked },
        None => Admission::Asked,
    })
}

fn count(sessions: usize) -> u32 {
    u32::try_from(sessions).unwrap_or(u32::MAX)
}

fn lock(driven: &Mutex<Driven>) -> MutexGuard<'_, Driven> {
    driven.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every holder's driven sessions.
#[derive(Debug, Default)]
pub(super) struct Driven {
    holders: HashMap<Holder, Held>,
    /// How many sessions the last clean-up left.
    left: usize,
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
    /// Whether `holder` may start one more turn whatever runs: it stays
    /// within `limit` even if all its recorded sessions run. A session is
    /// recorded as its turn starts and leaves only once it was seen not
    /// running, so what runs of the record is never more than the record.
    ///
    /// Never for a holder with a session on another machine: asking that
    /// machine what runs keeps a start from being sent to one that went
    /// quiet, where a daemon that is stopping would wait for its answer.
    fn settles(&self, holder: &Holder, limit: Option<u32>) -> bool {
        let Some(held) = self.holders.get(holder) else {
            return limit != Some(0);
        };
        limit.is_none_or(|limit| count(held.sessions.len()) < limit)
            && held
                .sessions
                .iter()
                .all(|session| matches!(session, Addressed::Here(_)))
    }

    /// Whether twice as many sessions are recorded as the last clean-up
    /// left, so the record stays in proportion to what runs.
    fn needs_clean_up(&self) -> bool {
        self.recorded() >= CLEAN_UP_FROM.max(self.left.saturating_mul(2))
    }

    fn recorded(&self) -> usize {
        self.holders.values().map(|held| held.sessions.len()).sum()
    }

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
        self.left = self.recorded();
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
        self.left = self.recorded();
    }

    /// How many holders have sessions counted.
    #[cfg(test)]
    pub(super) fn holders(&self) -> usize {
        self.holders.len()
    }
}

#[cfg(test)]
#[path = "driven_tests.rs"]
mod tests;
