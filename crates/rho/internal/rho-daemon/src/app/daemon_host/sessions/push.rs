//! The sessions' side of push notifications (`app/push`): a change of a
//! loaded session's input requests, or a question a session held coming
//! back to the person (`held_questions.rs`), that starts a waiting spell,
//! as the feed decides it, schedules the spell's push, which does nothing
//! while push is off.

use std::{sync::Arc, time::Duration};

use crate::app::{
    daemon_host::settings::ConfigStore,
    push::{trigger::due_for, BridgeContext, Push, PushContext, Reach},
};

/// Where a session's spells go to push.
pub(super) struct SessionPush {
    push: Arc<Push>,
    context: Arc<dyn PushContext>,
    /// Held while one of its pushes is sent, so an old one still retrying
    /// never replaces a newer.
    sending: Arc<tokio::sync::Mutex<()>>,
    /// The grace period in place of the settings', for a test.
    grace: Option<Duration>,
}

impl SessionPush {
    pub(super) fn new(push: Arc<Push>, context: Arc<dyn PushContext>) -> Self {
        Self {
            push,
            context,
            sending: Arc::default(),
            grace: None,
        }
    }
}

/// The grace period `settings` give; a config that does not load keeps the
/// default.
pub(super) async fn grace_period(settings: &ConfigStore) -> Duration {
    let seconds = settings
        .agent_config()
        .await
        .map_or(rho_sessions::config::DEFAULT_PUSH_GRACE_SECS, |config| {
            config.push_grace_secs
        });
    Duration::from_secs(seconds)
}

impl super::Sessions {
    /// The context the daemon's pushes read the devices from: the bridge's
    /// store, where they registered.
    pub(super) fn push_context(&self) -> Arc<dyn PushContext> {
        Arc::new(BridgeContext {
            rho_home: self.rho_home.clone(),
        })
    }
}

impl super::LoadedSession {
    /// Links the session to push with `context` and a grace period of
    /// `grace`, as the daemon does as it loads one with its settings': for
    /// tests that load sessions themselves.
    #[cfg(test)]
    pub(super) fn link_push(
        &self,
        push: Arc<Push>,
        context: Arc<dyn PushContext>,
        grace: Duration,
    ) {
        let _ = self.push.set(SessionPush {
            grace: Some(grace),
            ..SessionPush::new(push, context)
        });
    }

    /// The session's id as the wire names it.
    fn wire_id(&self) -> rho_protocol::SessionId {
        rho_protocol::SessionId::new(self.id.as_str())
    }

    /// Publishes `events`, one change of the session's input requests, and
    /// schedules the push of a waiting spell the change started. While push
    /// is off it does nothing beyond the feed's own check of its requests.
    pub(super) fn publish_inputs(self: &Arc<Self>, events: Vec<rho_protocol::SessionEvent>) {
        if let Some(started) = self.feed.publish_inputs(events) {
            self.schedule_push(started);
        }
    }

    /// Schedules the push of spell `started`: after the grace period it goes
    /// if push is still on, the spell is still under way and its request
    /// still waits on the person. If it tells no one, the spell that
    /// starts then is scheduled in turn. Builds nothing while push is off.
    pub(super) fn schedule_push(self: &Arc<Self>, started: super::feed::Spell) {
        let Some(session_push) = self.push.get() else {
            return;
        };
        if !session_push.push.is_on() {
            return;
        }
        let due = due_for(&self.wire_id(), &started.request);
        let started = Arc::new(started);
        let (waiting, titled) = (Arc::downgrade(self), Arc::downgrade(self));
        let (session, spell) = (Arc::downgrade(self), Arc::clone(&started));
        // Read as the spell starts, so a change applies to the next one.
        let settings = Arc::clone(&self.settings);
        let fixed = session_push.grace;
        let grace = async move {
            match fixed {
                Some(fixed) => fixed,
                None => grace_period(&settings).await,
            }
        };
        let push_task = session_push.push.schedule(
            due,
            Arc::clone(&session_push.context),
            Arc::clone(&session_push.sending),
            grace,
            move || {
                waiting
                    .upgrade()
                    .is_some_and(|session| session.feed.begin_push(&started))
            },
            move || titled.upgrade().and_then(|session| session.feed.name()),
        );
        let Some(push_task) = push_task else {
            return;
        };
        tokio::spawn(async move {
            let Ok(Some(Reach::Nobody)) = push_task.await else {
                return;
            };
            if let Some(session) = session.upgrade() {
                if let Some(next) = session.feed.push_missed(&spell) {
                    session.schedule_push(next);
                }
            }
        });
    }
}

#[cfg(test)]
#[path = "push_tests.rs"]
mod tests;
