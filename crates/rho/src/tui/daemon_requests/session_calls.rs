//! Which sessions of the followed jobs call the person ([`Calling`]), told
//! to the TUI only when that differs from what it last heard, so other
//! changes wake nobody.

use std::{collections::HashSet, sync::Mutex};

use rho_protocol::{DaemonFeature, JobListResponse, SessionId};
use tokio::sync::{mpsc, watch};

use super::{jobs_follow::lock, Target};
use crate::{
    app::daemon_client::Link,
    session::Session,
    tui::{
        daemon_events::DaemonView,
        session_states::{calling, Calling},
    },
};

/// Which sessions the follow last said call the person.
pub(super) struct Calls {
    /// Says which session is open here.
    target: watch::Receiver<Target>,
    told: Option<Vec<Calling>>,
    /// Sessions whose files were there at the last look, and those whose
    /// were not, which never come back.
    saved: HashSet<SessionId>,
    deleted: HashSet<SessionId>,
}

/// Which sessions to look for on disk.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    /// Those not looked for yet.
    AtNew,
    /// Those that were there too.
    Again,
}

impl Calls {
    /// `None` for a daemon that does not say when a turn ended and who saw
    /// it since ([`DaemonFeature::SessionSeen`]): the TUI then notifies of
    /// its own session as it did before.
    pub(super) fn on(link: &Link, target: watch::Receiver<Target>) -> Option<Self> {
        link.names(DaemonFeature::SessionSeen).then(|| Self {
            target,
            told: None,
            saved: HashSet::new(),
            deleted: HashSet::new(),
        })
    }

    /// Says which sessions of `list` call, if that changed.
    pub(super) async fn tell(
        &mut self,
        list: &Mutex<JobListResponse>,
        look: Look,
        views: &mpsc::UnboundedSender<DaemonView>,
    ) {
        if look == Look::Again {
            self.saved.clear();
        }
        let open = match &*self.target.borrow() {
            Target::Attached { session, .. } => Some(session.clone()),
            Target::Unopened | Target::Reconnecting | Target::Ended => None,
        };
        let mut unknown = Vec::new();
        let mut now = calling(&lock(list).jobs, open.as_ref(), |session| {
            if !self.saved.contains(session) && !self.deleted.contains(session) {
                unknown.push(session.clone());
            }
            !self.deleted.contains(session)
        });
        if !unknown.is_empty() {
            self.look_for(unknown).await;
            now.retain(|calling| !self.deleted.contains(&calling.session));
        }
        if self.told.as_ref() != Some(&now) {
            let _ = views.send(DaemonView::Calls(Some(now.clone())));
            self.told = Some(now);
        }
    }

    /// Looks for the files of `sessions`. One that cannot be looked for
    /// counts as there.
    async fn look_for(&mut self, sessions: Vec<SessionId>) {
        let ids: Vec<String> = sessions.iter().map(ToString::to_string).collect();
        let found = tokio::task::spawn_blocking(move || {
            crate::paths::rho_dir().map(|rho_home| Session::workspaces_of(&rho_home, &ids))
        })
        .await;
        let Ok(Ok(found)) = found else {
            self.saved.extend(sessions);
            return;
        };
        for (session, found) in sessions.into_iter().zip(found) {
            match found {
                Ok(None) => self.deleted.insert(session),
                Ok(Some(_)) | Err(_) => self.saved.insert(session),
            };
        }
    }
}
