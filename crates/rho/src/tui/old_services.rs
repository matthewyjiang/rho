//! Telling the person once what became of the older rho services on the
//! daemon's machine (`app::old_servers`), as the transcript's first notices
//! after start.

use std::sync::Arc;

use rho_protocol::{
    methods::{DaemonServiceSeen, StatusAnswered},
    DaemonServiceSeenParams, OldService, OldServiceState, StatusParams,
};

use super::{
    background_tasks::{SessionOutput, TaskId},
    App, Entry,
};
use crate::app::daemon_client::Daemon;

impl App {
    /// Asks the daemon, which runs already, for what no client showed yet.
    pub(super) fn ask_old_services(&mut self) {
        let daemon = self.info.session.daemon.daemon();
        self.tasks
            .spawn(TaskId::OldServices, unseen(daemon), |result| {
                SessionOutput::OldServices(result.unwrap_or_default()).into()
            });
    }

    /// Shows them, and tells the daemon so. Whether the screen changed.
    pub(super) fn show_old_services(&mut self, services: Vec<OldService>) -> bool {
        let notices = notices(&services);
        if notices.is_empty() {
            return false;
        }
        for notice in notices {
            self.insert_entry(&Entry::Notice(notice));
        }
        let daemon = self.info.session.daemon.daemon();
        tokio::spawn(async move {
            let Ok(link) = daemon.reach_running().await else {
                return;
            };
            let params = DaemonServiceSeenParams::new(services);
            if let Err(error) = link.ask::<DaemonServiceSeen>(&params).await {
                tracing::debug!(%error, "could not report the older services as seen");
            }
        });
        true
    }
}

/// What a client has yet to show. A daemon that can't be asked now is asked at
/// the next start.
async fn unseen(daemon: Arc<Daemon>) -> Vec<OldService> {
    let Ok(link) = daemon.reach_running().await else {
        return Vec::new();
    };
    let status = link.ask::<StatusAnswered>(&StatusParams::default()).await;
    status
        .ok()
        .and_then(|status| status.old_services)
        .filter(|old| !old.seen)
        .map(|old| old.services)
        .unwrap_or_default()
}

/// A line each, those that moved in one.
fn notices(services: &[OldService]) -> Vec<String> {
    let moved = services
        .iter()
        .any(|service| service.state == OldServiceState::Moved)
        .then(|| "rho now runs as one service; addresses and pairings are unchanged".to_owned());
    let left = services.iter().filter_map(|service| match &service.state {
        OldServiceState::Left { reason, .. } => {
            Some(format!("{} still runs on its own: {reason}", service.name))
        }
        // Said above, or a state this rho does not know.
        _ => None,
    });
    moved.into_iter().chain(left).collect()
}
