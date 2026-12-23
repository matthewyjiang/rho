//! Which sessions of the followed jobs call the person ([`Calling`]), told
//! to the TUI only when that differs from what it last heard, so other
//! changes wake nobody.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use rho_protocol::{JobListResponse, SessionId};
use tokio::sync::{mpsc, watch, Notify};

use super::{jobs_follow::lock, Target};
use crate::{
    session::Session,
    tui::{
        daemon_events::DaemonView,
        session_states::{calling, Calling},
    },
};

/// Follows which sessions of a followed list call.
pub(super) struct CallingSessions {
    list: Arc<Mutex<JobListResponse>>,
    /// Says which session is open here.
    target: watch::Receiver<Target>,
    views: mpsc::UnboundedSender<DaemonView>,
    told: Option<Vec<Calling>>,
    /// Whether the files of a session looked for were there. A deleted one
    /// never comes back.
    saved: HashMap<SessionId, bool>,
}

/// What wakes [`CallingSessions::follow`].
#[derive(Default)]
pub(super) struct Wake {
    /// The list changed.
    pub(super) changed: Notify,
    /// A session may have been deleted, which nothing else says.
    pub(super) look_again: Notify,
}

impl CallingSessions {
    pub(super) fn new(
        list: Arc<Mutex<JobListResponse>>,
        target: watch::Receiver<Target>,
        views: mpsc::UnboundedSender<DaemonView>,
    ) -> Self {
        Self {
            list,
            target,
            views,
            told: None,
            saved: HashMap::new(),
        }
    }

    /// Says which sessions call, now and after each `wake`, until dropped.
    /// Runs beside the loop that applies the jobs' changes, which looking
    /// for files must not hold up.
    pub(super) async fn follow(mut self, wake: &Wake) {
        loop {
            self.tell().await;
            tokio::select! {
                () = wake.changed.notified() => {}
                () = wake.look_again.notified() => self.saved.retain(|_, saved| !*saved),
            }
        }
    }

    /// Says which sessions of the list call, if that changed.
    async fn tell(&mut self) {
        let mut unknown = Vec::new();
        let mut now = self.calling(|session| {
            unknown.push(session.clone());
            true
        });
        if !unknown.is_empty() {
            self.look_for(unknown).await;
            // One that ended meanwhile counts as there until the next wake,
            // which its change already sent.
            now = self.calling(|_| true);
        }
        if self.told.as_ref() != Some(&now) {
            let _ = self.views.send(DaemonView::SessionCalls(Some(now.clone())));
            self.told = Some(now);
        }
    }

    /// The sessions that call, as far as is known: `unknown` answers for
    /// one not looked for yet.
    fn calling(&self, mut unknown: impl FnMut(&SessionId) -> bool) -> Vec<Calling> {
        let open = match &*self.target.borrow() {
            Target::Attached { session, .. } => Some(session.clone()),
            Target::Unopened | Target::Reconnecting | Target::Ended => None,
        };
        calling(&lock(&self.list).jobs, open.as_ref(), |session| {
            let known = self.saved.get(session).copied();
            known.unwrap_or_else(|| unknown(session))
        })
    }

    /// Looks for the files of `sessions`. One that cannot be looked for
    /// counts as there.
    async fn look_for(&mut self, sessions: Vec<SessionId>) {
        let ids: Vec<String> = sessions.iter().map(ToString::to_string).collect();
        let found = tokio::task::spawn_blocking(move || {
            crate::paths::rho_dir().map(|rho_home| Session::workspaces_of(&rho_home, &ids))
        })
        .await;
        let deleted = |at: usize| match &found {
            Ok(Ok(found)) => matches!(found.get(at), Some(Ok(None))),
            Ok(Err(_)) | Err(_) => false,
        };
        for (at, session) in sessions.into_iter().enumerate() {
            self.saved.insert(session, !deleted(at));
        }
    }
}
