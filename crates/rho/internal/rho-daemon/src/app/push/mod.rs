//! Push notifications from the daemon to the devices registered for them
//! (`docs/push.md`).
//!
//! Off means off: with no setup ([`setup`]), [`Push`] holds nothing and
//! opens no connection to Apple, and a spell builds no push: the feed's own
//! check of its open requests is all a change costs. Once set up, each
//! waiting spell of a session sends one notification per registered device,
//! sealed to its key, after the grace period ([`trigger`]), through a
//! [`PushSender`] ([`sender`]). What waits on a session's surfaces sends its
//! own kind, which the session's job decides (`daemon_host::jobs`'s
//! `registry_waiting.rs`).

pub(crate) mod fingerprint;
pub(crate) mod jwt;
pub(crate) mod sender;
pub mod setup;
pub(crate) mod trigger;

#[cfg(test)]
mod test_key;

use std::{
    future::Future,
    sync::{Arc, RwLock},
    time::Duration,
};

use anyhow::Context as _;
use rho_daemon_link::daemon::DaemonPaths;
use rho_protocol::{
    seal_push, seal_surface_push, PushContent, SealedPush, SessionId, SurfacePushContent,
};
use rho_sessions::credential_store::DaemonCredentialStore;
use serde_json::json;

pub use sender::Sent;
pub(crate) use sender::{PushSender, SharedSender};
use trigger::{Category, Due};

/// One device a notification goes to, as its registration holds it.
#[derive(Clone)]
pub(crate) struct Target {
    /// The device's token name, for logs and to drop a dead registration.
    pub(crate) device: String,
    pub(crate) token: String,
    pub(crate) environment: rho_protocol::PushEnvironment,
    pub(crate) key: String,
}

/// Where push finds its devices: those registered, a way to drop a dead
/// one, and the machine's name. The daemon and `rho daemon push test` use
/// [`BridgeContext`]; tests use memory. `targets`
/// and `unregister` may block on the store, so [`send_to`] and its caller
/// call them off the async workers.
pub(crate) trait PushContext: Send + Sync + 'static {
    /// The devices registered for push now.
    fn targets(&self) -> anyhow::Result<Vec<Target>>;
    /// Drops `device`'s registration, whose push token APNs refused as
    /// dead, if it still holds `token`.
    fn unregister(&self, device: &str, token: &str) -> anyhow::Result<()>;
    /// The machine's name, as the clear alert shows it.
    fn machine(&self) -> String;
}

/// [`PushContext`] over the devices registered in the store the bridge
/// running on `rho_home` reads its tokens from, opened at each read, as
/// `rho/device/*` opens it (`daemon_http::bridge_store`): the daemon's own
/// store may be another, which holds none of them. With no bridge running,
/// no device is registered.
pub(crate) struct BridgeContext {
    pub(crate) rho_home: std::path::PathBuf,
}

impl PushContext for BridgeContext {
    fn targets(&self) -> anyhow::Result<Vec<Target>> {
        match crate::app::daemon_http::bridge_store::open(&self.rho_home)? {
            Some(store) => crate::app::daemon_http::devices::push_targets(store.as_ref()),
            None => Ok(Vec::new()),
        }
    }

    fn unregister(&self, device: &str, token: &str) -> anyhow::Result<()> {
        match crate::app::daemon_http::bridge_store::open(&self.rho_home)? {
            Some(store) => {
                crate::app::daemon_http::devices::drop_dead_push(store.as_ref(), device, token)
                    .map(drop)
            }
            None => Ok(()),
        }
    }

    fn machine(&self) -> String {
        crate::app::daemon_http::device_pair::machine_name()
    }
}

/// The registered devices `context` names, read off the async workers.
pub(crate) async fn read_targets(context: &Arc<dyn PushContext>) -> anyhow::Result<Vec<Target>> {
    let reading = Arc::clone(context);
    tokio::task::spawn_blocking(move || reading.targets()).await?
}

/// Push on this daemon: off until set up, then the sender it sends
/// through. It keeps no state about sessions: the feed decides when a
/// waiting spell starts and whether its request still waits
/// ([`trigger`]), so turning push off and on loses nothing.
#[derive(Default)]
pub(crate) struct Push {
    sender: RwLock<Option<SharedSender>>,
    /// Held across a [`Self::reload`]'s read and set, so a slow read, as
    /// at the daemon's start waiting on a keychain, never sets a setup over
    /// a later reload's.
    reloading: std::sync::Mutex<()>,
}

impl Push {
    /// Turns push on, sending through `sender`, or off with `None`. A push
    /// waiting out its grace period checks again before it sends, so one
    /// turned off meanwhile sends nothing.
    pub(crate) fn set(&self, sender: Option<SharedSender>) {
        *self
            .sender
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = sender;
    }

    /// The sender, while push is on.
    fn sender(&self) -> Option<SharedSender> {
        self.sender
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Whether push is set up.
    pub(crate) fn is_on(&self) -> bool {
        self.sender().is_some()
    }

    /// Sends the push a waiting spell made `due` once `grace` resolves, if
    /// push is still on and `begin` lets it go, to the devices `context` names
    /// then; `title` gives the session's title then. `begin` is called once,
    /// just before the push goes: it says whether the request still waits on
    /// the person, and if so records its push as gone. `sending`, the
    /// session's, lets one of its pushes go at a time. Returns the task, which
    /// gives whom the push reached: `Nobody` also if its request was answered
    /// first, `None` if push was off by then. No task while push is off.
    pub(crate) fn schedule(
        self: &Arc<Self>,
        due: Due,
        context: Arc<dyn PushContext>,
        sending: Arc<tokio::sync::Mutex<()>>,
        grace: impl Future<Output = Duration> + Send + 'static,
        begin: impl FnOnce() -> bool + Send + 'static,
        title: impl Fn() -> Option<String> + Send + 'static,
    ) -> Option<tokio::task::JoinHandle<Option<Reach>>> {
        self.sender()?;
        let push = Arc::clone(self);
        Some(tokio::spawn(async move {
            tokio::time::sleep(grace.await).await;
            if !push.is_on() {
                return None;
            }
            let _one_at_a_time = sending.lock().await;
            if !begin() {
                // It told no one, so it must not hold back the requests that
                // still wait.
                tracing::debug!(target: "rho_coding_agent::app::push", session = %due.session.as_str(), "answered before its push went");
                return Some(Reach::Nobody);
            }
            let title = title().unwrap_or_default();
            let notification = Notification::request(&due, &title);
            Some(push.send(&notification, &context).await)
        }))
    }

    /// Sends `notification` to the devices `context` names now, if push is
    /// on, and says whether any got it. Logs why one didn't.
    pub(crate) async fn send(
        &self,
        notification: &Notification,
        context: &Arc<dyn PushContext>,
    ) -> Reach {
        let Some(sender) = self.sender() else {
            return Reach::Nobody;
        };
        let targets = match read_targets(context).await {
            Ok(targets) => targets,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::push", "could not read the devices registered for push: {error:#}");
                return Reach::Nobody;
            }
        };
        if targets.is_empty() {
            tracing::warn!(target: "rho_coding_agent::app::push", "could not push a notification: no device is registered for push");
        }
        let deliveries = send_to(notification, targets, sender.as_ref(), context).await;
        match deliveries.iter().any(|to| to.sent == Sent::Delivered) {
            true => Reach::Device,
            false => Reach::Nobody,
        }
    }
}

/// Whom a push reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// At least one device: Apple took it for that one.
    Device,
    Nobody,
}

/// One notification, before it is sealed to a device.
pub(crate) struct Notification {
    session: SessionId,
    /// What iOS picks the notification's actions by.
    category: &'static str,
    /// Which earlier notification it replaces: the last with the same.
    collapse_id: String,
    /// `None` when none fits: the device shows the clear alert alone.
    content: Option<Content>,
}

/// What a device opens, by what the notification is about.
enum Content {
    Request(PushContent),
    Surfaces(SurfacePushContent),
}

impl Notification {
    /// About the request `due` names, of a session titled `title`.
    pub(crate) fn request(due: &Due, title: &str) -> Self {
        Self {
            session: due.session.clone(),
            category: due.category.aps(),
            collapse_id: match due.category {
                Category::Bot => crate::app::http_guard::sha256_hex(&format!(
                    "the bot in {}",
                    due.session.as_str()
                )),
                Category::Approval | Category::Plan | Category::Question | Category::Secret => {
                    hashed_id(&due.session)
                }
            },
            content: due.content(title).map(Content::Request),
        }
    }

    /// About `question`, which waits on a surface of `session`, titled
    /// `title`. It replaces an earlier one of its kind, never one about a
    /// request, which may be answered from the lock screen.
    pub(crate) fn surfaces(session: SessionId, title: &str, question: &str) -> Self {
        let content = SurfacePushContent::new(session.clone(), title, question);
        Self {
            // No app offers an action for it: there is no request to answer.
            category: "rho.surface",
            collapse_id: crate::app::http_guard::sha256_hex(&format!(
                "surfaces of {}",
                session.as_str()
            )),
            content: content
                .fit(rho_protocol::PUSH_CONTENT_MAX_BYTES)
                .map(Content::Surfaces),
            session,
        }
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

/// Sends a sample notification now to `device`, or to every registered
/// device, as the daemon would, for `rho daemon push test`. Returns what
/// APNs answered for each.
pub async fn send_sample(device: Option<&str>) -> anyhow::Result<Vec<Delivery>> {
    let sender = sender_from(&DaemonCredentialStore, sender::Endpoints::apple())?
        .context("push is not set up; run `rho daemon push setup` first")?;
    // Where the devices registered: the bridge's store, not the daemon's.
    let context: Arc<dyn PushContext> = Arc::new(BridgeContext {
        rho_home: DaemonPaths::of_this_process()?.home,
    });
    let mut targets = read_targets(&context).await?;
    anyhow::ensure!(
        !targets.is_empty(),
        "no device is registered for push yet, or no bridge is running to read its devices from"
    );
    if let Some(device) = device {
        targets.retain(|target| target.device == device);
        anyhow::ensure!(
            !targets.is_empty(),
            "device {device:?} is not registered for push; `rho daemon token list` names the paired devices"
        );
    }
    // Sealed as a real one is, so the device's extension is tested too. It
    // names no session the daemon has, so an answer to it is refused.
    let due = Due {
        session: SessionId::new("rho-push-test"),
        request: rho_protocol::InputRequestId(0),
        fingerprint: Some(rho_protocol::AskFingerprint::new("rho-push-test")),
        category: Category::Question,
        question: "A test notification from rho daemon push test".to_owned(),
        choices: None,
    };
    let sample = Notification::request(&due, "Push test");
    Ok(send_to(&sample, targets, sender.as_ref(), &context).await)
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
        let _reloading = self
            .reloading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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

/// What became of one device's push.
#[derive(Debug)]
pub struct Delivery {
    pub device: String,
    pub sent: Sent,
}

/// Sends `notification` to `targets`, and acts on each answer
/// ([`report`]), dropping a dead registration off the async workers.
/// Returns what became of each, for `rho daemon push test`.
pub(crate) async fn send_to(
    notification: &Notification,
    targets: Vec<Target>,
    sender: &dyn PushSender,
    context: &Arc<dyn PushContext>,
) -> Vec<Delivery> {
    let machine = context.machine();
    let mut deliveries = Vec::new();
    for target in targets {
        let body = body(&machine, notification, &target.key);
        let outgoing = sender::Outgoing {
            device_token: target.token.clone(),
            environment: target.environment,
            body,
            collapse_id: notification.collapse_id.clone(),
        };
        let sent = sender.send(outgoing).await;
        report(&sent, &target, context).await;
        deliveries.push(Delivery {
            device: target.device,
            sent,
        });
    }
    deliveries
}

/// Acts on what became of a push to `target`, logging neither its token
/// nor the payload: a dead token drops the device's registration, off the
/// async workers.
async fn report(sent: &Sent, target: &Target, context: &Arc<dyn PushContext>) {
    match sent {
        Sent::Delivered => {
            tracing::info!(target: "rho_coding_agent::app::push", device = %target.device, "pushed a notification")
        }
        Sent::Unregistered => {
            tracing::warn!(target: "rho_coding_agent::app::push",
                device = %target.device,
                "APNs refused the device's push token as no longer valid; dropping its registration"
            );
            let (context, device, token) = (
                Arc::clone(context),
                target.device.clone(),
                target.token.clone(),
            );
            let dropped = tokio::task::spawn_blocking(move || context.unregister(&device, &token))
                .await
                .map_err(anyhow::Error::from)
                .and_then(|dropped| dropped);
            if let Err(error) = dropped {
                tracing::warn!(target: "rho_coding_agent::app::push", device = %target.device, "could not drop the registration: {error:#}");
            }
        }
        Sent::Failed(why) => {
            tracing::warn!(target: "rho_coding_agent::app::push", device = %target.device, "could not push a notification: {why}");
        }
    }
}

/// The most bytes APNs takes in one notification.
const APNS_MAX_BYTES: usize = 4096;

/// The notification's JSON: the clear alert, and its content sealed to
/// `key` under `rho`. The sealed part is left out when there is no content
/// that fits, the key does not seal, or, as a last check, the whole would
/// pass APNs's 4 KB, as with a very long machine name: the device then
/// shows the clear alert alone rather than nothing.
fn body(machine: &str, notification: &Notification, key: &str) -> String {
    let sealed = notification.content.as_ref().map(|content| match content {
        Content::Request(content) => seal_push(key, content),
        Content::Surfaces(content) => seal_surface_push(key, content),
    });
    let sealed: Option<SealedPush> = sealed.and_then(|sealed| {
        sealed
            .inspect_err(|error| {
                tracing::warn!(target: "rho_coding_agent::app::push", "could not seal a push to the device's key: {error}");
            })
            .ok()
    });
    let mut body = json!({
        "aps": {
            "alert": {"title": machine, "body": "Needs you"},
            "mutable-content": 1,
            "category": notification.category,
            "thread-id": hashed_id(&notification.session),
        }
    });
    if let Some(sealed) = sealed {
        body["rho"] = json!(sealed);
        if body.to_string().len() > APNS_MAX_BYTES {
            tracing::warn!(target: "rho_coding_agent::app::push", "a push was over 4 KB with its sealed content; sending the alert alone");
            if let Some(object) = body.as_object_mut() {
                object.remove("rho");
            }
        }
    }
    body.to_string()
}

/// The session's id as `thread-id`, and a request's `apns-collapse-id`,
/// carry it, at most 64 bytes: the id when it fits, else its SHA-256, so its
/// pushes group and a newer one about a request replaces an older.
fn hashed_id(session: &SessionId) -> String {
    let id = session.as_str();
    if id.len() <= 64 {
        return id.to_owned();
    }
    crate::app::http_guard::sha256_hex(id)
}

#[cfg(test)]
#[path = "push_tests.rs"]
mod tests;
