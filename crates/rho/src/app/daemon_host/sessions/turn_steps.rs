//! Moves a turn's saved steps into its session's saved transcript while the
//! turn runs, so a client that attaches is sent the newest that fit its
//! window, and only the rest live.
//!
//! What a turn shows and what it saves meet at its model requests: the rows
//! before a reply show what the events before its request did
//! ([`LiveEvents::next_reply`]). So a step moves once its reply is saved.
//!
//! [`LiveEvents::next_reply`]: crate::app::session_events::LiveEvents::next_reply

use rho_protocol::Seq;
use rho_sdk::RunEvent;

use crate::{
    app::{
        daemon_host::sessions::LoadedSession,
        session_runtime::{SessionEvent, SessionTools},
    },
    session::{
        leaves_call_open,
        tree::{DisplayRowOrigin, MessageKey, ProjectedMessage},
    },
    tools::sdk_registry::AppToolSet,
};

pub(in crate::app::daemon_host::sessions) struct TurnSteps {
    /// What the rows' calls are replayed with.
    tools: AppToolSet,
    /// Saved, and replayed live so far.
    rows: Vec<ProjectedMessage>,
    /// The last request `rows` can move up to: its reply, and the last event
    /// before it.
    request: Option<(MessageKey, Seq)>,
}

impl TurnSteps {
    pub(in crate::app::daemon_host::sessions) fn new(tools: AppToolSet) -> Self {
        Self {
            tools,
            rows: Vec::new(),
            request: None,
        }
    }

    /// Notes `event`, before `session` shows it.
    pub(in crate::app::daemon_host::sessions) fn note(
        &mut self,
        session: &LoadedSession,
        event: &SessionEvent,
    ) {
        match event {
            SessionEvent::Run(RunEvent::StepStarted { .. }) => {
                let reply = session.live().next_reply();
                if let Some(reply) = reply {
                    self.request = Some((reply, session.feed.last()));
                }
            }
            SessionEvent::StepSaved { after, rows } => {
                let mut live = session.live();
                let steps = self.saved(live.replayed_through(), after.as_ref(), rows);
                if let Some((rows, start)) = steps {
                    let saved = live.replay_step(&rows, SessionTools::of(&self.tools));
                    session.feed.save_step(saved, start);
                }
            }
            _ => {}
        }
    }

    /// Adds `rows`, saved after row `after`, where clients are replayed the
    /// rows through `replayed`. Takes those before the request's reply, and
    /// where it went out.
    fn saved(
        &mut self,
        replayed: Option<&DisplayRowOrigin>,
        after: Option<&DisplayRowOrigin>,
        rows: &[ProjectedMessage],
    ) -> Option<(Vec<ProjectedMessage>, Seq)> {
        // Rows saved before this turn and not replayed yet stay live with it
        // until it ends.
        if self.rows.is_empty() && replayed != after {
            return None;
        }
        self.rows.extend(rows.iter().cloned());
        let (key, _) = self.request.as_ref()?;
        let reply = self
            .rows
            .iter()
            .position(|row| row.key.as_ref() == Some(key))?;
        let (_, start) = self.request.take()?;
        // A result can land after the reply of a request sent as its call
        // finished. Moved without it, the call would show as interrupted.
        if leaves_call_open(&self.rows[..reply]) {
            return None;
        }
        let rest = self.rows.split_off(reply);
        Some((std::mem::replace(&mut self.rows, rest), start))
    }
}

#[cfg(test)]
#[path = "turn_steps_tests.rs"]
mod tests;
