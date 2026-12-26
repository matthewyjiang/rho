//! `read`, `wait`, and [`Follow`], which observe a session on a connection
//! of their own: the daemon keeps one attachment per session per
//! connection, so a shared connection would let two calls replace each
//! other's. Observing never loads a session, so none of them starts
//! anything of it, such as its MCP servers, nor brings it the caller's
//! environment (#1672).
//!
//! A [`Follow`] reports the session's news: each time it is done (see
//! [`Watch::done`]) with something it had not reported, such as the session
//! settling or a new request for a person, and why the daemon ended the
//! follow. `wait` is a follow until its first news or its deadline; `rho mcp
//! serve`'s webhook watches keep one for as long as they watch.
//!
//! A linked machine's session is observed on the link's one connection,
//! through the route its notifications take there
//! (`crate::app::mesh::routes`), which one observer of a session holds at
//! a time.

use std::time::Duration;

use rho_protocol::{
    methods::{SessionDetach, SessionObserve},
    ContentBlock, Cursor, DaemonNotification, DetachReason, InputRequest, InputRequestId, JobState,
    Notifications, Replay, Seq, SessionActivity, SessionAttachResponse, SessionDetachParams,
    SessionEvent, SessionEventEnvelope, SessionId, SessionObserveParams, StreamId, TurnId,
    TurnOutcome,
};

use serde::{Deserialize, Serialize};

use super::{
    params::{format_cursor, parse_cursor, WaitResult},
    router::{unless_ending, within_timeout, MachineError, Reached, PEER_TIMEOUT},
    transcript::Transcript,
    ControlError,
};
use crate::{
    app::{
        bot::asked_by_bot,
        daemon_cli::{self, Reach},
        mesh::{
            routes::{Busy, Route},
            supervisor::PeerLink,
        },
        session_runtime::IMPLEMENT_PLAN,
    },
    daemon::{ConnectAs, Connection},
};

/// Which daemon a follow connects to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Connect {
    /// The daemon as `reach` allows.
    Reach(Reach),
    /// The daemon that told its followers it is restarting in place, once
    /// it answers again. Never starts one.
    Restarted,
}

/// Where an observation reads its session.
pub(super) enum Via {
    /// A connection of its own to this machine's daemon.
    Own(Connect),
    /// Linked machine `machine`'s live connection.
    Link { machine: String, link: PeerLink },
}

impl Via {
    /// The observation of a session of `reached`; this machine's daemon
    /// only while it runs, as the core reaches it.
    pub(super) fn of(reached: &Reached<'_>) -> Self {
        match reached {
            Reached::Local(_) => Self::Own(Connect::Reach(Reach::Running)),
            Reached::Peer { machine, link, .. } => Self::Link {
                machine: machine.name.clone(),
                link: link.clone(),
            },
        }
    }
}

/// The connection an observation reads.
enum Observer {
    /// Boxed: a connection is far larger than a link's route.
    Own(Box<Connection>),
    /// The session's route on a link's connection, which `_link` keeps
    /// open while the observation reads it.
    Link { route: Route, _link: PeerLink },
}

/// What the connection read next for the observed session.
enum Notice {
    Event(Seq, SessionEvent),
    /// The daemon dropped the attachment.
    Detached(DetachReason),
    /// The connection closed.
    Closed,
}

/// Whether `event` is a message that its person wrote if nobody else did:
/// what Rho starts an approved plan with is saved with no origin.
fn is_a_message(event: &SessionEvent) -> bool {
    let SessionEvent::UserMessage { content, .. } = event else {
        return false;
    };
    !matches!(&content[..], [ContentBlock::Text { text }] if text == IMPLEMENT_PLAN)
}

/// Whether `event` shows that a turn of the session began. The message a turn
/// begins with may be gone from the replay of a very long one, which then holds
/// others of these.
fn is_of_a_turn(event: &SessionEvent) -> bool {
    matches!(
        event,
        SessionEvent::UserMessage { .. }
            | SessionEvent::AgentMessageChunk { .. }
            | SessionEvent::ThoughtChunk { .. }
            | SessionEvent::ToolCall(_)
            | SessionEvent::Plan { .. }
            | SessionEvent::ProviderRequest
            | SessionEvent::Compaction { .. }
            | SessionEvent::TurnEnded { .. }
            | SessionEvent::PastTurnEnd { .. }
            | SessionEvent::Unknown
    )
}

/// An observation of one session, on its own connection.
struct Attached {
    observer: Observer,
    session: SessionId,
    response: SessionAttachResponse,
    /// Whether an event read so far is a message its person wrote; only a
    /// linked machine's events tell.
    person_wrote: bool,
    /// Whether an event read so far shows that a turn began.
    has_begun: bool,
}

impl Attached {
    async fn open(
        via: Via,
        session: &SessionId,
        after: Option<Cursor>,
    ) -> Result<Self, ControlError> {
        let params = SessionObserveParams {
            session: session.clone(),
            after,
        };
        let (observer, response) = match via {
            Via::Own(connect) => {
                let (connection, observed) = match connect {
                    Connect::Reach(reach) => {
                        let connection = daemon_cli::connect_with(reach, ConnectAs::Agent).await?;
                        let observed = connection.client.request::<SessionObserve>(&params).await;
                        (connection, observed)
                    }
                    Connect::Restarted => {
                        daemon_cli::request_restarted::<SessionObserve>(ConnectAs::Agent, &params)
                            .await?
                    }
                };
                (Observer::Own(Box::new(connection)), observed?)
            }
            Via::Link { machine, link } => {
                let route = link
                    .routes
                    .observe(&link.client, session, PEER_TIMEOUT)
                    .await
                    .map_err(|Busy| MachineError::Busy {
                        machine: machine.clone(),
                        session: session.clone(),
                    })?;
                let response =
                    within_timeout(&machine, link.client.request::<SessionObserve>(&params))
                        .await??;
                (Observer::Link { route, _link: link }, response)
            }
        };
        Ok(Self {
            observer,
            session: session.clone(),
            response,
            person_wrote: false,
            has_begun: false,
        })
    }

    /// What the connection reads next of the session.
    async fn next(&mut self) -> Notice {
        loop {
            let notification = match &mut self.observer {
                Observer::Own(connection) => {
                    let notifications: &mut Notifications = &mut connection.notifications;
                    notifications.recv().await
                }
                Observer::Link { route, .. } => route.recv().await,
            };
            match notification {
                // A link's come with who wrote a message.
                Some(DaemonNotification::SessionEventEnvelope(SessionEventEnvelope {
                    params,
                    origin,
                    ..
                })) if params.session == self.session => {
                    self.person_wrote |= origin.is_none() && is_a_message(&params.event);
                    self.has_begun |= is_of_a_turn(&params.event);
                    return Notice::Event(params.seq, params.event);
                }
                Some(DaemonNotification::SessionEvent(params))
                    if params.session == self.session =>
                {
                    self.has_begun |= is_of_a_turn(&params.event);
                    return Notice::Event(params.seq, params.event);
                }
                Some(DaemonNotification::SessionDetached(params))
                    if params.session == self.session =>
                {
                    return Notice::Detached(params.reason)
                }
                Some(_) => {}
                None => return Notice::Closed,
            }
        }
    }

    /// Detaches. Its own connection closes when this drops either way;
    /// asking first lets the daemon drop the subscription at once. A
    /// link's route detaches as it drops.
    async fn detach(self) {
        let Observer::Own(connection) = self.observer else {
            return;
        };
        let _ = connection
            .client
            .request::<SessionDetach>(&SessionDetachParams {
                session: self.session.clone(),
            })
            .await;
    }
}

/// The session's transcript as text: its saved turns, then the turn in
/// progress.
pub(super) async fn transcript(via: Via, session: &SessionId) -> Result<String, ControlError> {
    let linked = matches!(via, Via::Link { .. });
    let reading = async {
        let mut attached = Attached::open(via, session, None).await?;
        let mut transcript = Transcript::default();
        for _ in 0..attached.response.replay_events {
            match attached.next().await {
                Notice::Event(_, event) => transcript.push(&event),
                Notice::Detached(_) => break,
                Notice::Closed => return Err(rho_protocol::ClientError::Closed.into()),
            }
        }
        attached.detach().await;
        Ok(transcript.text())
    };
    if linked {
        unless_ending(reading).await
    } else {
        reading.await
    }
}

/// The agent the session runs as, by id, which its replay names first;
/// `None` when the replay ends without naming one.
pub(super) async fn agent(via: Via, session: &SessionId) -> Result<Option<String>, ControlError> {
    let mut attached = Attached::open(via, session, None).await?;
    let mut agent = None;
    for _ in 0..attached.response.replay_events {
        match attached.next().await {
            Notice::Event(_, SessionEvent::Agent { id }) => {
                agent = Some(id);
                break;
            }
            Notice::Event(..) => {}
            Notice::Detached(_) => break,
            Notice::Closed => return Err(rho_protocol::ClientError::Closed.into()),
        }
    }
    attached.detach().await;
    Ok(agent)
}

/// Follows the session from `after` until it is done (see [`Watch::done`])
/// or `timeout` passes, and reports where it is. In a daemon asked to end,
/// which waits for the requests it read, it reports that at once: a session
/// of its own detaches the follow then, and a linked machine's, which goes
/// on, ends it here.
pub(super) async fn wait(
    via: Via,
    session: SessionId,
    after: Option<Cursor>,
    timeout: Duration,
) -> Result<WaitResult, ControlError> {
    let deadline = tokio::time::Instant::now() + timeout;
    // The replay arrives at once; the deadline bounds only the wait for
    // live events. `next` is polled before the deadline, so a session
    // done already is reported even with no time to wait.
    let linked = matches!(via, Via::Link { .. });
    let opening = Follow::open(via, session, after);
    let mut follow = if linked {
        unless_ending(opening).await?
    } else {
        opening.await?
    };
    let result = tokio::select! {
        biased;
        next = follow.next() => match next {
            Followed::News(result) => result,
            // Dropped, as a lagging client is: report what was seen, and the
            // next call resumes from the cursor.
            Followed::Ended(FollowEnd::Detached(_)) => return Ok(follow.now()),
            Followed::Ended(FollowEnd::Closed) => {
                return Err(rho_protocol::ClientError::Closed.into())
            }
        },
        () = tokio::time::sleep_until(deadline) => follow.now(),
        () = crate::daemon::ending_here(), if linked => follow.now(),
    };
    follow.detach().await;
    Ok(result)
}

/// Where a session of a linked machine is, in one look.
pub(crate) struct Look {
    /// Its cursor is where a next look can go on.
    pub(crate) at: WaitResult,
    /// Whether its person wrote in it past the cursor this look went on from.
    pub(crate) person_wrote: bool,
    /// Whether it shows that a turn began past that cursor. A `queued` turn can
    /// have begun: it waits for a slot again.
    pub(crate) has_begun: bool,
    /// Another one than at an earlier look if that machine restarted since, or
    /// unloaded the session.
    pub(crate) stream: StreamId,
}

/// Looks at `session` on linked machine `machine`, from `after`. It holds the
/// session from no other reader for longer than that.
pub(crate) async fn look(
    machine: String,
    link: PeerLink,
    session: SessionId,
    after: Option<&str>,
) -> Result<Look, ControlError> {
    let after = after.map(parse_cursor).transpose()?;
    let follow = Follow::open(Via::Link { machine, link }, session, after).await?;
    if let Some(FollowEnd::Closed) = follow.ended {
        return Err(rho_protocol::ClientError::Closed.into());
    }
    let look = Look {
        at: follow.now(),
        person_wrote: follow.attached.person_wrote,
        has_begun: follow.attached.has_begun,
        stream: follow.attached.response.stream.clone(),
    };
    follow.detach().await;
    Ok(look)
}

/// A follow of one session: where it is, and its news as it comes.
pub(crate) struct Follow {
    attached: Attached,
    watch: Watch,
    /// Why the follow ended, once it did.
    ended: Option<FollowEnd>,
    /// Whether it read an event past its replay.
    progressed: bool,
}

/// What [`Follow::next`] read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Followed {
    /// The session is done with something not reported yet: where it is.
    News(WaitResult),
    /// Nothing more follows on this follow.
    Ended(FollowEnd),
}

/// Why a follow ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FollowEnd {
    /// The daemon dropped it.
    Detached(DetachReason),
    /// The connection to the daemon closed.
    Closed,
}

/// What makes the session's state news: the turn it is of, the requests
/// open for a person, and whether it settled or waits for one. A follow
/// reports each key once while the session stays done with it; `rho mcp
/// serve`'s webhook watches keep the last one they delivered, so they tell
/// the settle from the `waiting_for_input` news of the same turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NewsKey {
    pub(crate) state: JobState,
    #[serde(default)]
    pub(crate) turn: Option<TurnId>,
    #[serde(default)]
    pub(crate) inputs: Vec<InputRequestId>,
}

impl NewsKey {
    /// The key of `news`, as a follow reported it.
    pub(crate) fn of(news: &WaitResult) -> Self {
        Self {
            state: news.state,
            turn: news.turn.clone(),
            inputs: news.inputs.iter().map(|open| open.id).collect(),
        }
    }
}

impl Follow {
    /// Follows this machine's `session` from its start, on a connection of
    /// its own reaching the daemon as `connect` says, as a front end that
    /// follows a session beyond one `wait` does once it checked its caller
    /// may `wait` for it.
    pub(crate) async fn start(session: &SessionId, connect: Connect) -> Result<Self, ControlError> {
        Self::open(Via::Own(connect), session.clone(), None).await
    }

    /// Observes `session` from `after` and reads the replay, so
    /// [`Self::now`] says where the session is.
    pub(super) async fn open(
        via: Via,
        session: SessionId,
        after: Option<Cursor>,
    ) -> Result<Self, ControlError> {
        let mut attached = Attached::open(via, &session, after.clone()).await?;
        let response = &attached.response;
        // A tail resumes the caller's cursor; a reset starts the stream over.
        let resumed = after
            .filter(|cursor| response.replay == Replay::Tail && cursor.stream == response.stream)
            .map_or(Seq(0), |cursor| cursor.seq);
        let mut watch = Watch {
            session,
            stream: response.stream.clone(),
            seq: resumed,
            state: response.state,
            turn: response.turn.clone(),
            ended: None,
            inputs: Vec::new(),
            activity: None,
            reported: None,
        };
        for request in &response.inputs {
            watch.asked(request);
        }
        // The replay ends in the state the attach reported, then the
        // session's activity.
        let mut ended = None;
        for _ in 0..attached.response.replay_events {
            match attached.next().await {
                Notice::Event(seq, event) => watch.push(seq, &event),
                Notice::Detached(reason) => {
                    ended = Some(FollowEnd::Detached(reason));
                    break;
                }
                Notice::Closed => {
                    ended = Some(FollowEnd::Closed);
                    break;
                }
            }
        }
        watch.finish_replay(attached.response.state, attached.response.turn.clone());
        Ok(Self {
            attached,
            watch,
            ended,
            progressed: false,
        })
    }

    /// Where the session is, as far as the follow has read.
    pub(crate) fn now(&self) -> WaitResult {
        self.watch.result()
    }

    /// The session's next news, the first being where it is when it is
    /// done already, or why the follow ended. Once ended, it stays ended.
    /// Cancel-safe: an event is applied only once it was read.
    pub(crate) async fn next(&mut self) -> Followed {
        loop {
            if let Some(news) = self.watch.news() {
                return Followed::News(news);
            }
            if let Some(end) = self.ended {
                return Followed::Ended(end);
            }
            match self.attached.next().await {
                Notice::Event(seq, event) => {
                    self.progressed = true;
                    self.watch.push(seq, &event);
                }
                Notice::Detached(reason) => self.ended = Some(FollowEnd::Detached(reason)),
                Notice::Closed => self.ended = Some(FollowEnd::Closed),
            }
        }
    }

    /// Whether the follow read an event past its replay: a follow the
    /// daemon ends without one saw nothing a reopen would not replay.
    pub(crate) fn progressed(&self) -> bool {
        self.progressed
    }

    /// Ends the follow, telling the daemon unless it ended it.
    pub(crate) async fn detach(self) {
        if self.ended.is_none() {
            self.attached.detach().await;
        }
    }
}

/// Whether the session's turn still runs.
fn turn_runs(state: JobState) -> bool {
    matches!(state, JobState::Running | JobState::Queued)
}

/// What a follow has seen of the session so far.
struct Watch {
    session: SessionId,
    stream: StreamId,
    seq: Seq,
    state: JobState,
    /// The turn `state` is of.
    turn: Option<TurnId>,
    /// The last turn end seen.
    ended: Option<Ended>,
    /// The input requests open, the turn's and its subagents'.
    inputs: Vec<InputRequest>,
    /// Whether the session is settled, as it last said; `None` from a
    /// stream that does not say, as a subagent run's.
    activity: Option<SessionActivity>,
    /// The news last reported, while the session is still done with it.
    reported: Option<NewsKey>,
}

/// A turn's end, as its `turn_ended` told it.
#[derive(Clone)]
struct Ended {
    turn: TurnId,
    outcome: TurnOutcome,
    /// The last seq seen before it: where a wait that cannot return the
    /// outcome as final yet resumes, so the next one reads it again.
    before: Seq,
}

impl Watch {
    /// `request` is open. What the bot asks holds up no turn, and only its
    /// person is to answer it, so nothing waits for that here.
    fn asked(&mut self, request: &InputRequest) {
        let is_new = !self.inputs.iter().any(|open| open.id == request.id);
        if is_new && asked_by_bot(&request.ask).is_none() {
            self.inputs.push(request.clone());
        }
    }

    /// The replay is over: the attach's snapshot says where the job is.
    fn finish_replay(&mut self, state: JobState, turn: Option<TurnId>) {
        self.state = state;
        self.turn = turn;
    }

    /// Whether the session is done: it waits for a person, or no turn runs
    /// and the session settled, so none starts but a prompt, or a subagent
    /// asks a person something. A stream that does not report activity is
    /// done once its turn stops running. A session that waits for input
    /// moves on only once someone answers: a person, or for a question, the
    /// session that started it.
    fn done(&self) -> bool {
        match self.state {
            JobState::WaitingForInput => true,
            state if turn_runs(state) => false,
            _ => self.activity.is_none_or(SessionActivity::is_settled) || !self.inputs.is_empty(),
        }
    }

    /// Where the session is, when it is done with something not reported
    /// yet: the follow's first look at a session done already, the session
    /// settling, or a new request for a person. Once it is not done, what
    /// it was done with is news again.
    fn news(&mut self) -> Option<WaitResult> {
        if !self.done() {
            self.reported = None;
            return None;
        }
        let key = NewsKey {
            state: self.state,
            turn: self.turn.clone(),
            inputs: self.inputs.iter().map(|open| open.id).collect(),
        };
        if self.reported.as_ref() == Some(&key) {
            return None;
        }
        self.reported = Some(key);
        Some(self.result())
    }

    fn push(&mut self, seq: Seq, event: &SessionEvent) {
        let before = self.seq;
        self.seq = self.seq.max(seq);
        match event {
            SessionEvent::State { state, turn } => {
                self.state = *state;
                self.turn.clone_from(turn);
            }
            SessionEvent::TurnEnded { turn, outcome } => {
                self.ended = Some(Ended {
                    turn: turn.clone(),
                    outcome: outcome.clone(),
                    before,
                });
            }
            SessionEvent::InputRequested { request } => self.asked(request),
            SessionEvent::InputResolved { id, .. } => self.inputs.retain(|open| open.id != *id),
            SessionEvent::InputHolderChanged { id, held_by } => {
                if let Some(open) = self.inputs.iter_mut().find(|open| open.id == *id) {
                    open.set_held_by(held_by.clone());
                }
            }
            SessionEvent::Activity { state } => self.activity = Some(*state),
            _ => {}
        }
    }

    /// Where the session is, as `wait` reports it.
    fn result(&self) -> WaitResult {
        let done = self.done();
        // The last turn is over, whether or not the session settled: its
        // outcome is reported even while background work keeps `done`
        // false, so a session that never settles, as one with a task left
        // running, still hands back its answer.
        let turn_over = !turn_runs(self.state) && self.state != JobState::WaitingForInput;
        // Only the end of the turn the job's state is of counts: a reset
        // replays the turn before's.
        let end = self
            .ended
            .as_ref()
            .filter(|end| Some(&end.turn) == self.turn.as_ref());
        // Until the outcome is final (the session is done with the turn
        // over), resume before the turn's end, so the next wait reads it
        // again and returns it, or a later turn's, such as one the daemon
        // starts to deliver a result. A deadline or detach that splits a
        // turn's end from its terminal state is held back the same way.
        let checkpoint = match end {
            Some(end) if !(done && turn_over) => end.before,
            Some(_) | None => self.seq,
        };
        WaitResult {
            session: self.session.clone(),
            state: self.state,
            done,
            // The job list knows it, not the session's events.
            queue: None,
            outcome: end.filter(|_| turn_over).map(|end| end.outcome.clone()),
            turn: self.turn.clone(),
            // Whether or not it is done: a subagent's question is open while
            // a turn runs, and the session that started this one may answer
            // it then.
            inputs: self.inputs.clone(),
            // Seq 0 is no position: a cursor at it always resets.
            cursor: (checkpoint > Seq(0)).then(|| {
                format_cursor(&Cursor {
                    stream: self.stream.clone(),
                    seq: checkpoint,
                })
            }),
        }
    }
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;
