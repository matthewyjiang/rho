//! The notifications of a live link's connection, routed by session, so
//! session control can observe a linked machine's session over the one
//! connection the link keeps (`session_control::follow`).
//!
//! A daemon keeps one attachment per session per connection, so two
//! observers of one session on a shared connection would replace each
//! other's. [`SessionRoutes::observe`] so lets one observer of a session
//! at a time have its route: a second waits for the first to let go, as
//! each observation ends with its `wait` or `read`. Observers of different
//! sessions share the connection freely.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_protocol::{DaemonNotification, Notifications, SessionId};
use tokio::sync::{mpsc, OwnedMutexGuard};

/// Where a live connection's session notifications go.
#[derive(Default)]
pub(crate) struct SessionRoutes {
    inner: Mutex<Routes>,
}

#[derive(Default)]
struct Routes {
    /// Each observed session's route.
    senders: HashMap<SessionId, mpsc::UnboundedSender<DaemonNotification>>,
    /// Each session's turn to be observed, which one observer holds at a
    /// time.
    turns: HashMap<SessionId, Arc<tokio::sync::Mutex<()>>>,
    /// Whether the connection ended: a route opened after it hears
    /// nothing, so it reads as closed at once.
    ended: bool,
}

/// One observer's route of a session's notifications. Dropping it frees
/// the session for the next observer.
pub(crate) struct Route {
    receiver: mpsc::UnboundedReceiver<DaemonNotification>,
    routes: Arc<SessionRoutes>,
    session: SessionId,
    _turn: OwnedMutexGuard<()>,
}

impl SessionRoutes {
    /// The route of `session`'s notifications, once no other observer of
    /// it holds one.
    pub(crate) async fn observe(self: &Arc<Self>, session: &SessionId) -> Route {
        let turn = {
            let mut routes = self.lock();
            // A turn only this map holds guards nothing.
            routes.turns.retain(|_, turn| Arc::strong_count(turn) > 1);
            Arc::clone(routes.turns.entry(session.clone()).or_default())
        };
        let turn = turn.lock_owned().await;
        let (sender, receiver) = mpsc::unbounded_channel();
        {
            let mut routes = self.lock();
            if !routes.ended {
                routes.senders.insert(session.clone(), sender);
            }
        }
        Route {
            receiver,
            routes: Arc::clone(self),
            session: session.clone(),
            _turn: turn,
        }
    }

    /// Routes `notifications` until the connection ends, then closes every
    /// route.
    pub(crate) async fn serve(self: Arc<Self>, mut notifications: Notifications) {
        while let Some(notification) = notifications.recv().await {
            let session = match &notification {
                DaemonNotification::SessionEvent(params) => &params.session,
                DaemonNotification::SessionDetached(params) => &params.session,
                // Nothing here asks for any other.
                _ => continue,
            };
            if let Some(sender) = self.lock().senders.get(session) {
                let _ = sender.send(notification);
            }
        }
        let mut routes = self.lock();
        routes.ended = true;
        routes.senders.clear();
    }

    fn lock(&self) -> MutexGuard<'_, Routes> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Route {
    /// The session's next notification; `None` once the connection ended.
    pub(crate) async fn recv(&mut self) -> Option<DaemonNotification> {
        self.receiver.recv().await
    }
}

impl Drop for Route {
    fn drop(&mut self) {
        self.routes.lock().senders.remove(&self.session);
    }
}
