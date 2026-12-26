//! Which sessions of the followed jobs call the person ([`Calling`]), told
//! to the TUI only when that differs from what it last heard, so other
//! changes wake nobody.

use rho_protocol::JobSummary;
use tokio::sync::{mpsc, watch};

use super::Target;
use crate::{
    app::bot::is_saved_chat,
    tui::{
        daemon_events::DaemonView,
        session_states::{calling, Calling},
    },
};

/// Says which sessions of a followed list call.
pub(super) struct CallingSessions {
    /// Says which session is open here.
    target: watch::Receiver<Target>,
    views: mpsc::UnboundedSender<DaemonView>,
    told: Option<Vec<Calling>>,
}

impl CallingSessions {
    pub(super) fn new(
        target: watch::Receiver<Target>,
        views: mpsc::UnboundedSender<DaemonView>,
    ) -> Self {
        Self {
            target,
            views,
            told: None,
        }
    }

    /// Says which sessions of `jobs` call, if that changed.
    pub(super) fn tell(&mut self, jobs: &[JobSummary]) {
        let open = match &*self.target.borrow() {
            Target::Attached { session, .. } => Some(session.clone()),
            Target::Unopened | Target::Reconnecting | Target::Ended => None,
        };
        let now = calling(jobs, open.as_ref(), |session, workspace| {
            is_saved_chat(session.as_str(), workspace)
        });
        if self.told.as_ref() != Some(&now) {
            let _ = self.views.send(DaemonView::SessionCalls(Some(now.clone())));
            self.told = Some(now);
        }
    }
}
