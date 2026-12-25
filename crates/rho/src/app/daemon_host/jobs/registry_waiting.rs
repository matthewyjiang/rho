//! What waits for the person on a session's surfaces, kept on the job of its
//! turns so it outlives the session's load and the daemon, and every client
//! reads it from the job list (`JobSummary::waiting`).
//!
//! The session's surfaces say what waits (`tools/ui/waiting.rs`); the job
//! says what of it is new, from the ids it remembers. Only a new item moves
//! [`WaitingOnSurfaces::newest_at_ms`] and may send a push, so a surface
//! written again, a reload or a restart does neither.
//!
//! Any agent can mark what it likes, as often as it likes. Three rules hold
//! it back. A new item starts a grace period, which later ones join, so any
//! number shown together sends one push. Once one was sent, no other is
//! until the person came back to the session ([`WaitingOnSurfaces::person_came`]),
//! so ids that change every turn send none either. One that reached no device
//! holds back none, but is not sent again: only the next new item tries. And
//! a job remembers [`REMEMBERED`] items, so its record stays small, and is
//! written only when something in it changed.

use rho_protocol::JobWaiting;
use serde::{Deserialize, Serialize};

use super::{persist, seen::turns_of, JobRegistry};
use crate::{
    app::{
        daemon_host::jobs::{unix_now_ms, JobId, JobRecord},
        push::Reach,
    },
    tools::ui::{Found, WaitingItem, WaitingItemId},
};

/// How many items a job remembers, those that wait now and those that did.
///
/// A tripwire, not a guess at a board's size: a lead that asks ten new
/// questions a day forgets one after 25 days, and only then, if it is shown
/// again under its old id, does it count as new. An id takes 27 bytes of
/// the record's indented JSON, so all of them take 7 KB, less than the
/// largest record measured (10 KB, see `retention.rs`). Until a grace period
/// ends, the record also holds the items it is due for with their titles:
/// 50 with short titles took 4.6 KB measured, so all of them with the
/// longest (80 characters) stay under 100 KB in any script. Items that wait now
/// are never forgotten; past this many at once, the rest count but are
/// neither new nor pushed.
const REMEMBERED: usize = 256;

/// How soon after a turn's end a client that says the person saw the
/// session says so because it had the session on screen as the turn ended
/// (`rho/session/seen`), and not because they came to it. Such a client
/// says it once per turn, whether or not anyone sits at it, so it must not
/// count as the person coming back. It takes a round trip; this leaves room
/// for a slow link. Counted from when the job last moved, by whatever moved
/// it, since the next turn may have started by the time the client's word of
/// the last one arrives. A person who does open the session this soon is taken for such a
/// client, and comes back with whatever they do next.
const IN_VIEW_MS: u64 = 5_000;

/// What waits on a session's surfaces, as its job keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app::daemon_host) struct WaitingOnSurfaces {
    /// How many items wait.
    count: u32,
    /// When a new item last began to wait, in unix milliseconds; 0 before
    /// the first. Only goes up.
    newest_at_ms: u64,
    /// The items it knows, oldest first, at most [`REMEMBERED`].
    known: Vec<WaitingItemId>,
    #[serde(default)]
    push: ItemsPush,
}

/// Where the push of a session's items stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ItemsPush {
    /// The next new item starts a grace period.
    #[default]
    Ready,
    /// A grace period runs for these, of which those that wait at its end
    /// send the push.
    Due(Vec<DueItem>),
    /// One is being sent, which takes minutes while Apple can't be reached.
    /// No other is sent until it ends ([`WaitingOnSurfaces::push_ended`]).
    Sending {
        /// What began to wait since, which gets a grace period of its own if
        /// this one doesn't hold it back.
        joined: Vec<DueItem>,
        /// Whether the person came back since.
        back: bool,
    },
    /// One reached a device, and the person has not come back since.
    Sent,
}

/// An item a push is due for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DueItem {
    id: WaitingItemId,
    /// Whether it waits now. One that went may come back before the period
    /// ends, as when an agent builds its surface again.
    waits: bool,
    /// Its title as plain text, cut as a session's is; `None` for an item
    /// without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
}

/// Whether the daemon sends pushes now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum Pushes {
    On,
    Off,
}

/// Whether a session's items began a grace period, whose end the caller
/// then has to bring about ([`JobRegistry::end_grace`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub(in crate::app::daemon_host) enum Grace {
    Began,
    No,
}

/// What a push about a session's items says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) struct ItemsDue {
    pub(in crate::app::daemon_host) session: rho_sdk::SessionId,
    /// The session's title, as its job shows it.
    pub(in crate::app::daemon_host) title: Option<String>,
    /// The first item still waiting that has a title, and how many more
    /// wait.
    pub(in crate::app::daemon_host) question: String,
}

impl WaitingOnSurfaces {
    /// Whether nothing ever waited, which a record leaves out.
    pub(in crate::app::daemon_host::jobs) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// What the job list says of it.
    pub(in crate::app::daemon_host) fn wire(&self) -> Option<JobWaiting> {
        (self.count > 0).then(|| JobWaiting::new(self.count, self.newest_at_ms))
    }

    /// `waiting` is all that waits now, at `now_ms`.
    fn update(
        &mut self,
        waiting: &[WaitingItem],
        found: Found,
        pushes: Pushes,
        now_ms: u64,
    ) -> Grace {
        self.count = u32::try_from(waiting.len()).unwrap_or(u32::MAX);
        let new = self.learn(waiting);
        if let ItemsPush::Due(due) | ItemsPush::Sending { joined: due, .. } = &mut self.push {
            // Only known ones, so ids an agent makes up cannot pile up here.
            due.retain(|due| self.known.contains(&due.id));
            for due in due {
                due.waits = waiting.iter().any(|item| item.id == due.id);
            }
        }
        if new.is_empty() {
            return Grace::No;
        }
        match found {
            Found::New => self.newest_at_ms = now_ms.max(self.newest_at_ms + 1),
            // Items an earlier daemon showed, which kept none, or ones long
            // forgotten: they need a time if the job has none, but nothing
            // began to wait now.
            Found::Again => {
                if self.newest_at_ms == 0 {
                    self.newest_at_ms = now_ms.max(1);
                }
                return Grace::No;
            }
        }
        let due = new.into_iter().map(|item| DueItem {
            id: item.id.clone(),
            waits: true,
            title: item.title.as_deref().and_then(crate::title::label),
        });
        match (&mut self.push, pushes) {
            (ItemsPush::Due(joined), _) | (ItemsPush::Sending { joined, .. }, Pushes::On) => {
                joined.extend(due);
            }
            (ItemsPush::Ready, Pushes::On) => {
                self.push = ItemsPush::Due(due.collect());
                return Grace::Began;
            }
            (ItemsPush::Ready | ItemsPush::Sending { .. }, Pushes::Off) | (ItemsPush::Sent, _) => {}
        }
        Grace::No
    }

    /// Remembers those of `waiting` it does not know, forgetting the oldest
    /// that wait no more to make room, and returns the ones it took.
    fn learn<'a>(&mut self, waiting: &'a [WaitingItem]) -> Vec<&'a WaitingItem> {
        let mut new: Vec<&WaitingItem> = waiting
            .iter()
            .filter(|item| !self.known.contains(&item.id))
            .collect();
        let mut over = (self.known.len() + new.len()).saturating_sub(REMEMBERED);
        if over > 0 {
            self.known.retain(|id| {
                let forget = over > 0 && !waiting.iter().any(|item| item.id == *id);
                over -= usize::from(forget);
                !forget
            });
            new.truncate(REMEMBERED.saturating_sub(self.known.len()));
        }
        self.known.extend(new.iter().map(|item| item.id.clone()));
        new
    }

    /// The grace period ended: what its push says, if one is due. `send`
    /// says whether one may go, and an item it was due for still waits. Of
    /// two ends of one period only the first gets it, and says how its send
    /// ended ([`Self::push_ended`]).
    fn end_grace(&mut self, send: bool) -> Option<String> {
        let ItemsPush::Due(due) = &self.push else {
            return None;
        };
        let question = question_of(due).filter(|_| send);
        self.push = match question {
            Some(_) => ItemsPush::Sending {
                joined: Vec::new(),
                back: false,
            },
            None => ItemsPush::Ready,
        };
        question
    }

    /// The push being sent ended with `reach`. One that reached a device
    /// holds back the next until the person comes back, unless they did
    /// meanwhile. Otherwise what began to wait since is due now.
    fn push_ended(&mut self, reach: Reach) -> Grace {
        let ItemsPush::Sending { joined, back } = &mut self.push else {
            return Grace::No;
        };
        let (push, grace) = match (reach, *back) {
            (Reach::Device, false) => (ItemsPush::Sent, Grace::No),
            (Reach::Device, true) | (Reach::Nobody, _) if joined.is_empty() => {
                (ItemsPush::Ready, Grace::No)
            }
            (Reach::Device, true) | (Reach::Nobody, _) => {
                (ItemsPush::Due(std::mem::take(joined)), Grace::Began)
            }
        };
        self.push = push;
        grace
    }

    /// The daemon that was sending a push stopped, so no one knows whether it
    /// arrived. It counts as one that didn't: at worst the next new item
    /// sends one push more, where the other way it might send none. What it
    /// was about is not sent again.
    pub(super) fn sending_daemon_stopped(&mut self) {
        // What is due is found by `JobRegistry::graces_left_open`.
        let _ = self.push_ended(Reach::Nobody);
    }

    /// The person came back to the session, so its next new item may send a
    /// push again. One already due still goes, as a request's does whether
    /// or not the session is on screen, but not for an item that waits no
    /// more, most likely as they answered it: it sends none should it come
    /// back, since the person was there. Says whether that changed anything.
    pub(super) fn person_came(&mut self) -> bool {
        match &mut self.push {
            ItemsPush::Ready => false,
            ItemsPush::Due(due) => {
                let before = due.len();
                due.retain(|due| due.waits);
                due.len() != before
            }
            // What began to wait before they came they have seen by now.
            ItemsPush::Sending { joined, back } => {
                let changed = !*back || !joined.is_empty();
                joined.clear();
                *back = true;
                changed
            }
            ItemsPush::Sent => {
                self.push = ItemsPush::Ready;
                true
            }
        }
    }

    /// A client said at `now_ms` that the person saw the session, whose job
    /// last moved at `moved_at_ms`: they came back, unless a turn ended in
    /// view ([`IN_VIEW_MS`]). Says whether that changed anything.
    pub(super) fn person_saw(&mut self, moved_at_ms: u64, now_ms: u64) -> bool {
        let in_view = now_ms.saturating_sub(moved_at_ms) < IN_VIEW_MS;
        !in_view && self.person_came()
    }
}

impl JobRegistry {
    /// Records that `waiting` is all that waits on the surfaces of job
    /// `id`'s session, and wakes the job list's followers when they see a
    /// difference. Writes only what changed.
    pub(in crate::app::daemon_host) fn set_waiting(
        &self,
        id: &JobId,
        waiting: &[WaitingItem],
        found: Found,
        pushes: Pushes,
    ) -> Grace {
        self.change_waiting(id, |record| {
            record.waiting.update(waiting, found, pushes, unix_now_ms())
        })
        .unwrap_or(Grace::No)
    }

    /// Ends the grace period of job `id`'s items and gives the push to send,
    /// if one is due and `send` lets it go. The caller sends it and says how
    /// that ended ([`Self::push_ended`]).
    pub(in crate::app::daemon_host) fn end_grace(
        &self,
        id: &JobId,
        send: bool,
    ) -> Option<ItemsDue> {
        self.change_waiting(id, |record| {
            let session = record.subject.session()?.clone();
            Some(ItemsDue {
                session,
                title: record.title.clone(),
                question: record.waiting.end_grace(send)?,
            })
        })?
    }

    /// The push [`Self::end_grace`] gave for job `id` ended with `reach`.
    /// Says whether what began to wait meanwhile began a grace period.
    pub(in crate::app::daemon_host) fn push_ended(&self, id: &JobId, reach: Reach) -> Grace {
        self.change_waiting(id, |record| record.waiting.push_ended(reach))
            .unwrap_or(Grace::No)
    }

    /// The jobs whose items' grace period no one ends, as the daemon
    /// starts.
    pub(in crate::app::daemon_host) fn graces_left_open(&self) -> Vec<JobId> {
        self.lock()
            .values()
            .filter(|record| matches!(record.waiting.push, ItemsPush::Due(_)))
            .map(|record| record.id.clone())
            .collect()
    }

    /// A person sent job `id`'s session a message that waits in its queue,
    /// so they came back to it, as with one whose turn starts at once.
    pub(in crate::app::daemon_host) fn person_queued(&self, id: &JobId) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            if record.waiting.person_came() {
                persist(&self.store, record);
            }
        }
    }

    /// Forgets what waited in `session`, which was deleted.
    pub(in crate::app::daemon_host) fn forget_waiting(&self, session: &rho_sdk::SessionId) {
        let mut jobs = self.lock();
        for record in jobs.values_mut() {
            if turns_of(record) == Some(session) && !record.waiting.is_empty() {
                record.waiting = WaitingOnSurfaces::default();
                persist(&self.store, record);
                self.changed.notify_waiters();
            }
        }
    }

    /// Changes job `id`'s record with `change`, which touches only what
    /// waits, saving it when that differs after; `None` for a job the
    /// registry does not know. Not a transition: `updated_at` keeps when the
    /// job was last used.
    fn change_waiting<T>(&self, id: &JobId, change: impl FnOnce(&mut JobRecord) -> T) -> Option<T> {
        let mut jobs = self.lock();
        let record = jobs.get_mut(id)?;
        let before = record.waiting.clone();
        let changed = change(record);
        if record.waiting != before {
            persist(&self.store, record);
        }
        if record.waiting.wire() != before.wire() {
            self.changed.notify_waiters();
        }
        Some(changed)
    }
}

/// What a push says of those of `due` that wait; `None` when none does.
fn question_of(due: &[DueItem]) -> Option<String> {
    let mut waiting = due.iter().filter(|item| item.waits);
    let more = waiting.clone().count().checked_sub(1)?;
    let title = waiting.find_map(|item| item.title.as_deref());
    let title = title.unwrap_or("Waits for you to act on a surface");
    Some(match more {
        0 => title.to_owned(),
        more => format!("{title} (and {more} more)"),
    })
}

#[cfg(test)]
#[path = "registry_waiting_tests.rs"]
mod tests;
