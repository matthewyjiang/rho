//! The daemon's services that a session it runs serves its tools from.

use std::{path::Path, sync::Arc};

use rho_sdk::SessionId;

use super::{super::wire::session_to_wire, pull_request_wake::PullRequestWake};
use crate::{
    app::triggers::{TriggerInbox, Triggers},
    browser::Browsers,
};

#[derive(Clone, Copy)]
pub(super) struct RunServices<'a> {
    pub(super) rho_home: &'a Path,
    pub(super) pull_requests: &'a PullRequestWake,
    pub(super) triggers: &'a Triggers,
    /// `None` in a build without the browser.
    pub(super) browsers: Option<&'a Arc<Browsers>>,
}

impl RunServices<'_> {
    /// The runs triggers send to the session `id`.
    pub(super) fn trigger_inbox(&self, id: &SessionId) -> TriggerInbox {
        self.triggers.inbox(session_to_wire(id.clone()))
    }
}
