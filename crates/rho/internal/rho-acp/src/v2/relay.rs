//! A relay of one child session's stream to the host: it observes the
//! child's session on the daemon and sends what it does as the child's own
//! updates, as [`super::subagents`] describes, until the stream ends, the
//! daemon is lost, or the parent forgets the child. A started session
//! linked while the relay read its saved replay is observed again, from
//! the saved entry the host saw last (see [`ChildState::resume_after`]).

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_client_protocol::{v1::schema as v1, v2::schema as v2};
use agent_client_protocol::{v2::ConnectionTo as V2ConnectionTo, Client};
use rho_protocol::{
    methods::{JobList, JobList, SessionObserveQueried},
    ClientError, DetachReason, EntryId, ErrorCode, JobKind, JobListParams, JobState, ReplayStart,
    SessionAttachAnswer, SessionEvent, SessionId, SessionObserveParams, SessionObserveQuery,
    SessionOptions,
};
use tokio::sync::{mpsc, oneshot};

use super::{
    bridge,
    child_inputs::ChildInputs,
    child_jobs::run_ended,
    child_kind::ChildKind,
    port::V2Port,
    requests,
    subagents::{child_options, lock, replay_complete, send, tell, ChildState, Told},
};
use crate::{
    prompt,
    sessions::Attacher,
    updates::{self, Delivery, Updates},
    Foreground, TurnEnd,
};
use rho_daemon_link::daemon_client::{Daemon, DaemonError, Part, Routed, StreamPosition};

/// How long a relay waits to ask again to observe a child whose run has
/// yet to open its session: the interval the session pump reads processes'
/// output at (`sessions::output::READ_EVERY`, whose cost is measured there).
const OBSERVE_AGAIN: Duration = Duration::from_millis(250);

/// What a relay shows of an observe's replay. The events after it are
/// live, and show as such.
pub(super) enum Show {
    /// As live updates: the host has seen none of it, or missed it.
    Live,
    /// Nothing: the host has it, or a resume without replay reports what
    /// is current only.
    Skip,
    /// A replay after the saved entry the host saw last, which repeats the
    /// end of the turn the host saw: nothing until the child takes a task,
    /// then live, each task it takes while the host has it idle, or does
    /// not know, telling `running`, as the saved rows hold no states. A turn the host missed
    /// is taken to start with its task, as one a prompt that links the
    /// child does; a turn without one, as a wake turn, shows from its
    /// live events on.
    FromTask { took: bool },
    /// As history, through `port`, which the child's `replay_complete`
    /// ends, then its current options and state; `caught_up` then tells
    /// the resume waiting for it.
    History {
        port: V2Port,
        caught_up: oneshot::Sender<()>,
    },
}

impl Show {
    /// What an observe that resumes after what the host has shows of a
    /// replay that starts as `start`: a tail after the cursor holds the
    /// events the host missed, one after a saved entry those from the next
    /// task on, and a reset the history it has.
    fn resumed(start: ReplayStart<'_>) -> Self {
        match start {
            ReplayStart::Tail => Self::Live,
            ReplayStart::AfterEntry(_) => Self::FromTask { took: false },
            ReplayStart::Reset { .. } => Self::Skip,
        }
    }

    /// Ends a history no relay will show: `child`'s `replay_complete`, then
    /// the resume hears it is through.
    pub(super) fn over(self, cx: &V2ConnectionTo<Client>, child: &v2::SessionId) {
        if let Self::History { caught_up, .. } = self {
            send(cx, child, replay_complete());
            let _ = caught_up.send(());
        }
    }
}

/// The task that relays one child's stream.
pub(super) struct Relay {
    pub(super) daemon: Arc<Daemon>,
    pub(super) kind: ChildKind,
    pub(super) state: Arc<Mutex<ChildState>>,
    pub(super) port: Arc<V2Port>,
    /// What the current observe's replay shows.
    pub(super) show: Show,
    pub(super) parent: v2::SessionId,
    pub(super) child: v2::SessionId,
    pub(super) session: SessionId,
    pub(super) updates: Updates,
    /// Where the stream is, once observed.
    pub(super) position: Option<StreamPosition>,
    /// The newest saved entry the current observe's stream stamped: the
    /// host has every event up to it.
    pub(super) entry: Option<EntryId>,
    /// The child's options and state as the observe began, which a replay
    /// reports once the child's history is over.
    pub(super) pending: Option<(SessionOptions, JobState)>,
    /// The requests a child that waits for a person has open on the host.
    pub(super) inputs: Option<ChildInputs>,
}

/// What a relay does once its observe ends.
enum Next {
    /// Observe again after the cursor: the daemon dropped the observe as
    /// it fell behind.
    Again,
    Stop(Stopped),
}

/// What a relay whose observe ended does, as its child's state decides
/// (see [`ChildState::relay_stopped`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AfterStop {
    /// Observe again: a link came while it observed.
    ObserveAgain,
    Stop,
}

/// Why a relay stopped.
#[derive(Clone, Copy, Debug)]
pub(super) enum Stopped {
    /// The run ended, or its session cannot be followed.
    Ended,
    /// The daemon is gone.
    Lost,
    /// Its parent forgot the child.
    Released,
}

impl Relay {
    pub(super) async fn run(mut self) {
        // A relay of the child that a resume or close aborted may have left
        // the daemon following it for this connection, and the events its
        // forwarder queued would come ahead of this observe's replay.
        if let Err(error) = Attacher::detach(&*self.daemon, &self.session).await {
            tracing::debug!(target: "rho_coding_agent::app::acp::v2::relay", %error, "could not stop following a subagent's session");
        }
        loop {
            let after_entry = {
                let mut state = lock(&self.state);
                state.observing();
                state.resume_after.clone()
            };
            let routed = self.daemon.route_channel(&self.session);
            let params = SessionObserveParams {
                session: self.session.clone(),
                after: self
                    .position
                    .as_ref()
                    .and_then(StreamPosition::cursor)
                    .cloned(),
            };
            let query = SessionObserveQuery::new(params);
            let query = match after_entry {
                Some(entry) => query.with_after_entry(entry),
                None => query,
            };
            let next = match self.daemon.request::<SessionObserveQueried>(&query).await {
                Ok(answer) => {
                    self.begin(&answer);
                    self.read(routed).await
                }
                // The run has yet to open its session, so it has no history
                // a resume would wait for.
                Err(DaemonError::Request(error))
                    if error.error_code() == Some(ErrorCode::SessionBusy) =>
                {
                    self.daemon.unroute(&self.session);
                    self.history_over();
                    tokio::time::sleep(OBSERVE_AGAIN).await;
                    Next::Again
                }
                Err(
                    error @ (DaemonError::Unreachable(_)
                    | DaemonError::Request(ClientError::Closed | ClientError::Frame(_))),
                ) => {
                    tracing::debug!(target: "rho_coding_agent::app::acp::v2::relay", %error, "could not observe a subagent's session");
                    Next::Stop(Stopped::Lost)
                }
                Err(DaemonError::Request(error)) => {
                    tracing::debug!(target: "rho_coding_agent::app::acp::v2::relay", %error, "could not observe a subagent's session");
                    Next::Stop(Stopped::Ended)
                }
            };
            match next {
                Next::Again => {}
                Next::Stop(Stopped::Released) => return,
                Next::Stop(stopped) => {
                    self.daemon.unroute(&self.session);
                    self.history_over();
                    if matches!(stopped, Stopped::Ended) && self.kind.learns_end_from_jobs() {
                        self.learn_how_it_ended().await;
                    }
                    match self.stopped(stopped) {
                        AfterStop::ObserveAgain => continue,
                        AfterStop::Stop => return,
                    }
                }
            }
        }
    }

    /// A prompt can link a child before the daemon reopens it. Once its
    /// saved replay ends, wait for the feed rather than replaying the file
    /// again while the prompt is queued. A held prompt no longer queues.
    async fn reopening(&self) -> bool {
        let query = JobListParams::of_sessions(vec![self.session.clone()]);
        loop {
            let Ok(list) = self.daemon.request::<JobList>(&query).await else {
                return false;
            };
            let Some(job) = list.jobs.iter().find(|job| {
                job.kind == JobKind::Session && job.session.as_ref() == Some(&self.session)
            }) else {
                return false;
            };
            if job.live.is_some() {
                return true;
            }
            if !job.state.in_progress() {
                return false;
            }
            tokio::time::sleep(OBSERVE_AGAIN).await;
        }
    }

    /// Asks the daemon how the child's run ended, unless the host was told
    /// or the parent's background list said: a run that ended before its
    /// session could be followed has a saved replay that does not say, and
    /// one that started and ended between two of its parent's background
    /// reports is never listed. A rare case, so the job list's size is
    /// paid only then.
    async fn learn_how_it_ended(&self) {
        {
            let state = lock(&self.state);
            if state.told == Some(Told::Idle) || state.ended.is_some() {
                return;
            }
        }
        let jobs = match self
            .daemon
            .request::<JobList>(&JobListParams::default())
            .await
        {
            Ok(response) => response.jobs,
            Err(error) => {
                tracing::debug!(target: "rho_coding_agent::app::acp::v2::relay", %error, "could not ask how a subagent's run ended");
                return;
            }
        };
        if let Some(status) = run_ended(&jobs, &self.session) {
            lock(&self.state).ended.get_or_insert(status);
        }
    }

    /// Ends the relay: a child whose work it did not see end ends as the
    /// parent's background list says, now if it said so already, or else
    /// once it does; one the daemon lost with it is `unknown`. Unless the
    /// child was linked while the relay observed it: then the relay
    /// observes it again (see [`ChildState::relay_stopped`]).
    fn stopped(&self, stopped: Stopped) -> AfterStop {
        let mut state = lock(&self.state);
        if state.relay_stopped(stopped) == AfterStop::ObserveAgain {
            return AfterStop::ObserveAgain;
        }
        let (told, update) = match (state.settled(), stopped) {
            (Some(idle), _) => (Told::Idle, idle),
            (None, Stopped::Lost) if state.told != Some(Told::Idle) => (
                Told::Unknown,
                v2::StateUpdate::Unknown(v2::UnknownStateUpdate::new()),
            ),
            // A started session that could not be observed at all, as one
            // since deleted: no background list will say how it is.
            (None, Stopped::Ended) if state.told.is_none() && !self.kind.learns_end_from_jobs() => {
                (
                    Told::Unknown,
                    v2::StateUpdate::Unknown(v2::UnknownStateUpdate::new()),
                )
            }
            (None, Stopped::Lost | Stopped::Ended | Stopped::Released) => return AfterStop::Stop,
        };
        self.tell_locked(&mut state, told, update);
        AfterStop::Stop
    }

    /// Takes the observe's `answer`: the child's directories go on the
    /// parent's association at once, and its options and state once a
    /// replay of its history is over. An observe again after the cursor
    /// shows its replay as [`Show::resumed`] says, and so does a first one
    /// that takes over from a relay that stopped.
    fn begin(&mut self, answer: &SessionAttachAnswer) {
        let response = &answer.response;
        // A history this cuts short ends with this observe's options and
        // state, which the resume expects before it hears it is through.
        let mut reported = false;
        match &mut self.position {
            Some(position) => {
                position.reattached(response);
                // The last observe's state is no longer current.
                reported = matches!(self.show, Show::History { .. });
                self.pending = reported.then(|| (response.options.clone(), response.state));
                // A replay after an entry cut short once it showed its task
                // resumes after the newest entry it stamped (see
                // `Self::cut`), the task shown.
                let took = matches!(self.show, Show::FromTask { took: true });
                self.history_over();
                self.show = match Show::resumed(answer.start()) {
                    Show::FromTask { .. } => Show::FromTask { took },
                    show => show,
                };
            }
            None => {
                self.position = Some(StreamPosition::attached(response));
                if let Show::Skip = self.show {
                    self.show = Show::resumed(answer.start());
                }
            }
        }
        let directories: Vec<v2::AbsolutePath> = response
            .options
            .added_dirs
            .iter()
            .cloned()
            .map(v2::AbsolutePath::new)
            .collect();
        let placed = v2::SubagentUpdate::new(self.child.clone())
            .cwd(v2::AbsolutePath::new(response.workspace.clone()))
            .additional_directories(directories);
        send(
            self.port.cx(),
            &self.parent,
            v2::SessionUpdate::SubagentUpdate(placed),
        );
        if !reported {
            self.pending = Some((response.options.clone(), response.state));
        }
        if let Some(inputs) = &mut self.inputs {
            inputs.listed(response.inputs.clone());
        }
        // The replay starts after this entry, if it resumes after one.
        self.entry = match answer.start() {
            ReplayStart::AfterEntry(entry) => Some(entry.clone()),
            ReplayStart::Tail | ReplayStart::Reset { .. } => None,
        };
        // A history, or a replay after a saved entry, reports them once it
        // is over, so they settle what it showed.
        if !matches!(self.show, Show::History { .. } | Show::FromTask { .. }) {
            self.current();
        }
    }

    /// Reports the child's options and state as the observe began.
    fn current(&mut self) {
        let Some((options, state)) = self.pending.take() else {
            return;
        };
        self.options(&options);
        match self.kind.idle_at_observe(state) {
            Some(idle) => self.tell_locked(&mut lock(&self.state), Told::Idle, idle),
            None => self.busy(Foreground::of(state)),
        }
    }

    async fn read(&mut self, mut routed: mpsc::UnboundedReceiver<Routed>) -> Next {
        if !self
            .position
            .as_ref()
            .is_some_and(StreamPosition::replaying)
        {
            self.replay_over();
        }
        while let Some(next) = routed.recv().await {
            match next {
                Routed::Event {
                    seq,
                    event,
                    after_entry,
                    ..
                } => {
                    if lock(&self.state).released {
                        return Next::Stop(Stopped::Released);
                    }
                    if after_entry.is_some() {
                        self.entry = after_entry;
                    }
                    self.updates.observe(&event);
                    let Some(position) = self.position.as_mut() else {
                        return Next::Stop(Stopped::Ended);
                    };
                    match position.observe(seq) {
                        Part::Live => {
                            // A replay's requests are resolved, or among
                            // those the observe listed.
                            if let Some(inputs) = &mut self.inputs {
                                inputs.event(&event);
                            }
                            self.live(&event);
                        }
                        Part::Replayed { left, .. } => {
                            let task = matches!(event, SessionEvent::UserMessage { .. });
                            if let Show::FromTask { took } = &mut self.show {
                                *took |= task;
                            }
                            match &self.show {
                                Show::Live | Show::FromTask { took: true } => self.live(&event),
                                Show::History { .. } => self.replayed(&event),
                                Show::Skip | Show::FromTask { took: false } => {}
                            }
                            // A task starts a turn; the current state settles
                            // what this says once the replay is over.
                            if task
                                && matches!(self.show, Show::FromTask { .. })
                                && matches!(
                                    lock(&self.state).told,
                                    Some(Told::Idle | Told::Unknown)
                                )
                            {
                                self.busy(Foreground::Running);
                            }
                            if left == 0 {
                                self.replay_over();
                            }
                        }
                    }
                }
                Routed::Detached(DetachReason::Lagged) => {
                    self.cut();
                    return Next::Again;
                }
                // A relay that takes over resumes after the entry this one
                // did, so it may show again what this one showed, rather
                // than skip, as it does not know this one showed the task.
                Routed::Detached(DetachReason::DaemonStopping | DetachReason::Restarting)
                | Routed::Lost => return Next::Stop(Stopped::Lost),
                // The replay of the saved session is over: nothing the host
                // was sent comes after its last stamp, as it may on a live
                // stream, so the next observe resumes after that entry.
                Routed::Detached(DetachReason::NotLoaded) => {
                    lock(&self.state).resume_after = self.entry.take();
                    if self.kind == ChildKind::Started && self.reopening().await {
                        return Next::Again;
                    }
                    return Next::Stop(Stopped::Ended);
                }
                // The run ended, or its session is gone.
                Routed::Detached(_) => return Next::Stop(Stopped::Ended),
            }
        }
        Next::Stop(Stopped::Ended)
    }

    /// The daemon dropped the observe before its replay after a saved entry
    /// was over: the next resumes after the newest entry this one stamped,
    /// which the host has every event up to, so it shows again at most the
    /// events from that stamp on.
    fn cut(&self) {
        let mut state = lock(&self.state);
        if let (Some(_), Some(entry)) = (&state.resume_after, &self.entry) {
            state.resume_after = Some(entry.clone());
        }
    }

    /// Ends the observe's replay: a resume's history of the child, then
    /// the requests it had open, asked once the host has seen the calls
    /// they name.
    fn replay_over(&mut self) {
        // The host has what followed the entry this observe resumed after.
        lock(&self.state).resume_after = None;
        self.history_over();
        if let Some(inputs) = &mut self.inputs {
            inputs.caught_up();
        }
    }

    /// Ends a resume's replay of the child, if one is under way: its
    /// `replay_complete`, then its current options and state, and then
    /// the resume hears it is through. What follows shows live. Any other
    /// replay reports the options and state it held back, if it did.
    fn history_over(&mut self) {
        let show = std::mem::replace(&mut self.show, Show::Live);
        let Show::History { caught_up, .. } = show else {
            self.show = show;
            self.current();
            return;
        };
        send(self.port.cx(), &self.child, replay_complete());
        // The resume answers as soon as it hears, so the current options
        // and state go out first.
        self.current();
        let _ = caught_up.send(());
    }

    /// Relays `event` as it happens.
    fn live(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::UserMessage { .. } => {
                let message = self.task(event);
                send(self.port.cx(), &self.child, message);
            }
            SessionEvent::State { state, .. } => self.busy(Foreground::of(*state)),
            SessionEvent::TurnEnded { outcome, .. } => {
                // The answer text no chunk showed comes before the idle.
                self.mapped(event, Delivery::Live);
                let end = TurnEnd::Ended(prompt::stop_reason(outcome.clone()));
                let idle = v2::IdleStateUpdate::new().stop_reason(requests::stop_reason(&end));
                self.tell_locked(
                    &mut lock(&self.state),
                    Told::Idle,
                    v2::StateUpdate::Idle(idle),
                );
            }
            SessionEvent::OptionsChanged { options } => self.options(options),
            // A started session's title is its parent's title for it too.
            SessionEvent::TitleChanged { title } if self.kind.mirrors_title() => {
                let titled = v2::SubagentUpdate::new(self.child.clone()).title(title.clone());
                send(
                    self.port.cx(),
                    &self.parent,
                    v2::SessionUpdate::SubagentUpdate(titled),
                );
                self.mapped(event, Delivery::Live);
            }
            // A subagent's questions are its parent's requests; a started
            // session's are asked as they come ([`Self::read`]). Its own
            // background work is not shown.
            SessionEvent::InputRequested { .. }
            | SessionEvent::InputResolved { .. }
            | SessionEvent::Background { .. } => {}
            event => self.mapped(event, Delivery::Live),
        }
    }

    /// Relays `event` of a resume's replay as history, which holds no
    /// states.
    fn replayed(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::UserMessage { .. } => {
                let message = self.task(event);
                if let Show::History { port, .. } = &self.show {
                    let replayed = v2::UpdateSessionNotification::new(self.child.clone(), message)
                        .meta(updates::replay_meta());
                    if let Err(error) = port.cx().send_notification(replayed) {
                        tracing::debug!(target: "rho_coding_agent::app::acp::v2::relay", %error, "could not replay a subagent's task over ACP v2");
                    }
                }
            }
            SessionEvent::State { .. }
            | SessionEvent::OptionsChanged { .. }
            | SessionEvent::InputRequested { .. }
            | SessionEvent::InputResolved { .. }
            | SessionEvent::Background { .. } => {}
            // A turn's end holds no state, only the answer text no chunk
            // showed.
            event => self.mapped(event, Delivery::Replay),
        }
    }

    /// Sends `event` as Rho's adapter maps it for any session, through the
    /// history's port for a replay.
    fn mapped(&mut self, event: &SessionEvent, delivery: Delivery) {
        let child = v1::SessionId::new(self.child.0.clone());
        let mapped = self.updates.map(event);
        let port = match (&self.show, delivery) {
            (Show::History { port, .. }, Delivery::Replay) => port,
            _ => &self.port,
        };
        for update in mapped {
            port.forward(updates::notification(&child, update, delivery));
        }
    }

    /// The `session_message` a user message of the child's stream is: the
    /// task its parent gave it.
    fn task(&mut self, event: &SessionEvent) -> v2::SessionUpdate {
        let mut id = None;
        let mut content = Vec::new();
        for update in self.updates.map(event) {
            if let v1::SessionUpdate::UserMessageChunk(chunk) = update {
                id = id.or(chunk.message_id);
                match bridge::<_, v2::ContentBlock>(&chunk.content) {
                    Ok(block) => content.push(block),
                    Err(error) => {
                        tracing::warn!(target: "rho_coding_agent::app::acp::v2::relay", %error, "could not report a subagent's task")
                    }
                }
            }
        }
        let id = id.map_or_else(|| format!("{}-task", self.child.0), |id| id.0.to_string());
        v2::SessionUpdate::SessionMessage(
            v2::SessionMessage::new(id)
                .sender_session_id(self.parent.clone())
                .recipient_session_id(self.child.clone())
                .content(content),
        )
    }

    fn options(&self, options: &SessionOptions) {
        match child_options(options) {
            Ok(update) => send(self.port.cx(), &self.child, update),
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::acp::v2::relay", %error, "could not report a subagent's options")
            }
        }
    }

    /// Tells the host the child is busy as `foreground` says; the turn's
    /// end says how its work stopped, so an idle state tells nothing.
    fn busy(&self, foreground: Foreground) {
        let (told, state) = match foreground {
            Foreground::Running => (
                Told::Running,
                v2::StateUpdate::Running(v2::RunningStateUpdate::new()),
            ),
            Foreground::RequiresAction => (
                Told::RequiresAction,
                v2::StateUpdate::RequiresAction(v2::RequiresActionStateUpdate::new()),
            ),
            Foreground::Idle => return,
        };
        self.tell_locked(&mut lock(&self.state), told, state);
    }

    fn tell_locked(&self, state: &mut ChildState, told: Told, update: v2::StateUpdate) {
        tell(
            self.port.cx(),
            &self.parent,
            &self.child,
            state,
            told,
            update,
        );
    }
}
