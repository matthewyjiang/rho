//! The daemon's services that a session it runs serves its tools from.

use std::{path::Path, sync::Arc};

use rho_sdk::SessionId;

use super::{
    super::wire::session_to_wire, background_history::BackgroundHistory,
    pull_request_wake::PullRequestWake,
};
use crate::{
    app::{
        bot::Bots,
        lost_processes::LostInbox,
        triggers::{TriggerInbox, Triggers},
    },
    browser::Browsers,
};

#[derive(Clone, Copy)]
pub(super) struct RunServices<'a> {
    pub(super) rho_home: &'a Path,
    pub(super) pull_requests: &'a PullRequestWake,
    pub(super) triggers: &'a Triggers,
    /// The machine's bot, unless it is off; gives a channel's session its tools.
    pub(super) bot: Option<&'a Bots>,
    pub(super) background_history: &'a BackgroundHistory,
    /// `None` in a build without the browser.
    pub(super) browsers: Option<&'a Arc<Browsers>>,
}

impl RunServices<'_> {
    /// The processes an earlier daemon's end took from the session `id`.
    pub(super) fn lost_inbox(&self, id: &SessionId) -> LostInbox {
        self.background_history.lost(id)
    }

    /// The runs triggers send to the session `id`.
    pub(super) fn trigger_inbox(&self, id: &SessionId) -> TriggerInbox {
        self.triggers.inbox(session_to_wire(id.clone()))
    }
}
