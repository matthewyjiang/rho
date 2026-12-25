//! Tells a turn's host which display rows each step of it saved, so the host
//! can replay them from what was saved while the turn runs.

use std::sync::{Mutex, PoisonError};

use tokio::sync::mpsc::WeakUnboundedSender;

use super::SessionEvent;
use crate::session::{
    display_rows_after, last_display_row, tree::DisplayRowOrigin, Session as StoredSession,
};

/// Reports the rows a turn's saves add as [`SessionEvent::StepSaved`].
pub(super) struct StepRows {
    /// The last row before those not reported yet.
    after: Mutex<Option<DisplayRowOrigin>>,
    /// Weak, since a host shows the turn until its senders are gone.
    events: WeakUnboundedSender<SessionEvent>,
}

impl StepRows {
    /// Reports the rows saved to `stored` from now on.
    pub(super) fn of(
        stored: &StoredSession,
        events: WeakUnboundedSender<SessionEvent>,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            after: Mutex::new(stored.with_session_tree(last_display_row)?),
            events,
        })
    }

    /// Reports what was saved to `stored` since the last report. Rows that
    /// can't be read back go with the next one.
    pub(super) fn report(&self, stored: &StoredSession) {
        let Some(events) = self.events.upgrade() else {
            return;
        };
        let mut after = self.after.lock().unwrap_or_else(PoisonError::into_inner);
        match stored.with_session_tree(|tree| display_rows_after(tree, after.as_ref())) {
            Ok(rows) => {
                let Some(last) = rows.last().and_then(|row| row.origin.clone()) else {
                    return;
                };
                let after = after.replace(last);
                let _ = events.send(SessionEvent::StepSaved { after, rows });
            }
            Err(error) => tracing::warn!(
                error = format!("{error:#}"),
                "could not read back the rows a step saved"
            ),
        }
    }
}
