//! The sessions this process has open, each attached to the daemon.
//!
//! The daemon owns every session; this process attaches to the ones its
//! host opens, loads, or resumes, and relays them. A session's events
//! reach one pump task (`sessions/pump.rs`), in order, through the router
//! (`app::daemon_client`), and the requests the host sends about it
//! (`session/prompt`, config changes) hand the pump what it must sequence
//! with those events as [`Control`]s on the same channel, after the events
//! the connection already read ([`Live::deliver`]).
//!
//! A pump moves through each attachment in three steps: the attach's
//! replay (history shown to a host that loads a session, missed events
//! after a reattach, or nothing), then the host's response, which the
//! request releases through a gate so no update names a session before
//! the host learns of it, then live events. When the attachment ends with
//! the connection or the daemon, the session goes stale, and the next
//! request about it has the pump attach again after its cursor.
//!
//! Closing a session ([`Close`]) detaches it on ACP v1, and stops its work
//! on ACP v2.

mod pump;

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, PoisonError,
    },
};

use agent_client_protocol::{
    v1::schema::{
        CloseSessionRequest, CloseSessionResponse, DeleteSessionRequest, DeleteSessionResponse,
        LoadSessionRequest, McpServer, MessageId, NewSessionRequest, ResumeSessionRequest,
        SessionId as AcpSessionId, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse,
        SetSessionModeRequest, SetSessionModeResponse, UsageUpdate,
    },
    Error as AcpError, RequestCancellation,
};
use rho_protocol::{
    methods::{
        SessionAttach, SessionBackgroundHold, SessionBackgroundStop, SessionCancel,
        SessionConfigure, SessionDelete, SessionDetach, SessionNew,
    },
    BackgroundItem, BackgroundWork, ClientEnvironment, Cursor, DeleteWork, ErrorCode, JobState,
    Replay, SessionAttachParams, SessionAttachResponse, SessionBackgroundHoldParams,
    SessionBackgroundStopParams, SessionCancelParams, SessionChange, SessionConfigureParams,
    SessionDeleteParams, SessionDetachParams, SessionId, SessionNewParams, SessionOptions,
    SessionSetup, TurnId, TurnOutcome,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use super::{
    daemon,
    inputs::{Asks, InputContext},
    options,
    prompt::{Holds, Place},
    requests, AcpClientPort, Adapter, Foreground,
};
use crate::app::daemon_client::{Daemon, Link, Routed, SessionRoute};

/// What a session's pump reads, in order: what the router read for the
/// session, and what its requests hand it.
enum Inbound {
    Routed(Routed),
    Control(Control),
    /// Every event of the attachment a [`Control::Resync`] detached went
    /// before this, which the pump sends itself.
    Drained,
}

/// What a session's requests hand its pump.
pub(super) enum Control {
    /// Attach again after the cursor, once the last attachment ended;
    /// answered once the replay is through, or with why the attach failed.
    Resume(Replayed),
    /// Attach again in place for a host that resumes the session it has
    /// open, following on whatever turn the pump follows; see [`Resync`].
    Resync(Box<Resync>),
    /// A prompt of this host's is about to be sent; see [`Waiter`]. `turn`
    /// hears the turn the daemon answers it with, and closes unheard when
    /// the prompt started none. The pump waits for it before it reads on.
    Arm {
        waiter: Waiter,
        turn: oneshot::Receiver<TurnId>,
    },
    /// The daemon answered a config change with these options. The pump
    /// tells the host what changed, then answers, so the host hears the
    /// update before the response, and only once even when the daemon's
    /// `OptionsChanged` arrived first.
    Options(Box<SessionOptions>, oneshot::Sender<()>),
    /// Answered once the pump handled everything routed before it, so a
    /// response sent after the answer follows the updates sent before it.
    Flush(oneshot::Sender<()>),
}

/// Told once an attachment's replay is through, with the session's
/// [`Current`] info, or why it never started.
pub(super) type Replayed = oneshot::Sender<Result<Current, AcpError>>;

/// What a session's info is as its replay ends. ACP v2 replays no past info,
/// so a v2 resume reports this after the replay.
#[derive(Debug)]
pub(super) struct Current {
    /// The session's title, once it has one.
    pub(super) title: Option<String>,
    /// The session's last usage report, if it has one.
    pub(super) usage: Option<UsageUpdate>,
}

/// The attach that opened a session, which its pump starts on.
struct Opening {
    response: SessionAttachResponse,
    show: Show,
    replayed: Replayed,
    /// Released once the host has the response that names the session.
    gate: oneshot::Receiver<()>,
}

/// An in-place attach for a host's resume of a session open here. The
/// daemon replaces an attachment without marking where the old one's
/// events end, so the pump detaches first ([`Attacher::detach`]) and
/// attaches once it read them all ([`Inbound::Drained`]).
pub(super) struct Resync {
    from: ReplayFrom,
    setup: SessionSetup,
    replayed: Replayed,
    /// Released once the host has the resume's response.
    gate: oneshot::Receiver<()>,
}

/// Where a [`Resync`] replays from.
pub(super) enum ReplayFrom {
    /// The start, as history shown through this port.
    Start(Arc<dyn AcpClientPort>),
    /// The pump's cursor: the events the host missed, if any.
    Cursor,
}

/// What a pump does with an attachment's replay.
#[derive(Clone)]
pub(super) enum Show {
    /// History for a host that loads the session, marked as replay and
    /// sent through the loading request's port.
    History(Arc<dyn AcpClientPort>),
    /// Events the host missed while detached, handled as live.
    Missed,
    /// Nothing: the host has it, or the session is new.
    Skip,
}

impl Show {
    /// What a reattach after the cursor shows of a `replay` replay: a tail
    /// holds the events the host missed, and a reset the history it has.
    fn resumed(replay: Replay) -> Self {
        match replay {
            Replay::Tail => Self::Missed,
            Replay::Reset => Self::Skip,
        }
    }
}

/// Called with the daemon's id for the user message of an ACP v2 prompt,
/// which acknowledges the prompt.
pub(super) type Accept = Box<dyn FnOnce(MessageId) + Send>;

/// A prompt of this host's, waiting for its turn to end.
///
/// The turn's first user message is the prompt's own: the host already
/// shows it, so it is not echoed; an ACP v2 prompt's [`Accept`] reports it
/// instead. The turn's end ends the prompt. A waiter whose prompt gave up
/// (its receiver is gone) is dropped.
pub(super) struct Waiter {
    pub(super) outcome: oneshot::Sender<Result<TurnOutcome, AcpError>>,
    pub(super) accept: Arc<Mutex<Option<Accept>>>,
}

/// Whether a session's attachment delivers, as its pump last saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attachment {
    /// Delivering; the session's job is in this state.
    Attached(JobState),
    /// Not attached yet, or the connection closed or the daemon stopped:
    /// attach again.
    Stale,
    /// The daemon deleted the session.
    Deleted,
}

impl Attachment {
    /// A turn of the session's is in progress, as far as this host knows:
    /// an attachment that no longer delivers reports none.
    fn busy(self) -> bool {
        matches!(self, Self::Attached(state) if busy(state))
    }

    /// What the session's foreground work is doing, as far as this host
    /// knows: an attachment that no longer delivers reports none.
    fn foreground(self) -> Foreground {
        match self {
            Self::Attached(state) => Foreground::of(state),
            Self::Stale | Self::Deleted => Foreground::Idle,
        }
    }
}

/// What a session's requests and its pump share.
struct Shared {
    /// The options the host last heard of.
    options: Mutex<SessionOptions>,
    /// The session's background work, as the host was last told it. Held
    /// while telling the host anything that lists it, so reports from the
    /// pump and from a prompt reach the host in the order they read it.
    background: Mutex<Vec<BackgroundWork>>,
    attachment: watch::Sender<Attachment>,
}

/// Attaches sessions on the daemon for their pumps: the daemon itself, or a
/// fake in the pump's tests. Implementors answer with the daemon's response
/// or the ACP error a refused or failed attach answers.
pub(super) trait Attacher: Send + Sync {
    /// Attaches `session` with `setup`, resuming after `after` when the
    /// daemon still buffers it.
    fn attach<'a>(
        &'a self,
        session: &'a SessionId,
        after: Option<&'a Cursor>,
        setup: &'a SessionSetup,
    ) -> Pin<Box<dyn Future<Output = Result<SessionAttachResponse, AcpError>> + Send + 'a>>;

    /// Ends `session`'s attachment, returning once every event it sent is
    /// routed. Nothing to end once the connection closed.
    fn detach<'a>(
        &'a self,
        session: &'a SessionId,
    ) -> Pin<Box<dyn Future<Output = Result<(), AcpError>> + Send + 'a>>;
}

impl Attacher for Daemon {
    fn attach<'a>(
        &'a self,
        session: &'a SessionId,
        after: Option<&'a Cursor>,
        setup: &'a SessionSetup,
    ) -> Pin<Box<dyn Future<Output = Result<SessionAttachResponse, AcpError>> + Send + 'a>> {
        Box::pin(async move {
            let params = SessionAttachParams {
                session: session.clone(),
                after: after.cloned(),
                environment: ClientEnvironment::of_this_process(),
                setup: setup.clone(),
            };
            self.request::<SessionAttach>(&params)
                .await
                .map_err(AcpError::from)
        })
    }

    fn detach<'a>(
        &'a self,
        session: &'a SessionId,
    ) -> Pin<Box<dyn Future<Output = Result<(), AcpError>> + Send + 'a>> {
        Box::pin(async move {
            let Some(link) = self.current().await else {
                return Ok(());
            };
            let params = SessionDetachParams {
                session: session.clone(),
            };
            link.request::<SessionDetach>(&params)
                .await
                .map_err(|error| daemon::daemon_error(&error))?;
            link.fence().await;
            Ok(())
        })
    }
}

/// One session open on this host.
pub(super) struct Live {
    pub(super) id: SessionId,
    inbound: mpsc::UnboundedSender<Inbound>,
    shared: Arc<Shared>,
    /// Held while a prompt of this host's runs.
    pub(super) prompt: tokio::sync::Mutex<()>,
    /// Set by `session/cancel` until the prompt ends, so an ACP v1 prompt
    /// sent right after a cancel waits for the cancelled one; ACP v2
    /// prompts are held instead ([`Self::held`]).
    pub(super) cancelling: AtomicBool,
    /// ACP v2 prompts waiting for the session, and its cancels, which drop
    /// the prompts held when they arrive.
    pub(super) held: Holds,
    /// Set once the host closes the session, before its prompt is
    /// cancelled, so a prompt queued behind the cancelled one ends
    /// cancelled instead of starting a turn the close would wait out.
    pub(super) closing: AtomicBool,
    attaching: tokio::sync::Mutex<()>,
    pump: JoinHandle<()>,
    /// The pump's input tasks, whose host requests a close withdraws.
    asks: Asks,
}

impl Live {
    /// Hands the pump `control` after every event `link` already read for
    /// the session, so the pump handles them in order: once a daemon
    /// response arrived, after the events the daemon sent before it. Fails
    /// when the pump is gone, dropping `control` and any answer it carries.
    pub(super) async fn deliver(&self, link: &Link, control: Control) -> Result<(), AcpError> {
        link.fence().await;
        self.inbound
            .send(Inbound::Control(control))
            .map_err(|_| super::resource_not_found(Some(self.id.as_str().to_owned())))
    }

    /// Starts watching the session's job just before a prompt is sent, so
    /// a prompt the daemon refuses as busy can wait for the turn in its way
    /// ([`Busy::ended`]).
    pub(super) fn watch_busy(&self) -> Busy {
        Busy(self.shared.attachment.subscribe())
    }
}

/// The session's job, as its pump saw it from just before a prompt was
/// sent.
pub(super) struct Busy(watch::Receiver<Attachment>);

impl Busy {
    /// Waits for the turn that kept the daemon from taking the prompt to
    /// end, once the pump handled everything read before the refusal: the
    /// daemon reports a turn `running` before it refuses a prompt for it,
    /// but that report may reach the pump later. Returns at once when the
    /// turn already ended, and on the first change when the pump has yet
    /// to hear of it, so the caller tries again and is refused again if
    /// the turn still runs. Also returns once the attachment ends.
    pub(super) async fn ended(mut self) {
        // One read: a state the pump sends between two reads would be
        // marked seen without counting as a change, and wait forever.
        let (busy, changed) = {
            let seen = self.0.borrow_and_update();
            (seen.busy(), seen.has_changed())
        };
        let _ = match (busy, changed) {
            (true, _) => self
                .0
                .wait_for(|attachment| !attachment.busy())
                .await
                .map(drop),
            (false, true) => Ok(()),
            (false, false) => self.0.changed().await,
        };
    }
}

/// What `session/load` and `session/resume` do with a session already open
/// here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum IfOpen {
    /// Close it first, cancelling this host's prompt, and attach afresh,
    /// as ACP v1 does.
    Restart,
    /// Attach again in place, so this host's prompt runs on, as ACP v2
    /// resumes require.
    Resync,
}

/// What closing a session does with its work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Close {
    /// Stops relaying it, as ACP v1 does: this host's prompt is cancelled,
    /// and the rest, another client's turn and the background work, runs
    /// on in the daemon.
    Detach,
    /// Stops it, as ACP v2 requires: its held prompts and its turn,
    /// whoever's, are cancelled, its background work is stopped, and its
    /// open input requests are withdrawn from the host, before the host is
    /// answered, and the host hears nothing of it after.
    Stop,
}

impl Close {
    /// What deleting the session does with the work the daemon still has
    /// once it is closed so: a turn another client runs, and background
    /// work.
    fn delete_work(self) -> DeleteWork {
        match self {
            Self::Detach => DeleteWork::Refuse,
            Self::Stop => DeleteWork::Stop,
        }
    }
}

/// What closing a session waits for once it cancelled this host's prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    /// The prompt's end.
    Prompt,
    /// The prompt's end, then the cancelled turn's job's, so the session
    /// can be deleted.
    Job,
}

/// The sessions this process has open, by ACP session id.
#[derive(Default)]
pub(super) struct Sessions {
    live: Mutex<HashMap<String, Arc<Live>>>,
    placeholders: Arc<AtomicU64>,
}

/// A session the host just opened or resynced, before the host has its
/// response.
pub(super) struct Started {
    pub(super) session_id: AcpSessionId,
    pub(super) options: SessionOptions,
    /// The session's job state when the attachment began: a turn another
    /// client started may be in progress.
    pub(super) state: JobState,
    /// The session's background work when the attachment began.
    pub(super) background: Vec<BackgroundWork>,
    /// The session's info when the attachment began.
    pub(super) current: Current,
    gate: oneshot::Sender<()>,
}

impl Started {
    /// Lets the session's live updates through, once the host has the
    /// response that names it.
    pub(super) fn open(self) {
        let _ = self.gate.send(());
    }
}

impl Sessions {
    fn get(&self, id: &str) -> Option<Arc<Live>> {
        lock(&self.live).get(id).cloned()
    }

    fn remove(&self, id: &str) -> Option<Arc<Live>> {
        lock(&self.live).remove(id)
    }

    fn take_all(&self) -> Vec<Arc<Live>> {
        lock(&self.live).drain().map(|(_, live)| live).collect()
    }
}

impl Adapter {
    fn port(&self) -> Result<Arc<dyn AcpClientPort>, AcpError> {
        self.negotiated
            .client()
            .ok_or_else(|| AcpError::internal_error().data("ACP connection not initialized"))
    }

    /// Runs `report` with the background work of open session `id`, as
    /// the host was last told it, none for a session not open here, and
    /// holds it so no other report of it interleaves.
    pub(super) fn with_background<T>(
        &self,
        id: &AcpSessionId,
        report: impl FnOnce(&[BackgroundWork]) -> T,
    ) -> T {
        match self.sessions.get(&id.0) {
            Some(live) => report(&lock(&live.shared.background)),
            None => report(&[]),
        }
    }

    /// Whether session `id` is open here.
    pub(super) fn is_open(&self, id: &AcpSessionId) -> bool {
        self.sessions.get(&id.0).is_some()
    }

    /// Stops the running piece of open session `id`'s background work that
    /// `find` picks. Work the host does not see running is invalid params,
    /// as ACP v2 has the cancel of an unknown or finished item answered.
    pub(super) async fn stop_background(
        &self,
        id: &AcpSessionId,
        find: impl FnOnce(&[BackgroundWork]) -> Option<BackgroundItem>,
    ) -> Result<(), AcpError> {
        let live = self.live(id).await?;
        let work = find(&lock(&live.shared.background)).ok_or_else(|| {
            AcpError::invalid_params().data("no such running background work in this session")
        })?;
        self.stop_work(&live, work).await
    }

    /// Stops the running background work `find` picks in whichever open
    /// session has it, as a cancel naming a child session asks. Returns
    /// whether a session had it.
    pub(super) async fn stop_any_background(
        &self,
        find: impl Fn(&[BackgroundWork]) -> Option<BackgroundItem>,
    ) -> bool {
        let lives: Vec<_> = lock(&self.sessions.live).values().cloned().collect();
        for live in lives {
            let Some(work) = find(&lock(&live.shared.background)) else {
                continue;
            };
            if let Err(error) = self.stop_work(&live, work).await {
                tracing::warn!(%error, "could not stop an ACP session's background work");
            }
            return true;
        }
        false
    }

    async fn stop_work(&self, live: &Live, work: BackgroundItem) -> Result<(), AcpError> {
        let link = self.daemon.link().await?;
        let params = SessionBackgroundStopParams {
            session: live.id.clone(),
            work,
        };
        link.request::<SessionBackgroundStop>(&params)
            .await
            .map_err(|error| daemon::daemon_error(&error))?;
        Ok(())
    }

    /// The open session `id`, attached or not.
    fn open_live(&self, id: &AcpSessionId) -> Result<Arc<Live>, AcpError> {
        self.sessions
            .get(&id.0)
            .ok_or_else(|| super::resource_not_found(Some(id.0.to_string())))
    }

    /// The open session `id`, attached.
    pub(super) async fn live(&self, id: &AcpSessionId) -> Result<Arc<Live>, AcpError> {
        let live = self.open_live(id)?;
        {
            // Held across the reattach, so concurrent requests reattach once.
            let _attaching = live.attaching.lock().await;
            let attachment = *live.shared.attachment.borrow();
            match attachment {
                Attachment::Attached(_) => {}
                Attachment::Stale => self.resume(&live).await?,
                Attachment::Deleted => {
                    self.sessions.remove(&id.0);
                    self.forget(&live);
                    return Err(super::resource_not_found(Some(id.0.to_string())));
                }
            }
        }
        Ok(live)
    }

    /// `session/new`: a new daemon session, attached.
    pub(super) async fn new_session(
        &self,
        request: &NewSessionRequest,
    ) -> Result<Started, AcpError> {
        let cwd = requests::session_cwd(&request.cwd)?;
        let setup = self.launch.setup(
            &request.additional_directories,
            &request.mcp_servers,
            self.negotiated.get(),
        );
        let created = self
            .daemon
            .request::<SessionNew>(&SessionNewParams {
                cwd,
                environment: ClientEnvironment::of_this_process(),
                agent: self.launch.agent.clone(),
                setup: setup.clone(),
                parent: None,
                grant: None,
                worktree: false,
            })
            .await?;
        self.open(created.session, setup, Show::Skip).await
    }

    /// `session/load`: the saved session, its history replayed through
    /// `port`.
    pub(super) async fn load_session(
        &self,
        request: &LoadSessionRequest,
        port: Arc<dyn AcpClientPort>,
        if_open: IfOpen,
    ) -> Result<Started, AcpError> {
        self.reopen(
            &request.session_id,
            &request.additional_directories,
            &request.mcp_servers,
            Show::History(port),
            if_open,
        )
        .await
    }

    /// `session/resume`: the saved session, whose history the host has.
    pub(super) async fn resume_session(
        &self,
        request: &ResumeSessionRequest,
        if_open: IfOpen,
    ) -> Result<Started, AcpError> {
        self.reopen(
            &request.session_id,
            &request.additional_directories,
            &request.mcp_servers,
            Show::Skip,
            if_open,
        )
        .await
    }

    /// `session/load` and `session/resume`. A session already open here is
    /// restarted or resynced as `if_open` says; a deleted one is opened
    /// afresh.
    async fn reopen(
        &self,
        session_id: &AcpSessionId,
        additional_directories: &[std::path::PathBuf],
        servers: &[McpServer],
        show: Show,
        if_open: IfOpen,
    ) -> Result<Started, AcpError> {
        let setup = self
            .launch
            .setup(additional_directories, servers, self.negotiated.get());
        if let Some(live) = self.sessions.get(&session_id.0) {
            let attachment = *live.shared.attachment.borrow();
            match (if_open, attachment) {
                (IfOpen::Resync, Attachment::Attached(_) | Attachment::Stale) => {
                    return self.resync(&live, setup, show).await;
                }
                (IfOpen::Resync, Attachment::Deleted) | (IfOpen::Restart, _) => {}
            }
            self.sessions.remove(&session_id.0);
            self.detach(&live, Wait::Prompt).await;
            // The old attachment's events still in flight are routed, and
            // dropped, before the new one's route takes their place.
            if let Some(link) = self.daemon.current().await {
                link.fence().await;
            }
        }
        self.open(SessionId::new(session_id.0.as_ref()), setup, show)
            .await
    }

    /// Has open session `live`'s pump attach again in place with `setup`
    /// ([`Resync`]), showing the replay as `show` says, and returns once
    /// the replay is through.
    async fn resync(
        &self,
        live: &Live,
        setup: SessionSetup,
        show: Show,
    ) -> Result<Started, AcpError> {
        // Held across the attach, so a request finding the session stale
        // meanwhile does not attach it too.
        let _attaching = live.attaching.lock().await;
        let link = self.daemon.link().await?;
        // A lost connection took the session's route with it.
        self.daemon.route(&live.id, route(&live.inbound));
        let (replayed, through) = oneshot::channel();
        let (gate, gate_receiver) = oneshot::channel();
        let from = match show {
            Show::History(port) => ReplayFrom::Start(port),
            Show::Missed | Show::Skip => ReplayFrom::Cursor,
        };
        let resync = Resync {
            from,
            setup,
            replayed,
            gate: gate_receiver,
        };
        live.deliver(&link, Control::Resync(Box::new(resync)))
            .await?;
        let current = through.await.unwrap_or_else(|_| Err(daemon::lost()))?;
        // The pump waits for the gate, so nothing changes these meanwhile.
        let Attachment::Attached(state) = *live.shared.attachment.borrow() else {
            return Err(daemon::lost());
        };
        Ok(Started {
            session_id: AcpSessionId::new(live.id.as_str()),
            options: lock(&live.shared.options).clone(),
            state,
            background: lock(&live.shared.background).clone(),
            current,
            gate,
        })
    }

    /// Attaches session `id` and starts its pump; returns once the replay
    /// is through.
    async fn open(
        &self,
        id: SessionId,
        setup: SessionSetup,
        show: Show,
    ) -> Result<Started, AcpError> {
        let port = self.port()?;
        let acp_id = AcpSessionId::new(id.as_str());
        let (inbound, receiver) = mpsc::unbounded_channel();
        self.daemon.route(&id, route(&inbound));
        let response = match self.daemon.attach(&id, /*after*/ None, &setup).await {
            Ok(response) => response,
            Err(error) => {
                self.daemon.unroute(&id);
                return Err(error);
            }
        };
        let options = response.options.clone();
        let state = response.state;
        let background = response.background.clone();
        let shared = Arc::new(Shared {
            options: Mutex::new(options.clone()),
            background: Mutex::new(background.clone()),
            attachment: watch::channel(Attachment::Stale).0,
        });
        let asks = Asks::default();
        let context = InputContext {
            daemon: Arc::clone(&self.daemon),
            session: id.clone(),
            acp_id: acp_id.clone(),
            port,
            features: self.negotiated.get(),
            placeholders: Arc::clone(&self.sessions.placeholders),
            asks: asks.clone(),
        };
        let (replayed, through) = oneshot::channel();
        let (gate, gate_receiver) = oneshot::channel();
        let attacher: Arc<dyn Attacher> = self.daemon.clone();
        let pump = pump::spawn(
            context,
            attacher,
            (inbound.downgrade(), receiver),
            Arc::clone(&shared),
            setup,
            &self.herdr,
            Opening {
                response,
                show,
                replayed,
                gate: gate_receiver,
            },
        );
        let live = Arc::new(Live {
            id,
            inbound,
            shared,
            prompt: tokio::sync::Mutex::new(()),
            cancelling: AtomicBool::new(false),
            held: Holds::default(),
            closing: AtomicBool::new(false),
            attaching: tokio::sync::Mutex::new(()),
            pump,
            asks,
        });
        lock(&self.sessions.live).insert(acp_id.0.to_string(), Arc::clone(&live));
        let current = match through.await.unwrap_or_else(|_| Err(daemon::lost())) {
            Ok(current) => current,
            Err(error) => {
                self.sessions.remove(&acp_id.0);
                self.detach(&live, Wait::Prompt).await;
                return Err(error);
            }
        };
        Ok(Started {
            session_id: acp_id,
            options,
            state,
            background,
            current,
            gate,
        })
    }

    /// Has a stale session's pump attach again after its cursor: the events
    /// the host missed show as live, and a reset's history is skipped.
    /// Returns once the replay is through.
    async fn resume(&self, live: &Live) -> Result<(), AcpError> {
        self.daemon.route(&live.id, route(&live.inbound));
        let (replayed, through) = oneshot::channel();
        live.inbound
            .send(Inbound::Control(Control::Resume(replayed)))
            .map_err(|_| daemon::lost())?;
        through.await.unwrap_or_else(|_| Err(daemon::lost()))?;
        Ok(())
    }

    /// Stops relaying `live`: cancels this host's prompt and waits as
    /// `wait` says, then detaches. The session stays in the daemon.
    async fn detach(&self, live: &Live, wait: Wait) {
        // Before the cancel, so a prompt queued behind the cancelled one
        // sees it once it gets the lock.
        live.closing.store(true, Ordering::Release);
        if live.prompt.try_lock().is_err() {
            self.cancel_live(live).await;
            drop(live.prompt.lock().await);
            if wait == Wait::Job {
                let mut attachment = live.shared.attachment.subscribe();
                let _ = attachment.wait_for(|attachment| !attachment.busy()).await;
            }
        }
        self.release(live).await;
    }

    /// Stops `live`'s work, then its relaying, as ACP v2 `session/close`
    /// requires; the session stays in the daemon. Its results are held for
    /// its next turn first, so neither the work's end nor the cancel has
    /// the daemon start a turn to deliver them. Its held prompts are
    /// dropped and its turn, whoever's, is cancelled, and the host hears
    /// that turn end before this returns. Then its running background work
    /// is stopped, and the relaying ends as [`Self::release`] says.
    async fn stop(&self, live: &Live) {
        // Before the cancel, so a prompt queued behind the cancelled one
        // sees it once it gets the lock.
        live.closing.store(true, Ordering::Release);
        self.hold_results(live).await;
        self.cancel_live(live).await;
        // This host's prompt, whose turn's end the pump reported first.
        drop(live.prompt.lock().await);
        // Any other turn, another client's or one the daemon started, which
        // the pump follows and reports the end of before the job's idle
        // state; an attachment that ended reports none busy.
        let mut attachment = live.shared.attachment.subscribe();
        let _ = attachment.wait_for(|attachment| !attachment.busy()).await;
        // Again, since a turn starting clears the hold, as a prompt of this
        // host's that reached the daemon after the first does; none can
        // start now, so the stops' results are held.
        self.hold_results(live).await;
        // A stale or deleted attachment's work list is out of date. A daemon
        // that is gone is not started again to hear the stops.
        let attached = matches!(*live.shared.attachment.borrow(), Attachment::Attached(_));
        if let (true, Some(link)) = (attached, self.daemon.current().await) {
            let running: Vec<BackgroundItem> = lock(&live.shared.background)
                .iter()
                .filter(|work| work.status.is_running())
                .map(|work| work.item.clone())
                .collect();
            for work in running {
                let params = SessionBackgroundStopParams {
                    session: live.id.clone(),
                    work,
                };
                if let Err(error) = link.request::<SessionBackgroundStop>(&params).await {
                    // Work that ended meanwhile.
                    tracing::debug!(%error, "could not stop an ACP session's background work");
                }
            }
        }
        self.release(live).await;
    }

    /// Has the daemon hold `live`'s background results for its next turn
    /// ([`rho_protocol::SESSION_BACKGROUND_HOLD`]). A daemon that has not
    /// loaded the session, or is gone, starts no turn for them either.
    async fn hold_results(&self, live: &Live) {
        let Some(link) = self.daemon.current().await else {
            return;
        };
        let params = SessionBackgroundHoldParams {
            session: live.id.clone(),
        };
        if let Err(error) = link.request::<SessionBackgroundHold>(&params).await {
            tracing::debug!(%error, "could not hold an ACP session's background results");
        }
    }

    /// Ends relaying `live` once its turn is done with: its routing and pump
    /// stop, the input requests the pump has open are withdrawn from the
    /// host, and it is detached from the daemon. The host hears nothing more
    /// of it once this returns.
    async fn release(&self, live: &Live) {
        let attachment = *live.shared.attachment.borrow();
        self.forget(live);
        // The pump is gone once its receiver is, after anything it was
        // sending; its input tasks, aborted with it, withdraw their host
        // requests as they go.
        live.inbound.closed().await;
        live.asks.withdrawn().await;
        // A stale or deleted attachment has nothing left to detach.
        if !matches!(attachment, Attachment::Attached(_)) {
            return;
        }
        if let Some(link) = self.daemon.current().await {
            let params = SessionDetachParams {
                session: live.id.clone(),
            };
            if let Err(error) = link.request::<SessionDetach>(&params).await {
                tracing::debug!(%error, "could not detach an ACP session");
            }
        }
    }

    /// Stops `live`'s routing and pump; what the daemon still sends for it
    /// is dropped.
    fn forget(&self, live: &Live) {
        self.daemon.unroute(&live.id);
        live.pump.abort();
    }

    /// `session/close`: stops relaying the session, and its work as `close`
    /// says; it stays saved.
    pub(super) async fn close_session(
        &self,
        request: &CloseSessionRequest,
        close: Close,
    ) -> Result<CloseSessionResponse, AcpError> {
        if let Some(live) = self.sessions.remove(&request.session_id.0) {
            match close {
                Close::Detach => self.detach(&live, Wait::Prompt).await,
                Close::Stop => self.stop(&live).await,
            }
        }
        Ok(CloseSessionResponse::new())
    }

    /// Detaches every session, as when the host disconnects or this
    /// process is told to stop: the connection's end leaves its sessions'
    /// work running, on ACP v2 too.
    pub(super) async fn close_all(&self) {
        for live in self.sessions.take_all() {
            self.detach(&live, Wait::Prompt).await;
        }
        let _ = self.herdr.release().await;
    }

    /// `session/delete`. Hosts such as Zed delete from history without
    /// closing the thread, so a session open here is closed first, as
    /// `close` says: detached once its turn ends, or stopped. A stopped
    /// session's delete, open here or not, has the daemon cancel a turn
    /// another client runs and end the background work it still has, where
    /// a detached one's refuses while there is either. Deleting
    /// converges: a session that is already gone, or never was, is deleted.
    pub(super) async fn delete_session(
        &self,
        request: &DeleteSessionRequest,
        close: Close,
    ) -> Result<DeleteSessionResponse, AcpError> {
        if let Some(live) = self.sessions.remove(&request.session_id.0) {
            match close {
                Close::Detach => self.detach(&live, Wait::Job).await,
                Close::Stop => self.stop(&live).await,
            }
        }
        let params = SessionDeleteParams {
            session: SessionId::new(request.session_id.0.as_ref()),
            unless_attached: false,
            work: close.delete_work(),
        };
        let link = self.daemon.link().await?;
        match link.request::<SessionDelete>(&params).await {
            Ok(_) => {}
            Err(error) if error.error_code() == Some(ErrorCode::SessionNotFound) => {}
            Err(error) => return Err(daemon::daemon_error(&error)),
        }
        Ok(DeleteSessionResponse::new())
    }

    /// `session/set_config_option`.
    pub(super) async fn set_config_option(
        &self,
        request: &SetSessionConfigOptionRequest,
    ) -> Result<SetSessionConfigOptionResponse, AcpError> {
        let live = self.live(&request.session_id).await?;
        let toggles = self.negotiated.get().toggles;
        let current = lock(&live.shared.options).clone();
        let change = options::change(request, &current, toggles)?;
        let options = self.configure(&live, change).await?;
        Ok(SetSessionConfigOptionResponse::new(
            options::config_options(&options, toggles),
        ))
    }

    /// `session/set_mode`.
    pub(super) async fn set_session_mode(
        &self,
        request: &SetSessionModeRequest,
    ) -> Result<SetSessionModeResponse, AcpError> {
        let live = self.live(&request.session_id).await?;
        let change = options::mode_change(&request.mode_id.0)?;
        self.configure(&live, change).await?;
        Ok(SetSessionModeResponse::new())
    }

    async fn configure(
        &self,
        live: &Live,
        change: SessionChange,
    ) -> Result<SessionOptions, AcpError> {
        let link = self.daemon.link().await?;
        let params = SessionConfigureParams {
            session: live.id.clone(),
            change,
        };
        let response = link
            .request::<SessionConfigure>(&params)
            .await
            .map_err(|error| daemon::daemon_error(&error))?;
        let (told, heard) = oneshot::channel();
        let control = Control::Options(Box::new(response.options.clone()), told);
        // A session closed meanwhile has no host to tell.
        if live.deliver(&link, control).await.is_ok() {
            let _ = heard.await;
        }
        Ok(response.options)
    }

    /// Takes a place in open session `id`'s line for an ACP v2 prompt the
    /// connection just read, before it reads the next message, so cancels
    /// read later cover it while it is held.
    pub(super) fn hold(
        &self,
        id: &AcpSessionId,
        cancellation: RequestCancellation,
    ) -> Result<Place, AcpError> {
        Ok(Place::new(self.open_live(id)?, cancellation))
    }

    /// `session/cancel`: drops the session's held prompts and asks the
    /// daemon to stop its turn, which withdraws the turn's open input
    /// requests from the host.
    pub(super) async fn cancel(&self, session_id: &AcpSessionId) {
        if let Some(live) = self.sessions.get(&session_id.0) {
            self.cancel_live(&live).await;
        }
    }

    async fn cancel_live(&self, live: &Live) {
        live.held.cancel();
        live.cancelling.store(true, Ordering::Release);
        self.stop_turn(live).await;
    }

    /// Asks the daemon to stop `live`'s turn under way.
    pub(super) async fn stop_turn(&self, live: &Live) {
        // A closed connection already failed the prompt; the turn runs on in
        // the daemon, as when this process is killed.
        let Some(link) = self.daemon.current().await else {
            return;
        };
        let params = SessionCancelParams {
            session: live.id.clone(),
        };
        if let Err(error) = link.request::<SessionCancel>(&params).await {
            tracing::warn!(%error, "could not cancel an ACP session's turn");
        }
    }
}

/// The router's route to a pump reading `inbound`.
fn route(inbound: &mpsc::UnboundedSender<Inbound>) -> SessionRoute {
    let inbound = inbound.clone();
    Box::new(move |routed| {
        let _ = inbound.send(Inbound::Routed(routed));
    })
}

/// A turn is in progress: running, queued, or waiting for an answer.
fn busy(state: JobState) -> bool {
    matches!(
        state,
        JobState::Running | JobState::Queued | JobState::WaitingForInput
    )
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
