//! What a parent has of its runs' results: taken for a delivery, read by its
//! agent, and saved with its conversation. What is not saved when the daemon
//! ends or the idle session is unloaded is told again (see `app::lost_work`).

use std::{sync::Arc, time::Instant};

use super::{BackgroundChild, SubagentManager, SubagentNotification};
use crate::app::result_delivery::{oldest_first, SavedResults};

/// A child the registry still keeps, as the daemon records it.
#[derive(Clone, Debug)]
pub struct KeptChild {
    /// When its latest run started: a follow-up runs it again under its id.
    pub started: Instant,
    /// The saved conversation has its result.
    pub told: bool,
    /// Someone asked for its stop, rather than its session's shutdown.
    pub stop_asked: bool,
    pub child: BackgroundChild,
}

impl SubagentManager {
    /// Every child of session `session_id` the registry keeps, delivered or
    /// not, oldest first. The daemon reads it to record each run's end.
    pub fn kept_children(&self, session_id: &str) -> Vec<KeptChild> {
        self.children(session_id, |_| true)
    }

    /// Resolves once the saved conversation has a result it had not, from
    /// now on.
    pub fn told_owned(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        Arc::clone(&self.told).notified_owned()
    }

    /// The model took `notifications`: the agent has these results.
    pub(crate) fn delivered(&self, notifications: &[SubagentNotification]) {
        let mut entries = self.inner.lock().expect("delegated registry lock");
        for notification in notifications {
            if let Some(entry) = entries.get_mut(&notification.snapshot.id) {
                entry.delivery.notice();
            }
        }
    }

    /// The conversation was saved with every result the agent got so far:
    /// it is told of them, whatever becomes of the daemon.
    pub(crate) fn conversation_saved(&self) {
        self.settle(SavedResults::All);
    }

    /// The conversation was saved with the notices it took, but maybe not
    /// with every answer its calls got.
    pub(crate) fn notices_saved(&self) {
        self.settle(SavedResults::Notices);
    }

    fn settle(&self, saved: SavedResults) {
        let mut any = false;
        let mut entries = self.inner.lock().expect("delegated registry lock");
        for entry in entries.values_mut() {
            any |= entry.delivery.save(saved);
        }
        drop(entries);
        if any {
            self.told.notify_waiters();
        }
    }

    /// Atomically drains every unobserved terminal background run for the
    /// session, in launch order so batched delivery is deterministic.
    pub fn take_notifications(&self, session_id: &str) -> Vec<SubagentNotification> {
        let mut entries = self.inner.lock().expect("delegated registry lock");
        let taken = entries
            .iter_mut()
            .filter_map(|(id, entry)| {
                if !entry.delivery.is_waiting() || entry.session_id != session_id {
                    return None;
                }
                let snapshot = entry.snapshot(id);
                snapshot.done.then(|| {
                    entry.delivery.take();
                    (entry.started, SubagentNotification { snapshot })
                })
            })
            .collect::<Vec<_>>();
        oldest_first(taken, |notification| &notification.snapshot.id)
    }

    /// Returns drained notifications so a failed turn setup can deliver them
    /// again.
    pub fn restore_notifications(&self, notifications: &[SubagentNotification]) {
        if notifications.is_empty() {
            return;
        }
        let mut entries = self.inner.lock().expect("delegated registry lock");
        for notification in notifications {
            if let Some(entry) = entries.get_mut(&notification.snapshot.id) {
                entry.delivery.put_back();
            }
        }
    }
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod tests;
