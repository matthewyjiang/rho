//! The daemon's services that a session it runs serves its tools from.

use std::{
    path::Path,
    sync::{Arc, PoisonError},
};

use rho_protocol as wire;
use rho_sdk::SessionId;

use super::{
    super::wire::session_to_wire, background_history::BackgroundHistory,
    pull_request_wake::PullRequestWake, LoadedSession, Sessions,
};
use crate::{
    app::{
        bot::BotRegistry,
        lost_work::LostInbox,
        triggers::{TriggerInbox, Triggers},
    },
    browser::Browsers,
    permission::Away,
};

#[derive(Clone, Copy)]
pub(super) struct RunServices<'a> {
    pub(super) rho_home: &'a Path,
    pub(super) pull_requests: &'a PullRequestWake,
    pub(super) triggers: &'a Triggers,
    pub(super) bots: &'a BotRegistry,
    pub(super) background_history: &'a BackgroundHistory,
    /// `None` in a build without the browser.
    pub(super) browsers: Option<&'a Arc<Browsers>>,
}

impl RunServices<'_> {
    /// The ended work the agent of session `id` has yet to be told of.
    pub(super) fn lost_inbox(&self, id: &SessionId) -> LostInbox {
        self.background_history.lost(id)
    }

    /// The runs triggers send to the session `id`.
    pub(super) fn trigger_inbox(&self, id: &SessionId) -> TriggerInbox {
        self.triggers.inbox(session_to_wire(id.clone()))
    }

    /// The person of session `id` is away while it does the bot's work, until
    /// they take it over.
    pub(super) fn away(&self, id: &SessionId) -> Away {
        let (bots, id) = (self.bots.clone(), id.clone());
        Away::when(move || bots.all().iter().any(|bot| bot.has_work_of(id.as_str())))
    }

    /// Declines what `session` asks while its person is [`Self::away`]. Only
    /// in Auto: in another mode the work waits for them.
    pub(super) fn decline_questions_while_away(&self, session: &Arc<LoadedSession>) {
        let (away, asking) = (self.away(&session.id), Arc::downgrade(session));
        let in_auto = move || {
            let mode = |session: Arc<LoadedSession>| session.feed.options().permission_mode.current;
            asking.upgrade().map(mode) == Some(wire::PermissionMode::Auto)
        };
        let mut inputs = session
            .inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        inputs.away = Away::when(move || away.is_now() && in_auto());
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
            browsers: self.browsers.as_ref(),
        }
    }
}
