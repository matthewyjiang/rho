//! The daemon's services that a session it runs serves its tools from.

use std::{path::Path, sync::Arc};

use rho_sdk::SessionId;

use super::{
    super::wire::session_to_wire, background_history::BackgroundHistory, peer_links::Moving,
    pull_request_wake::PullRequestWake, Sessions,
};
use rho_bot::BotRegistry;
use rho_sessions::{
    app::{
        lost_work::LostInbox,
        served_tools::SessionInboxes,
        triggers::{TriggerInbox, Triggers},
    },
    browser::Browsers,
};

#[derive(Clone, Copy)]
pub(super) struct RunServices<'a> {
    pub(super) rho_home: &'a Path,
    pub(super) pull_requests: &'a PullRequestWake,
    pub(super) triggers: &'a Triggers,
    pub(super) bots: &'a BotRegistry,
    pub(super) background_history: &'a BackgroundHistory,
    pub(super) moving: &'a Moving,
    /// `None` in a build without the browser.
    pub(super) browsers: Option<&'a Arc<Browsers>>,
}

impl RunServices<'_> {
    /// What session `id`, in `cwd`, hears through its tools.
    pub(super) fn session_inboxes(&self, id: &SessionId, cwd: &Path) -> SessionInboxes {
        SessionInboxes {
            pull_requests: self.pull_requests.inbox(id, cwd),
            triggers: self.trigger_inbox(id),
            browser: Browsers::session(self.browsers, id),
            lost_work: self.lost_inbox(id),
            // The one it had, for a session a switch is loading again.
            peers: self
                .moving
                .links(id)
                .and_then(|links| links.inbox().cloned())
                .unwrap_or_default(),
        }
    }

    /// The ended work the agent of session `id` has yet to be told of.
    pub(super) fn lost_inbox(&self, id: &SessionId) -> LostInbox {
        self.background_history.lost(id)
    }

    /// The runs triggers send to the session `id`.
    pub(super) fn trigger_inbox(&self, id: &SessionId) -> TriggerInbox {
        self.triggers.inbox(session_to_wire(id.clone()))
    }
}

impl Sessions {
    /// What a session the daemon runs serves its tools from.
    pub(super) fn run_services(&self) -> RunServices<'_> {
        RunServices {
            rho_home: &self.rho_home,
            pull_requests: &self.pull_requests,
            triggers: &self.triggers,
            bots: &self.bots,
            background_history: &self.background_history,
            moving: &self.moving,
            browsers: self.browsers.as_ref(),
        }
    }
}
