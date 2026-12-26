//! The notifications of a live link's connection, routed by session, so
//! session control can observe a linked machine's session over the one
//! connection the link keeps (`session_control::follow`).
//!
//! A daemon keeps one attachment per session per connection, so two
//! observers of one session on a shared connection would replace each
//! other's. [`SessionRoutes::observe`] so lets one observer of a session
//! at a time have its route: a second waits for the first to let go, as
//! each observation ends with its `wait` or `read`, for a while at most.
//! A `read` lets go within a linked machine's answer, but a `wait` may hold
//! the session for its whole timeout, up to 50 s: a call behind it is told
//! the session is busy, rather than held past its own bounds.
//! A route detaches its session before the next observer has it, however
//! its observation ended, so no attachment it left streams into the next
//! one's. Observers of different sessions share the connection freely.

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use rho_protocol::{
    methods::SessionDetach, Client, DaemonNotification, Notifications, SessionDetachParams,
    SessionId,
};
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
    /// Whether the connection's routing ended: a route opened after it hears
    /// nothing, so it reads as closed at once.
    ended: bool,
}

/// One observer's route of a session's notifications, on the connection
/// `client` is. Dropping it detaches the session, then frees it for the
/// next observer.
pub(crate) struct Route {
    receiver: mpsc::UnboundedReceiver<DaemonNotification>,
    routes: Arc<SessionRoutes>,
    client: Arc<Client>,
    session: SessionId,
    /// Taken by the detach its drop sends, which holds it until answered.
    turn: Option<OwnedMutexGuard<()>>,
    /// How long the detach holds the session from its next observer at
    /// most: as long as the route waited for it.
    within: Duration,
}

/// Another observer held the session for all the time a route waited.
#[derive(Debug)]
pub(crate) struct Busy;

impl SessionRoutes {
    /// The route of `session`'s notifications on `client`'s connection,
    /// once no other observer of it holds one, waiting `within` at most.
    pub(crate) async fn observe(
        self: &Arc<Self>,
        client: &Arc<Client>,
        session: &SessionId,
        within: Duration,
    ) -> Result<Route, Busy> {
        let turn = {
            let mut routes = self.lock();
            // A turn only this map holds guards nothing.
            routes.turns.retain(|_, turn| Arc::strong_count(turn) > 1);
            Arc::clone(routes.turns.entry(session.clone()).or_default())
        };
        let turn = tokio::time::timeout(within, turn.lock_owned())
            .await
            .map_err(|_elapsed| Busy)?;
        let (sender, receiver) = mpsc::unbounded_channel();
        {
            let mut routes = self.lock();
            if !routes.ended {
                routes.senders.insert(session.clone(), sender);
            }
        }
        Ok(Route {
            receiver,
            routes: Arc::clone(self),
            client: Arc::clone(client),
            session: session.clone(),
            turn: Some(turn),
            within,
        })
    }

    /// Routes `notifications` until the connection ends, then closes every
    /// route. Dropping the future closes them too, polled or not: a link's
    /// teardown aborts it with the link's other tasks, often before it read
    /// the connection's end, and a route left open then waited forever.
    pub(crate) fn serve(
        self: Arc<Self>,
        mut notifications: Notifications,
        jobs: Option<mpsc::Sender<rho_protocol::JobChangedParams>>,
    ) -> impl Future<Output = ()> + Send {
        let closing = CloseOnDrop(self);
        async move {
            let routes = &closing.0;
            while let Some(notification) = notifications.recv().await {
                if let DaemonNotification::JobChanged(change) = notification {
                    if let Some(sender) = &jobs {
                        let _ = sender.send(change).await;
                    }
                    continue;
                }
                let session = match &notification {
                    DaemonNotification::SessionEventEnvelope(event) => &event.params.session,
                    DaemonNotification::SessionDetached(params) => &params.session,
                    // Nothing here asks for any other.
                    _ => continue,
                };
                if let Some(sender) = routes.lock().senders.get(session) {
                    let _ = sender.send(notification);
                }
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Routes> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Closes every route of a connection when its routing ends, however it
/// ends: a route opened after reads as closed at once.
struct CloseOnDrop(Arc<SessionRoutes>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        let mut routes = self.0.lock();
        routes.ended = true;
        routes.senders.clear();
    }
}

impl Route {
    /// The session's next notification; `None` once the connection's
    /// routing ended.
    pub(crate) async fn recv(&mut self) -> Option<DaemonNotification> {
        self.receiver.recv().await
    }
}

impl Drop for Route {
    // Detaching even a session its observer never attached, as when its
    // observe went unanswered, costs a refusal at most.
    fn drop(&mut self) {
        self.routes.lock().senders.remove(&self.session);
        let (Some(turn), Ok(runtime)) = (self.turn.take(), tokio::runtime::Handle::try_current())
        else {
            return;
        };
        let (client, within) = (Arc::clone(&self.client), self.within);
        let params = SessionDetachParams {
            session: self.session.clone(),
        };
        runtime.spawn(async move {
            let _ = tokio::time::timeout(within, client.request::<SessionDetach>(&params)).await;
            drop(turn);
        });
    }
}

#[cfg(test)]
#[path = "routes_tests.rs"]
mod tests;
