//! One connection of this process to the rho daemon. Most frontends hold
//! one; the TUI opens another for the session it switches to, then drops
//! the old one.
//!
//! Every session the client attaches attaches on the same connection: the
//! daemon keeps one attachment per session, not per connection. The
//! connection opens on the first request that needs it, starting the daemon
//! when none runs, as `rho run --detach` does.
//!
//! One task per connection drains its notifications in order and routes
//! them: a session's events and detach to that session's route, a login's
//! prompt and outcome to the login waiting on them, settings and model
//! list changes to the settings route, and job changes to the jobs route. When the daemon closes
//! the connection, every route hears [`Routed::Lost`], and the next request
//! connects again. A session the daemon detached as restarting routes
//! itself again once the connection closed ([`Link::closed`]), then attaches
//! on the next one, which waits for the restarted daemon.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use rho_protocol::{
    display::NotificationInfo, methods::Method, BuildSkew, Client, ClientError,
    ConfigChangedParams, DaemonFeature, DaemonInfo, DaemonNotification, DetachReason, EntryId,
    JobChangedParams, LoginId, LoginOutcome, LoginPrompt, MessageOrigin, ModelList,
    ModelListRefresh, Notifications, Seq, SessionEvent, SessionId,
};
use rho_sdk::CancellationToken;
use tokio::sync::{mpsc, oneshot};

use crate::{
    app::daemon_cli::{self, Unreachable},
    daemon::{ConnectAs, Connection},
};

/// Why a request to the daemon failed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DaemonError {
    /// No daemon could be reached to send it to.
    #[error(transparent)]
    Unreachable(#[from] Unreachable),
    /// The daemon refused it, or the connection failed under it.
    #[error(transparent)]
    Request(#[from] ClientError),
}

/// What the router reads for a session.
pub(crate) enum Routed {
    /// One event of the session's stream, with its sequence number, the
    /// saved entry the stream showed everything up to as of it, when it
    /// says so, and, for a user message the person did not write, who did.
    Event {
        seq: Seq,
        event: SessionEvent,
        after_entry: Option<EntryId>,
        origin: Option<Box<MessageOrigin>>,
        /// A notification card's typed side.
        notification: Option<Box<NotificationInfo>>,
    },
    /// The daemon ended the session's attachment.
    Detached(DetachReason),
    /// The connection the session was attached on closed.
    Lost,
}

/// Where the router hands what it reads for one session, in order.
pub(crate) type SessionRoute = Box<dyn Fn(Routed) + Send>;

/// What the router hands the login in flight.
pub(crate) enum LoginEvent {
    Prompt {
        login: LoginId,
        prompt: LoginPrompt,
    },
    Finished {
        login: LoginId,
        outcome: LoginOutcome,
        /// The model lists the daemon fetched once it saved the login.
        refreshed: Vec<ModelListRefresh>,
    },
    Lost,
}

/// What the router hands the settings route: what the settings and model
/// lists this process read became.
pub(crate) enum SettingsChange {
    /// `rho/config/changed`.
    Config(ConfigChangedParams),
    /// `rho/model/changed`: the whole model list.
    Models(ModelList),
    /// `rho/shared/changed`: what this machine syncs is to be read again.
    Shared,
}

/// Where the router sends what it reads. Shared across connections, so a
/// session that reattaches after a reconnect keeps its route.
#[derive(Default)]
struct Routes {
    sessions: HashMap<SessionId, SessionRoute>,
    login: Option<mpsc::UnboundedSender<LoginEvent>>,
    /// Where `rho/config/changed` and `rho/model/changed` go, for the
    /// settings and models this process read.
    settings: Option<mpsc::UnboundedSender<SettingsChange>>,
    /// Where `rho/job/changed` goes, for the job list this process
    /// follows.
    jobs: Option<mpsc::UnboundedSender<JobChangedParams>>,
}

/// The daemon as this process reaches it. It has no default: each owner
/// says what its connections declare.
pub(crate) struct Daemon {
    link: tokio::sync::Mutex<Option<Arc<Link>>>,
    routes: Arc<Mutex<Routes>>,
    reach: daemon_cli::Reach,
    /// What its connections declare.
    connect_as: ConnectAs,
}

/// One open connection.
pub(crate) struct Link {
    client: Client,
    /// The daemon process the connection's hello reached.
    daemon: DaemonInfo,
    /// Set when that daemon is another build than this process.
    skew: Option<BuildSkew>,
    /// Whether that daemon answers a prompt sent again with its key as
    /// sent again ([`DaemonFeature::PromptRetries`]).
    answers_retries: bool,
    /// Whether that daemon applies a setup's system prompt
    /// ([`DaemonFeature::SystemPrompts`]).
    applies_system_prompts: bool,
    /// Whether that daemon opens a new session on its setup's model
    /// ([`DaemonFeature::SetupModels`]).
    applies_setup_models: bool,
    /// Whether that daemon follows a job list ([`DaemonFeature::JobChanges`]).
    follows_jobs: bool,
    /// Whether that daemon takes attachments in a steer
    /// ([`DaemonFeature::SteerAttachments`]).
    steers_attachments: bool,
    /// Cancelled by the router once the connection closed, after it handed
    /// every route [`Routed::Lost`].
    closed: CancellationToken,
    fences: mpsc::UnboundedSender<oneshot::Sender<()>>,
}

impl Daemon {
    /// A daemon for a person's frontend, which answers their sessions'
    /// approvals and questions, started when none runs.
    pub(crate) fn for_frontend() -> Self {
        Self::reaching(daemon_cli::Reach::StartIfNeeded, ConnectAs::Frontend)
    }

    /// A daemon for a person's frontend while one runs, never started.
    pub(crate) fn for_frontend_if_running() -> Self {
        Self::reaching(daemon_cli::Reach::Running, ConnectAs::Frontend)
    }

    /// A daemon reached as `reach` allows, by connections that declare
    /// what `connect_as` does.
    pub(crate) fn reaching(reach: daemon_cli::Reach, connect_as: ConnectAs) -> Self {
        Self {
            link: tokio::sync::Mutex::default(),
            routes: Arc::default(),
            reach,
            connect_as,
        }
    }

    /// The open connection, connecting first when there is none or the last
    /// one closed. The error names what failed, such as a daemon that could
    /// not start, with its log file.
    pub(crate) async fn link(&self) -> Result<Arc<Link>, Unreachable> {
        self.link_by(self.reach).await
    }

    /// As [`Self::link`], but never starts a daemon.
    pub(crate) async fn running_link(&self) -> Result<Arc<Link>, Unreachable> {
        self.link_by(daemon_cli::Reach::Running).await
    }

    async fn link_by(&self, reach: daemon_cli::Reach) -> Result<Arc<Link>, Unreachable> {
        let mut current = self.link.lock().await;
        if let Some(link) = current.as_ref().filter(|link| link.is_alive()) {
            return Ok(Arc::clone(link));
        }
        let link = self.open(daemon_cli::connect_with(reach, self.connect_as).await?);
        *current = Some(Arc::clone(&link));
        Ok(link)
    }

    /// The link on `connection`, whose notifications it routes.
    fn open(&self, connection: Connection) -> Arc<Link> {
        let Connection {
            client,
            notifications,
            hello,
        } = connection;
        let closed = CancellationToken::new();
        let (fences, fence_receiver) = mpsc::unbounded_channel();
        tokio::spawn(tokio::task::unconstrained(route(
            notifications.with_session_event_envelopes(),
            fence_receiver,
            Arc::clone(&self.routes),
            closed.clone(),
        )));
        let features = client.daemon_features();
        let answers_retries = features.contains(&DaemonFeature::PromptRetries);
        let applies_system_prompts = features.contains(&DaemonFeature::SystemPrompts);
        let applies_setup_models = features.contains(&DaemonFeature::SetupModels);
        let follows_jobs = features.contains(&DaemonFeature::JobChanges);
        let steers_attachments = features.contains(&DaemonFeature::SteerAttachments);
        Arc::new(Link {
            client,
            daemon: hello.daemon,
            skew: hello.skew,
            answers_retries,
            applies_system_prompts,
            applies_setup_models,
            follows_jobs,
            steers_attachments,
            closed,
            fences,
        })
    }

    /// A daemon already reached on `connection`, never started.
    #[cfg(test)]
    pub(crate) fn connected(connection: Connection) -> Self {
        let mut daemon = Self::for_frontend_if_running();
        *daemon.link.get_mut() = Some(daemon.open(connection));
        daemon
    }

    /// The open connection, if there is one; never connects. For requests
    /// that matter only to an attachment that still delivers, such as a
    /// detach or a cancel: a closed connection already ended it.
    pub(crate) async fn current(&self) -> Option<Arc<Link>> {
        let current = self.link.lock().await;
        current.as_ref().filter(|link| link.is_alive()).cloned()
    }

    /// Sends `M` on the open connection, connecting first if needed.
    pub(crate) async fn request<M: Method>(
        &self,
        params: &M::Params,
    ) -> Result<M::Result, DaemonError> {
        let link = self.link().await?;
        Ok(link.request::<M>(params).await?)
    }

    /// Routes session `session`'s notifications to `route`, replacing any
    /// earlier route.
    pub(crate) fn route(&self, session: &SessionId, route: SessionRoute) {
        lock(&self.routes).sessions.insert(session.clone(), route);
    }

    /// Routes session `session`'s notifications to the receiver this
    /// returns, replacing any earlier route.
    pub(crate) fn route_channel(&self, session: &SessionId) -> mpsc::UnboundedReceiver<Routed> {
        let (sender, routed) = mpsc::unbounded_channel();
        self.route(
            session,
            Box::new(move |routed| {
                let _ = sender.send(routed);
            }),
        );
        routed
    }

    /// Drops session `session`'s route; what the daemon still sends for it
    /// is discarded.
    pub(crate) fn unroute(&self, session: &SessionId) {
        lock(&self.routes).sessions.remove(session);
    }

    /// Routes login notifications to `sender`, replacing an earlier login's
    /// route. A connection runs one login at a time.
    pub(crate) fn route_login(&self, sender: mpsc::UnboundedSender<LoginEvent>) {
        lock(&self.routes).login = Some(sender);
    }

    pub(crate) fn unroute_login(&self) {
        lock(&self.routes).login = None;
    }

    /// Routes settings and model list changes to `sender`, replacing an
    /// earlier route.
    pub(crate) fn route_settings(&self, sender: mpsc::UnboundedSender<SettingsChange>) {
        lock(&self.routes).settings = Some(sender);
    }

    /// Routes job changes to `sender`, replacing an earlier route. The
    /// connection's end drops it, so the follower lists again on the next.
    pub(crate) fn route_jobs(&self, sender: mpsc::UnboundedSender<JobChangedParams>) {
        lock(&self.routes).jobs = Some(sender);
    }
}

impl Link {
    pub(crate) fn is_alive(&self) -> bool {
        !self.closed.is_cancelled()
    }

    /// Resolves once the connection closed and the router handed every
    /// route it had [`Routed::Lost`], so a route installed after belongs to
    /// the next connection.
    pub(crate) async fn closed(&self) {
        self.closed.cancelled().await;
    }

    /// The protocol client the connection speaks through, for a caller
    /// that reads what the daemon's hello named itself.
    pub(crate) fn client(&self) -> &Client {
        &self.client
    }

    /// The daemon process this connection reached.
    pub(crate) fn daemon(&self) -> &DaemonInfo {
        &self.daemon
    }

    /// Set when the daemon this connection reached is another build than
    /// this process: requests may fail, and it says what a restart costs.
    pub(crate) fn skew(&self) -> Option<BuildSkew> {
        self.skew
    }

    /// Whether the daemon knows a prompt's idempotency key for as long as
    /// its message is saved, says when a prompt was sent again, and answers
    /// `rho/session/prompt_sent`. An earlier daemon does none of these.
    pub(crate) fn answers_retries(&self) -> bool {
        self.answers_retries
    }

    pub(crate) fn applies_system_prompts(&self) -> bool {
        self.applies_system_prompts
    }

    /// Whether the daemon named `feature` in its hello.
    pub(crate) fn names(&self, feature: DaemonFeature) -> bool {
        self.client.daemon_features().contains(&feature)
    }

    /// Whether the daemon opens a new session on its setup's `model`; an
    /// earlier one ignores it, so its client switches after the open.
    pub(crate) fn applies_setup_models(&self) -> bool {
        self.applies_setup_models
    }

    /// Whether the daemon follows a job list with `rho/job/changed`; an
    /// earlier daemon answers it once, so its client polls.
    pub(crate) fn follows_jobs(&self) -> bool {
        self.follows_jobs
    }

    /// Whether the daemon takes attachments in a steer; an earlier one
    /// ignores them and steers with the text alone.
    pub(crate) fn steers_attachments(&self) -> bool {
        self.steers_attachments
    }

    /// Whether the daemon keeps a steer to the turn it names; an earlier one
    /// ignores that.
    pub(crate) fn guards_steers(&self) -> bool {
        self.names(DaemonFeature::SessionUploads)
    }

    pub(crate) async fn request<M: Method>(
        &self,
        params: &M::Params,
    ) -> Result<M::Result, ClientError> {
        self.client.request::<M>(params).await
    }

    /// Returns once the router has routed every notification this
    /// connection read before the call, such as the events of an attachment
    /// whose detach already answered. Nothing to wait for on a closed
    /// connection.
    pub(crate) async fn fence(&self) {
        let (done, fenced) = oneshot::channel();
        if self.fences.send(done).is_ok() {
            let _ = fenced.await;
        }
    }
}

/// The router: one per connection, so a session's notifications reach its
/// route in the order the daemon sent them.
///
/// The client's reader queues a response's notifications before it answers
/// the request, so once a response arrived, everything sent before it is
/// queued here. Polling notifications first (`biased`, and unconstrained so
/// the cooperative budget never makes a ready queue look empty) is what lets
/// a fence vouch for them.
async fn route(
    mut notifications: Notifications,
    mut fences: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
    routes: Arc<Mutex<Routes>>,
    closed: CancellationToken,
) {
    loop {
        tokio::select! {
            biased;
            notification = notifications.recv() => match notification {
                Some(notification) => deliver(&routes, notification),
                None => break,
            },
            Some(fence) = fences.recv() => {
                let _ = fence.send(());
            }
        }
    }
    // One step under the lock: a route installed after it belongs to the
    // next connection, which `link` opens only once this one is dead, so
    // this router never takes it.
    let Routes {
        sessions, login, ..
    } = {
        let mut routes = lock(&routes);
        closed.cancel();
        std::mem::take(&mut *routes)
    };
    for route in sessions.into_values() {
        route(Routed::Lost);
    }
    if let Some(login) = login {
        let _ = login.send(LoginEvent::Lost);
    }
    release_fences(fences).await;
}

/// Lets go of every fence still in the channel, also one that is being sent
/// right now. Dropping the receiver alone can miss that one: it would stay in
/// the channel for as long as its [`Link`] lives, and whoever sent it would
/// wait forever.
async fn release_fences(mut fences: mpsc::UnboundedReceiver<oneshot::Sender<()>>) {
    fences.close();
    while fences.recv().await.is_some() {}
}

fn deliver(routes: &Mutex<Routes>, notification: DaemonNotification) {
    let routes = lock(routes);
    let (session, routed) = match notification {
        // Opted out of by the router's envelopes; kept for exhaustiveness.
        DaemonNotification::SessionEvent(params) => (
            params.session,
            Routed::Event {
                seq: params.seq,
                event: params.event,
                after_entry: None,
                origin: None,
                notification: None,
            },
        ),
        DaemonNotification::SessionEventEnvelope(envelope) => (
            envelope.params.session,
            Routed::Event {
                seq: envelope.params.seq,
                event: envelope.params.event,
                after_entry: envelope.after_entry,
                origin: envelope.origin.map(Box::new),
                notification: envelope.notification,
            },
        ),
        DaemonNotification::SessionDetached(params) => {
            (params.session, Routed::Detached(params.reason))
        }
        DaemonNotification::LoginPrompt(params) => {
            if let Some(login) = &routes.login {
                let _ = login.send(LoginEvent::Prompt {
                    login: params.login,
                    prompt: params.prompt,
                });
            }
            return;
        }
        DaemonNotification::LoginFinished(params) => {
            if let Some(login) = &routes.login {
                let _ = login.send(LoginEvent::Finished {
                    login: params.login,
                    outcome: params.outcome,
                    refreshed: params.refreshed,
                });
            }
            return;
        }
        DaemonNotification::ConfigChanged(params) => {
            if let Some(settings) = &routes.settings {
                let _ = settings.send(SettingsChange::Config(params));
            }
            return;
        }
        DaemonNotification::ModelsChanged(list) => {
            if let Some(settings) = &routes.settings {
                let _ = settings.send(SettingsChange::Models(list));
            }
            return;
        }
        DaemonNotification::SharedChanged(_) => {
            if let Some(settings) = &routes.settings {
                let _ = settings.send(SettingsChange::Shared);
            }
            return;
        }
        DaemonNotification::JobChanged(params) => {
            if let Some(jobs) = &routes.jobs {
                let _ = jobs.send(params);
            }
            return;
        }
        // `/triggers` asks for its list itself, and `rho bot` for the bot.
        DaemonNotification::TriggersChanged(_) | DaemonNotification::BotChanged(_) => return,
        // Each session's route hears why from its own `rho/session/detached`,
        // which comes first, and the connection's end follows.
        DaemonNotification::DaemonStopping(_) => return,
        // `Unknown`, or a notification a newer protocol adds.
        _ => {
            tracing::debug!("skipping a daemon notification this rho does not know");
            return;
        }
    };
    if let Some(route) = routes.sessions.get(&session) {
        route(routed);
    }
}

fn lock(routes: &Mutex<Routes>) -> std::sync::MutexGuard<'_, Routes> {
    routes.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod tests;
