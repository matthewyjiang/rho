//! The sessions' side of push notifications (`app/push`): each change of a
//! loaded session's input requests goes to [`crate::app::push::Push`],
//! which does nothing while push is off.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use crate::{
    app::{
        daemon_http::{device_pair::machine_name, devices},
        push::{Push, PushContext, Target},
    },
    credential_store::UntrackedCredentialStore,
};

/// Where a session's changes go to push.
pub(super) struct SessionPush {
    push: Arc<Push>,
    context: Arc<dyn PushContext>,
}

impl SessionPush {
    pub(super) fn new(push: Arc<Push>, context: Arc<dyn PushContext>) -> Self {
        Self { push, context }
    }
}

/// What the daemon pushes with: the devices registered in its credential
/// store, this machine's name, and the grace period its settings give.
pub(super) struct StorePushContext {
    settings: Arc<super::ConfigStore>,
}

impl PushContext for StorePushContext {
    fn grace(&self) -> Pin<Box<dyn Future<Output = Duration> + Send + '_>> {
        Box::pin(async move {
            // A config that does not load keeps the default.
            let seconds = self.settings.agent_config().await.map_or(
                crate::app::push::trigger::DEFAULT_GRACE.as_secs(),
                |config| config.push_grace_secs,
            );
            Duration::from_secs(seconds)
        })
    }

    fn targets(&self) -> anyhow::Result<Vec<Target>> {
        devices::push_targets(&UntrackedCredentialStore)
    }

    fn unregister(&self, device: &str, token: &str) -> anyhow::Result<()> {
        devices::drop_dead_push(device, token).map(drop)
    }

    fn machine(&self) -> String {
        machine_name()
    }
}

impl super::Sessions {
    /// The context the daemon's pushes read the devices from.
    pub(super) fn push_context(&self) -> Arc<dyn PushContext> {
        Arc::new(StorePushContext {
            settings: Arc::clone(&self.settings),
        })
    }
}

impl super::LoadedSession {
    /// Links the session to push with `context`, as the daemon does as it
    /// loads one: for tests that load sessions themselves.
    #[cfg(test)]
    pub(super) fn link_push(&self, push: Arc<Push>, context: Arc<dyn PushContext>) {
        let _ = self.push.set(SessionPush::new(push, context));
    }

    /// Hands one change of the session's input requests, `events`, to
    /// push. Cheap while push is off.
    pub(super) fn notice_inputs(self: &Arc<Self>, events: &[rho_protocol::SessionEvent]) {
        let Some(session_push) = self.push.get() else {
            return;
        };
        let session = Arc::downgrade(self);
        session_push.push.notice(
            &rho_protocol::SessionId::new(self.id.as_str()),
            events,
            Arc::clone(&session_push.context),
            move || session.upgrade().and_then(|session| session.feed.name()),
        );
    }

    /// Gives the questions `requests` to the person: moves those `holder`
    /// still holds, telling clients, then hands them to push as questions
    /// now waiting on the person, as [`Self::notice_inputs`] does for one
    /// that opened theirs. Cheap while push is off.
    pub(super) fn return_held(
        self: &Arc<Self>,
        requests: &[rho_protocol::InputRequestId],
        holder: &rho_protocol::SessionId,
    ) {
        let moved: Vec<_> = self
            .feed
            .move_held(requests, holder, /*to*/ None)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let Some(session_push) = self.push.get() else {
            return;
        };
        if moved.is_empty() {
            return;
        }
        let open = self.feed.open_requests(&moved);
        let returned: Vec<_> = open
            .iter()
            .map(|request| crate::app::push::trigger::Returned { request })
            .collect();
        let session = Arc::downgrade(self);
        session_push.push.notice_returned(
            &rho_protocol::SessionId::new(self.id.as_str()),
            &returned,
            Arc::clone(&session_push.context),
            move || session.upgrade().and_then(|session| session.feed.name()),
        );
    }

    /// Forgets the session's spell, as it unloads.
    pub(super) fn forget_push(&self) {
        if let Some(session_push) = self.push.get() {
            session_push
                .push
                .forget(&rho_protocol::SessionId::new(self.id.as_str()));
        }
    }
}
