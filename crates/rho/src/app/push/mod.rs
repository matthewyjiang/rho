//! Push notifications from the daemon to the devices registered for them
//! (`docs/push.md`).
//!
//! Off means off: with no setup ([`setup`]), [`Push`] holds nothing, opens
//! no connection to Apple and does nothing per input request but check an
//! empty slot. Once set up, each waiting spell of a session sends one
//! notification per registered device, sealed to its key, after the grace
//! period ([`trigger`]), through a [`PushSender`] ([`sender`]).

pub(crate) mod cli;
pub(crate) mod jwt;
pub(crate) mod sender;
pub(crate) mod setup;
pub(crate) mod trigger;

#[cfg(test)]
mod test_key;

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, RwLock},
    time::Duration,
};

use rho_protocol::{seal_push, SealedPush, SessionId};
use serde_json::json;

pub(crate) use sender::{PushSender, Sent, SharedSender};
use trigger::{Due, Spells};

/// One device a notification goes to, as its registration holds it.
#[derive(Clone)]
pub(crate) struct Target {
    /// The device's token name, for logs and to drop a dead registration.
    pub(crate) device: String,
    pub(crate) token: String,
    pub(crate) environment: rho_protocol::PushEnvironment,
    pub(crate) key: String,
}

/// What the daemon pushes with: the devices registered, a way to drop a
/// dead one, the machine's name, and the session's title. The daemon
/// implements it over its credential store and sessions; tests over
/// memory.
pub(crate) trait PushContext: Send + Sync + 'static {
    /// The devices registered for push now.
    fn targets(&self) -> anyhow::Result<Vec<Target>>;
    /// Drops `device`'s registration, whose push token APNs refused as
    /// dead, if it still holds `token`.
    fn unregister(&self, device: &str, token: &str) -> anyhow::Result<()>;
    /// The machine's name, as the clear alert shows it.
    fn machine(&self) -> String;
    /// The grace period, read when a spell starts, so a change applies to
    /// the next one.
    fn grace(&self) -> Pin<Box<dyn Future<Output = Duration> + Send + '_>>;
}

/// Sends with `sender` to what each push's context names.
struct Active {
    sender: SharedSender,
}

/// Push on this daemon: off until set up, and the waiting spells it
/// follows once on.
#[derive(Default)]
pub(crate) struct Push {
    active: RwLock<Option<Arc<Active>>>,
    spells: Arc<Spells>,
}

impl Push {
    /// Turns push on, sending through `sender`, or off with `None`. A push
    /// already waiting out its grace period sends through the sender it
    /// started with.
    pub(crate) fn set(&self, sender: Option<SharedSender>) {
        *self
            .active
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            sender.map(|sender| Arc::new(Active { sender }));
    }

    /// Whether push is set up.
    pub(crate) fn is_on(&self) -> bool {
        self.active
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    /// Hears one change of `session`'s input requests. With push off it
    /// returns at once. Otherwise a spell that starts schedules its push,
    /// which waits out the grace period and goes only if its request is
    /// still open then; `title` gives the session's title at that moment.
    pub(crate) fn notice(
        &self,
        session: &SessionId,
        events: &[rho_protocol::SessionEvent],
        context: Arc<dyn PushContext>,
        title: impl Fn() -> Option<String> + Send + 'static,
    ) {
        self.notice_then(session, events, context, title);
    }

    /// [`Self::notice`], returning the task that sends the push a spell
    /// started, if it started one: tests wait on it.
    fn notice_then(
        &self,
        session: &SessionId,
        events: &[rho_protocol::SessionEvent],
        context: Arc<dyn PushContext>,
        title: impl Fn() -> Option<String> + Send + 'static,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let active = self
            .active
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()?;
        let due = self.spells.follow(session, events)?;
        Some(self.schedule(active, due, context, title))
    }

    /// Hears that questions of `session`, which a session held, came back
    /// to the person (see [`trigger::Spells::follow_returned`]): a spell
    /// that starts schedules its push as [`Self::notice`] does.
    pub(crate) fn notice_returned(
        &self,
        session: &SessionId,
        returned: &[trigger::Returned<'_>],
        context: Arc<dyn PushContext>,
        title: impl Fn() -> Option<String> + Send + 'static,
    ) {
        self.notice_returned_then(session, returned, context, title);
    }

    /// [`Self::notice_returned`], returning the task that sends the push a
    /// spell started, if it started one: tests wait on it.
    fn notice_returned_then(
        &self,
        session: &SessionId,
        returned: &[trigger::Returned<'_>],
        context: Arc<dyn PushContext>,
        title: impl Fn() -> Option<String> + Send + 'static,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let active = self
            .active
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()?;
        let due = self.spells.follow_returned(session, returned)?;
        Some(self.schedule(active, due, context, title))
    }

    /// Sends `due` once its grace period passes, if its request still
    /// keeps the session waiting.
    fn schedule(
        &self,
        active: Arc<Active>,
        due: Due,
        context: Arc<dyn PushContext>,
        title: impl Fn() -> Option<String> + Send + 'static,
    ) -> tokio::task::JoinHandle<()> {
        let spells = Arc::clone(&self.spells);
        tokio::spawn(async move {
            tokio::time::sleep(context.grace().await).await;
            if !spells.still_open(&due.session, due.request) {
                tracing::debug!(session = %due.session.as_str(), "answered within the push grace period");
                return;
            }
            let title = title().unwrap_or_default();
            send_due(&due, &title, active.sender.as_ref(), context.as_ref()).await;
        })
    }

    /// Forgets `session`'s spell, as when it unloads.
    pub(crate) fn forget(&self, session: &SessionId) {
        self.spells.forget(session);
    }
}

/// The sender push's setup in `store` makes, to `endpoints`; `None` when
/// push is not set up.
pub(crate) fn sender_from(
    store: &dyn rho_providers::credentials::CredentialStore,
    endpoints: sender::Endpoints,
) -> anyhow::Result<Option<SharedSender>> {
    let Some(apns) = setup::load(store)? else {
        return Ok(None);
    };
    let signer = jwt::Signer::new(&apns.key_pem, &apns.key_id, &apns.team_id)?;
    let sender = sender::ApnsSender::new(signer, apns.topic, endpoints)?;
    Ok(Some(Arc::new(sender)))
}

impl Push {
    /// Reads push's setup from `store` again and turns push on or off to
    /// match: what the daemon does at start and on
    /// `rho/device/push/reload`. A setup that does not read leaves push off
    /// and says why.
    pub(crate) fn reload(
        &self,
        store: &dyn rho_providers::credentials::CredentialStore,
        endpoints: sender::Endpoints,
    ) -> anyhow::Result<bool> {
        match sender_from(store, endpoints) {
            Ok(sender) => {
                let on = sender.is_some();
                self.set(sender);
                Ok(on)
            }
            Err(error) => {
                self.set(None);
                Err(error)
            }
        }
    }
}

/// Sends `due`, titled `title`, to every registered device.
pub(crate) async fn send_due(
    due: &Due,
    title: &str,
    sender: &dyn PushSender,
    context: &dyn PushContext,
) {
    let targets = match context.targets() {
        Ok(targets) => targets,
        Err(error) => {
            tracing::warn!("could not read the devices registered for push: {error:#}");
            return;
        }
    };
    let content = due.content(title);
    let machine = context.machine();
    for target in targets {
        let body = body(&machine, due, content.as_ref(), &target.key);
        let outgoing = sender::Outgoing {
            device_token: target.token.clone(),
            environment: target.environment,
            body,
            collapse_id: collapse_id(&due.session),
        };
        report(sender.send(outgoing).await, &target, context);
    }
}

/// Acts on what became of a push to `target`, logging neither its token
/// nor the payload.
pub(crate) fn report(sent: Sent, target: &Target, context: &dyn PushContext) {
    match sent {
        Sent::Delivered => tracing::info!(device = %target.device, "pushed a notification"),
        Sent::Unregistered => {
            tracing::warn!(
                device = %target.device,
                "APNs refused the device's push token as no longer valid; dropping its registration"
            );
            if let Err(error) = context.unregister(&target.device, &target.token) {
                tracing::warn!(device = %target.device, "could not drop the registration: {error:#}");
            }
        }
        Sent::Failed(why) => {
            tracing::warn!(device = %target.device, "could not push a notification: {why}");
        }
    }
}

/// The notification's JSON: the clear alert, and `content` sealed to
/// `key` under `rho`, left out when there is no content that fits or the
/// key does not seal.
pub(crate) fn body(
    machine: &str,
    due: &Due,
    content: Option<&rho_protocol::PushContent>,
    key: &str,
) -> String {
    let sealed: Option<SealedPush> = content.and_then(|content| match seal_push(key, content) {
        Ok(sealed) => Some(sealed),
        Err(error) => {
            tracing::warn!("could not seal a push to the device's key: {error}");
            None
        }
    });
    let mut body = json!({
        "aps": {
            "alert": {"title": machine, "body": "Needs you"},
            "mutable-content": 1,
            "category": due.category.aps(),
            "thread-id": due.session.as_str(),
        }
    });
    if let Some(sealed) = sealed {
        body["rho"] = json!(sealed);
    }
    body.to_string()
}

/// `apns-collapse-id`, at most 64 bytes: the session's id when it fits,
/// else its hash, so a newer push about it replaces an older.
fn collapse_id(session: &SessionId) -> String {
    let id = session.as_str();
    if id.len() <= 64 {
        return id.to_owned();
    }
    crate::app::http_guard::sha256_hex(id)
}

#[cfg(test)]
#[path = "push_tests.rs"]
mod tests;
