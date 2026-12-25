//! What a parent has of its runs' results: taken for a delivery, read by its
//! agent, and saved with its conversation, which a daemon that ends leaves
//! the next one to tell otherwise (see `app::lost_work`).

use std::{sync::Arc, time::Instant};

use super::{BackgroundChild, SubagentManager, SubagentNotification};

/// A child the registry still keeps, as the daemon records it.
#[derive(Clone, Debug)]
pub(crate) struct KeptChild {
    /// When its latest run started: a follow-up runs it again under its id.
    pub(crate) started: Instant,
    /// The saved conversation has its result.
    pub(crate) told: bool,
    /// Someone asked for its stop, rather than its session's shutdown.
    pub(crate) stop_asked: bool,
    /// It ended, and its parent was not given its result yet.
    pub(crate) unheard: bool,
    pub(crate) child: BackgroundChild,
}

/// How a parent's agent got a run's result, which then is not delivered
/// again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Got {
    NotYet,
    /// A call answered with it. A turn that is cut off may be saved without
    /// that answer.
    AsAnswer,
    /// A notice the conversation took.
    AsNotice,
}

impl SubagentManager {
    /// Every child of session `session_id` the registry keeps, delivered or
    /// not, oldest first. The daemon reads it to record each run's end.
    pub(crate) fn kept_children(&self, session_id: &str) -> Vec<KeptChild> {
        let children = self.children(session_id, |_| true);
        let entries = self.inner.lock().expect("delegated registry lock");
        let kept = children.into_iter().filter_map(|(started, child)| {
            // Not one followed up in between, which the next look has.
            let entry = entries.get(&child.run)?;
            (entry.started == started).then(|| KeptChild {
                started,
                told: entry.told,
                stop_asked: entry.stop_asked,
                unheard: !entry.observed && child.state.is_terminal(),
                child,
            })
        });
        kept.collect()
    }

    /// Resolves once the saved conversation has a result it had not, from
    /// now on.
    pub(crate) fn told_owned(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        Arc::clone(&self.told).notified_owned()
    }

    /// The model took `notifications`: the agent has these results.
    pub(crate) fn delivered(&self, notifications: &[SubagentNotification]) {
        let mut entries = self.inner.lock().expect("delegated registry lock");
        for notification in notifications {
            // One followed up since runs again, unobserved.
            let entry = entries.get_mut(&notification.snapshot.id);
            if let Some(entry) = entry.filter(|entry| entry.observed) {
                entry.got = Got::AsNotice;
            }
        }
    }

    /// The conversation was saved with every result the agent got so far:
    /// it is told of them, whatever becomes of the daemon.
    pub(crate) fn conversation_saved(&self) {
        self.settle(|got| got != Got::NotYet);
    }

    /// The conversation was saved with the notices it took, but maybe not
    /// with every answer its calls got.
    pub(crate) fn notices_saved(&self) {
        self.settle(|got| got == Got::AsNotice);
    }

    fn settle(&self, saved: impl Fn(Got) -> bool) {
        let mut any = false;
        let mut entries = self.inner.lock().expect("delegated registry lock");
        for entry in entries.values_mut() {
            if saved(entry.got) && !entry.told {
                entry.told = true;
                any = true;
            }
        }
        drop(entries);
        if any {
            self.told.notify_waiters();
        }
    }

    /// Atomically drains every unobserved terminal background run for the
    /// session and marks the whole batch observed, in launch order so batched
    /// delivery is deterministic.
    pub fn take_notifications(&self, session_id: &str) -> Vec<SubagentNotification> {
        let mut entries = self.inner.lock().expect("delegated registry lock");
        let mut notifications = entries
            .iter_mut()
            .filter_map(|(id, entry)| {
                if entry.observed || entry.session_id != session_id {
                    return None;
                }
                let snapshot = entry.snapshot(id);
                snapshot.done.then(|| {
                    entry.observed = true;
                    (entry.started, SubagentNotification { snapshot })
                })
            })
            .collect::<Vec<_>>();
        notifications.sort_by(|(a_started, a), (b_started, b)| {
            a_started
                .cmp(b_started)
                .then_with(|| a.snapshot.id.cmp(&b.snapshot.id))
        });
        notifications
            .into_iter()
            .map(|(_, notification)| notification)
            .collect()
    }

    /// Returns drained notifications so a failed turn setup can deliver them
    /// again. Only terminal background entries still present are reopened.
    pub fn restore_notifications(&self, notifications: &[SubagentNotification]) {
        if notifications.is_empty() {
            return;
        }
        let mut entries = self.inner.lock().expect("delegated registry lock");
        for notification in notifications {
            let Some(entry) = entries.get_mut(&notification.snapshot.id) else {
                continue;
            };
            let snapshot = entry.snapshot(&notification.snapshot.id);
            if snapshot.done && entry.observed && entry.got == Got::NotYet {
                entry.observed = false;
            }
        }
    }
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod tests;
