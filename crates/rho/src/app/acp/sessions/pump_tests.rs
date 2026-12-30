use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use agent_client_protocol::{
    v1::schema::{
        CompleteElicitationNotification, ContentBlock, CreateElicitationRequest,
        CreateElicitationResponse, RequestPermissionRequest, RequestPermissionResponse,
        SessionId as AcpSessionId, SessionNotification, SessionUpdate,
    },
    Error as AcpError,
};
use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, AnswerStop, BackgroundItem, BackgroundStatus, BackgroundWork, Cursor,
    DetachReason, JobState, Replay, Seq, SessionAttachResponse, SessionEvent, SessionId,
    SessionSetup, TurnId, TurnOutcome,
};
use tokio::sync::{mpsc, oneshot, watch};

use super::spawn;
use crate::{
    app::{
        acp::{
            daemon,
            host_features::{HostFeatures, Turns},
            inputs::{Asking, InputContext, QuestionTimeouts},
            sessions::{
                Accept, Attacher, Attachment, Control, Inbound, Opening, ReplayFrom, Resync,
                Shared, Show, Waiter,
            },
            AcpClientPort, BackgroundChanged, Foreground, TurnEnd,
        },
        daemon_client::{test_support::attach_response, Daemon, Routed},
    },
    herdr::HerdrReporter,
};

const SESSION: &str = "s1";

/// A host that records the updates it is sent.
#[derive(Default)]
struct Host {
    sent: Mutex<Vec<SessionNotification>>,
    /// What the host was told of turns, in order: the foreground
    /// `foreground_changed` reported, how each ended, as `turn_ended` told
    /// (a stop reason, `failed`, or `unseen`), `background` for each
    /// background change, and `unobservable` for each loss of the session.
    turns: Mutex<Vec<String>>,
    /// Each background list `background_changed` reported, with the
    /// foreground the repeated state carried, if one was repeated.
    background: Mutex<Vec<(Option<Foreground>, Vec<BackgroundWork>)>>,
}

impl Host {
    /// The ids of the user messages the host was shown.
    fn echoed(&self) -> Vec<String> {
        let sent = self.sent.lock().unwrap();
        sent.iter()
            .filter_map(|notification| match &notification.update {
                SessionUpdate::UserMessageChunk(chunk) => {
                    chunk.message_id.as_ref().map(|id| id.0.to_string())
                }
                _ => None,
            })
            .collect()
    }
}

impl AcpClientPort for Host {
    fn send_session_notification(
        &self,
        notification: SessionNotification,
    ) -> Pin<Box<dyn Future<Output = Result<(), AcpError>> + Send + '_>> {
        self.sent.lock().unwrap().push(notification);
        Box::pin(std::future::ready(Ok(())))
    }

    fn request_permission(
        &self,
        _request: RequestPermissionRequest,
    ) -> Pin<Box<dyn Future<Output = Result<RequestPermissionResponse, AcpError>> + Send + '_>>
    {
        Box::pin(std::future::ready(Err(AcpError::internal_error())))
    }

    fn create_elicitation(
        &self,
        _request: CreateElicitationRequest,
    ) -> Pin<Box<dyn Future<Output = Result<CreateElicitationResponse, AcpError>> + Send + '_>>
    {
        Box::pin(std::future::ready(Err(AcpError::internal_error())))
    }

    fn complete_elicitation(
        &self,
        _notification: CompleteElicitationNotification,
    ) -> Pin<Box<dyn Future<Output = Result<(), AcpError>> + Send + '_>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn turn_ended(
        &self,
        _session_id: &AcpSessionId,
        end: TurnEnd,
        _background: &[rho_protocol::BackgroundWork],
    ) {
        let end = match end {
            TurnEnd::Ended(Ok(stop_reason)) => format!("{stop_reason:?}"),
            TurnEnd::Ended(Err(_)) => "failed".to_owned(),
            TurnEnd::Unseen => "unseen".to_owned(),
        };
        self.turns.lock().unwrap().push(end);
    }

    fn foreground_changed(
        &self,
        _session_id: &AcpSessionId,
        foreground: Foreground,
        _background: &[BackgroundWork],
    ) {
        self.turns.lock().unwrap().push(format!("{foreground:?}"));
    }

    fn unobservable(&self, _session_id: &AcpSessionId) {
        self.turns.lock().unwrap().push("unobservable".to_owned());
    }

    fn background_changed(&self, _session_id: &AcpSessionId, change: BackgroundChanged<'_>) {
        self.turns.lock().unwrap().push("background".to_owned());
        self.background
            .lock()
            .unwrap()
            .push((change.foreground, change.current.to_vec()));
    }
}

/// A daemon that answers attaches from a script, recording the cursor each
/// resumed after.
#[derive(Default)]
struct Script {
    answers: Mutex<VecDeque<Result<SessionAttachResponse, AcpError>>>,
    after: Mutex<Vec<Option<Seq>>>,
    /// How often the session was reported as seen.
    seen: AtomicU64,
}

impl Attacher for Script {
    fn attach<'a>(
        &'a self,
        _session: &'a SessionId,
        after: Option<&'a Cursor>,
        _setup: &'a SessionSetup,
    ) -> Pin<Box<dyn Future<Output = Result<SessionAttachResponse, AcpError>> + Send + 'a>> {
        self.after
            .lock()
            .unwrap()
            .push(after.map(|cursor| cursor.seq));
        let answer = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("an attach the test did not script");
        Box::pin(std::future::ready(answer))
    }

    fn detach<'a>(
        &'a self,
        _session: &'a SessionId,
    ) -> Pin<Box<dyn Future<Output = Result<(), AcpError>> + Send + 'a>> {
        Box::pin(std::future::ready(Ok(())))
    }

    /// The test hosts show no process output, so the pump reads none.
    fn process_output<'a>(
        &'a self,
        _session: &'a SessionId,
        _process: &'a str,
        _from: u64,
    ) -> Pin<Box<dyn Future<Output = Option<wire::ProcessOutput>> + Send + 'a>> {
        Box::pin(std::future::ready(None))
    }

    fn mark_seen(self: Arc<Self>, _session: SessionId) {
        self.seen.fetch_add(1, Ordering::Relaxed);
    }
}

fn user(id: &str) -> SessionEvent {
    SessionEvent::UserMessage {
        message: wire::MessageId::new(id),
        content: vec![wire::ContentBlock::Text { text: id.into() }],
        steer: None,
    }
}

fn answered(text: &str) -> TurnOutcome {
    TurnOutcome::Answered {
        text: text.into(),
        stop: AnswerStop::EndTurn,
    }
}

fn ended(turn: &str, outcome: TurnOutcome) -> SessionEvent {
    SessionEvent::TurnEnded {
        turn: TurnId::new(turn),
        outcome,
    }
}

/// Turn `turn` started.
fn running(turn: &str) -> SessionEvent {
    SessionEvent::State {
        state: JobState::Running,
        turn: Some(TurnId::new(turn)),
    }
}

/// A prompt of this host's, armed on the pump.
struct Prompt {
    outcome: oneshot::Receiver<Result<TurnOutcome, AcpError>>,
    accepted: Arc<Mutex<Option<String>>>,
}

impl Prompt {
    /// How the prompt ended, or `None` while it waits.
    fn outcome(&mut self) -> Option<Result<TurnOutcome, AcpError>> {
        self.outcome.try_recv().ok()
    }

    fn accepted(&self) -> Option<String> {
        self.accepted.lock().unwrap().clone()
    }
}

/// One pump, started on an opening attach with nothing to replay.
struct Pump {
    inbound: mpsc::UnboundedSender<Inbound>,
    shared: Arc<Shared>,
    host: Arc<Host>,
    script: Arc<Script>,
    seq: u64,
}

impl Pump {
    fn start(state: JobState, turn: Option<&str>, script: Script) -> Self {
        Self::opening(attach_response(Replay::Reset, 0, state, turn), script)
    }

    /// A pump started on the opening attach `response`, whose replay the
    /// host already has.
    fn opening(response: SessionAttachResponse, script: Script) -> Self {
        Self::told_of(Turns::default(), response, script)
    }

    /// As [`Self::opening`], for a host that can be told of `turns`.
    fn told_of(turns: Turns, response: SessionAttachResponse, script: Script) -> Self {
        let host = Arc::new(Host::default());
        let script = Arc::new(script);
        let shared = Arc::new(Shared {
            options: Mutex::new(response.options.clone()),
            background: Mutex::default(),
            attachment: watch::channel(Attachment::Stale).0,
        });
        let port: Arc<dyn AcpClientPort> = host.clone();
        let context = InputContext {
            daemon: Arc::new(Daemon::for_frontend()),
            session: SessionId::new(SESSION),
            acp_id: AcpSessionId::new(SESSION),
            port,
            features: HostFeatures {
                turns,
                ..HostFeatures::default()
            },
            placeholders: Arc::new(AtomicU64::new(0)),
            asks: Default::default(),
            cancels: Default::default(),
            timeouts: QuestionTimeouts::Hold,
            asking: Asking::now(),
        };
        let (inbound, receiver) = mpsc::unbounded_channel();
        let (replayed, _) = oneshot::channel();
        let (gate, gate_receiver) = oneshot::channel();
        let _ = gate.send(());
        let attacher: Arc<dyn Attacher> = script.clone();
        spawn(
            context,
            attacher,
            (inbound.downgrade(), receiver),
            Arc::clone(&shared),
            SessionSetup::default(),
            &HerdrReporter::from_env_vars(|_| None),
            Opening {
                response,
                show: Show::Skip,
                replayed,
                gate: gate_receiver,
            },
        );
        Self {
            inbound,
            shared,
            host,
            script,
            seq: 0,
        }
    }

    fn routed(&self, routed: Routed) {
        self.inbound.send(Inbound::Routed(routed)).unwrap();
    }

    /// A live event, numbered after the last.
    fn live(&mut self, event: SessionEvent) {
        self.seq += 1;
        self.event(self.seq, event);
    }

    fn event(&self, seq: u64, event: SessionEvent) {
        self.routed(Routed::Event {
            seq: Seq(seq),
            event,
            after_entry: None,
            origin: None,
            about: None,
            notification: None,
        });
    }

    /// Arms a prompt the daemon answered with turn `turn`, or refused.
    fn arm(&self, turn: Option<&str>) -> Prompt {
        let (began, answered) = oneshot::channel();
        if let Some(turn) = turn {
            began.send(TurnId::new(turn)).unwrap();
        }
        let (outcome, receiver) = oneshot::channel();
        let accepted = Arc::new(Mutex::new(None));
        let heard = Arc::clone(&accepted);
        let accept: Accept = Box::new(move |id| *heard.lock().unwrap() = Some(id.0.to_string()));
        let waiter = Waiter {
            outcome,
            accept: Arc::new(Mutex::new(Some(accept))),
        };
        self.inbound
            .send(Inbound::Control(Control::Arm {
                waiter,
                turn: answered,
            }))
            .unwrap();
        Prompt {
            outcome: receiver,
            accepted,
        }
    }

    /// Returns once the pump handled everything sent before.
    async fn flush(&self) {
        let (done, flushed) = oneshot::channel();
        self.inbound
            .send(Inbound::Control(Control::Flush(done)))
            .unwrap();
        flushed.await.unwrap();
    }

    /// The text of each agent message chunk the host was sent.
    fn replies(&self) -> Vec<String> {
        let sent = self.host.sent.lock().unwrap();
        sent.iter()
            .filter_map(|notification| match &notification.update {
                SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
                    ContentBlock::Text(text) => Some(text.text.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    fn attachment(&self) -> Attachment {
        *self.shared.attachment.borrow()
    }
}

/// What a test drives a pump with.
#[derive(Clone)]
enum Step {
    /// A prompt the daemon answered with this turn, or refused.
    Arm(Option<&'static str>),
    Live(SessionEvent),
}

/// What a prompt and its host saw.
#[derive(Debug, PartialEq)]
struct Seen {
    outcome: Option<Result<TurnOutcome, AcpError>>,
    accepted: Option<String>,
    echoed: Vec<String>,
}

// Covers: a prompt is matched to its turn by the id the daemon answered it
// with: that turn's user message is the prompt's (accepted, not echoed) and
// that turn's end ends the prompt, while another client's turn, started
// and ended in between, does neither and is echoed; a prompt the daemon
// refused waits on no turn.
// Owner: ACP session pump
#[tokio::test]
async fn armed_prompts_match_their_own_turn() {
    use Step::{Arm, Live};
    let own_turn = || {
        vec![
            Live(running("t1")),
            Live(user("m1")),
            Live(ended("t1", answered("a"))),
        ]
    };
    let cases = [
        (
            "own turn",
            [vec![Arm(Some("t1"))], own_turn()].concat(),
            Seen {
                outcome: Some(Ok(answered("a"))),
                accepted: Some("m1".into()),
                echoed: vec![],
            },
        ),
        (
            "another client's turn after arming is not the prompt's",
            [
                vec![
                    Arm(Some("t1")),
                    Live(running("t0")),
                    Live(user("m0")),
                    Live(ended("t0", TurnOutcome::Cancelled)),
                ],
                own_turn(),
            ]
            .concat(),
            Seen {
                outcome: Some(Ok(answered("a"))),
                accepted: Some("m1".into()),
                echoed: vec!["m0".into()],
            },
        ),
        (
            "turn still running",
            vec![Arm(Some("t1")), Live(running("t1")), Live(user("m1"))],
            Seen {
                outcome: None,
                accepted: Some("m1".into()),
                echoed: vec![],
            },
        ),
        (
            "a refused prompt waits on no turn, so every message is another client's",
            [vec![Arm(None)], own_turn()].concat(),
            Seen {
                outcome: None,
                accepted: None,
                echoed: vec!["m1".into()],
            },
        ),
    ];
    for (label, steps, expected) in cases {
        let mut pump = Pump::start(JobState::Idle, None, Script::default());
        let mut prompt = None;
        for step in steps {
            match step {
                Arm(turn) => prompt = Some(pump.arm(turn)),
                Live(event) => pump.live(event),
            }
        }
        pump.flush().await;
        let mut prompt = prompt.expect("every row arms");
        let seen = Seen {
            outcome: prompt.outcome(),
            accepted: prompt.accepted(),
            echoed: pump.host.echoed(),
        };
        assert_eq!(seen, expected, "{label}");
    }
}

// Covers: an answer no chunk showed reaches the host as the prompt's turn
// ends, also after a history the host already has whose last reply reads
// the same: the host's own prompt, which it is not echoed, still starts a
// new reply
// Owner: ACP session pump
#[tokio::test]
async fn an_unstreamed_answer_reaches_the_host_after_a_skipped_history() {
    let response = attach_response(Replay::Reset, 2, JobState::Idle, None);
    let mut pump = Pump::opening(response, Script::default());
    pump.live(user("m0"));
    pump.live(SessionEvent::AgentMessageChunk {
        message: wire::MessageId::new("r0"),
        text: "Done.".into(),
    });
    let mut prompt = pump.arm(Some("t1"));
    pump.live(running("t1"));
    pump.live(user("m1"));
    pump.live(ended("t1", answered("Done.")));
    pump.flush().await;

    assert_eq!(
        (
            pump.replies(),
            prompt.outcome().map(|outcome| outcome.is_ok())
        ),
        (vec!["Done.".to_owned()], Some(true))
    );
}

// Covers: a host told that a turn it did not prompt is running, at attach
// (ACP v2 `session/resume` reports `running`) or as it begins (another
// client's prompt, or a turn the daemon starts as background work
// finishes), must hear that turn end, with its stop reason, or unseen once
// the pump lost track of it; otherwise the host shows the session running
// forever. A prompt of the host's takes over, and only its own end is told:
// T3 Code closes its pending prompt on any `idle`, so one for the old turn
// would end the new prompt early. A pump that loses the daemon tells the
// host it can no longer observe the session, not that the turn ended, and
// once it attaches again, the session's state and the running turn's end.
// A host's resume of the open session resyncs in place: the prompt's turn
// ending in the replayed history settles it, and a turn the resume reports
// running is followed to its end.
// Owner: ACP session pump
#[tokio::test]
async fn the_turn_running_at_attach_reports_its_end() {
    enum Step {
        Live(SessionEvent),
        /// A prompt of this host's the daemon answered with this turn.
        Arm(&'static str),
        /// The attachment fell behind and attached again with this answer.
        Lagged(Box<SessionAttachResponse>),
        /// An event of the reattach's replay, by its sequence number.
        Replayed(u64, SessionEvent),
        Detached(DetachReason),
        /// A request found the session stale and attached again with this
        /// answer.
        Resumed(Box<SessionAttachResponse>),
        /// The host resumed the open session, which attached again in place
        /// from here, with this answer, and the host has the response.
        Resynced(From, Box<SessionAttachResponse>),
    }
    /// Where a resync replays from.
    enum From {
        Start,
        Cursor,
    }
    use Step::{Arm, Detached, Lagged, Live, Replayed, Resumed, Resynced};
    let failed = TurnOutcome::Failed {
        error: wire::TurnError {
            kind: wire::TurnErrorKind::Provider,
            message: "provider down".into(),
        },
    };
    let cases = [
        (
            "ends with its stop reason",
            Some("t0"),
            vec![Live(user("m0")), Live(ended("t0", TurnOutcome::Cancelled))],
            vec!["Cancelled"],
        ),
        (
            "ends failed",
            Some("t0"),
            vec![Live(ended("t0", failed))],
            vec!["failed"],
        ),
        (
            "a reattach that finds it running still waits for its end",
            Some("t0"),
            vec![
                Lagged(Box::new(attach_response(
                    Replay::Reset,
                    0,
                    JobState::Running,
                    Some("t0"),
                ))),
                Live(ended("t0", answered("a"))),
            ],
            vec!["EndTurn"],
        ),
        (
            "a reset reattach replays its end",
            Some("t0"),
            vec![
                Lagged(Box::new(attach_response(
                    Replay::Reset,
                    2,
                    JobState::Completed,
                    Some("t0"),
                ))),
                Replayed(0, user("m0")),
                Replayed(1, ended("t0", answered("a"))),
            ],
            vec!["EndTurn"],
        ),
        (
            "a reattach whose replay no longer holds its end",
            Some("t0"),
            vec![Lagged(Box::new(attach_response(
                Replay::Reset,
                0,
                JobState::Completed,
                Some("t0"),
            )))],
            vec!["unseen"],
        ),
        (
            "an attachment that ends loses track of it",
            Some("t0"),
            vec![Detached(DetachReason::DaemonStopping)],
            vec!["unobservable"],
        ),
        (
            "attaching again after a loss reports the state and follows the turn",
            Some("t0"),
            vec![
                Detached(DetachReason::Restarting),
                Resumed(Box::new(attach_response(
                    Replay::Reset,
                    0,
                    JobState::Running,
                    Some("t0"),
                ))),
                Live(ended("t0", answered("a"))),
            ],
            vec!["unobservable", "Running", "EndTurn"],
        ),
        (
            "attaching again after a loss finds the session idle",
            Some("t0"),
            vec![
                Detached(DetachReason::Restarting),
                Resumed(Box::new(attach_response(
                    Replay::Reset,
                    0,
                    JobState::Completed,
                    Some("t0"),
                ))),
            ],
            vec!["unobservable", "Idle"],
        ),
        (
            "a prompt after a loss reports its own turn, with no idle first",
            Some("t0"),
            vec![
                Detached(DetachReason::Restarting),
                Resumed(Box::new(attach_response(
                    Replay::Reset,
                    0,
                    JobState::Completed,
                    Some("t0"),
                ))),
                Arm("t1"),
                Live(running("t1")),
                Live(user("m1")),
                Live(ended("t1", answered("a"))),
            ],
            vec!["unobservable", "EndTurn"],
        ),
        (
            "work that changed during a loss is announced before the state",
            Some("t0"),
            vec![
                Detached(DetachReason::Restarting),
                Resumed(Box::new({
                    let mut resumed =
                        attach_response(Replay::Reset, 0, JobState::Completed, Some("t0"));
                    resumed.background = vec![BackgroundWork {
                        item: BackgroundItem::Process { id: "p".into() },
                        title: "serve".into(),
                        status: BackgroundStatus::Running,
                        exit_code: None,
                    }];
                    resumed
                })),
            ],
            vec!["unobservable", "background", "Idle"],
        ),
        (
            "a resync whose history ends the prompt's turn settles it",
            None,
            vec![
                Arm("t1"),
                Live(running("t1")),
                Live(user("m1")),
                Resynced(
                    From::Start,
                    Box::new(attach_response(
                        Replay::Reset,
                        1,
                        JobState::Completed,
                        Some("t1"),
                    )),
                ),
                Replayed(0, ended("t1", answered("a"))),
            ],
            vec!["EndTurn"],
        ),
        (
            "a resync of a stale session follows the turn it reports running",
            None,
            vec![
                Detached(DetachReason::Restarting),
                Resynced(
                    From::Cursor,
                    Box::new(attach_response(
                        Replay::Reset,
                        0,
                        JobState::Running,
                        Some("t2"),
                    )),
                ),
                Live(ended("t2", answered("a"))),
            ],
            vec!["unobservable", "EndTurn"],
        ),
        (
            "a prompt of this host's takes over, and only its own end is told",
            Some("t0"),
            vec![
                Arm("t1"),
                Live(ended("t0", TurnOutcome::Cancelled)),
                Live(running("t1")),
                Live(user("m1")),
                Live(ended("t1", answered("a"))),
            ],
            vec!["EndTurn"],
        ),
        (
            "one that begins after an idle attach",
            None,
            vec![
                Live(running("t1")),
                Live(user("m1")),
                Live(ended("t1", answered("a"))),
            ],
            vec!["Running", "EndTurn"],
        ),
    ];
    for (label, running_at_attach, steps, expected) in cases {
        let script = Script::default();
        let state = match running_at_attach {
            Some(_) => JobState::Running,
            None => JobState::Idle,
        };
        let mut pump = Pump::start(state, running_at_attach, script);
        let mut prompts = Vec::new();
        for step in steps {
            match step {
                Live(event) => pump.live(event),
                Arm(turn) => prompts.push(pump.arm(Some(turn))),
                Lagged(resumed) => {
                    pump.script.answers.lock().unwrap().push_back(Ok(*resumed));
                    pump.routed(Routed::Detached(DetachReason::Lagged));
                }
                Replayed(seq, event) => pump.event(seq, event),
                Detached(reason) => pump.routed(Routed::Detached(reason)),
                Resumed(resumed) => {
                    pump.script.answers.lock().unwrap().push_back(Ok(*resumed));
                    let (replayed, _) = oneshot::channel();
                    pump.inbound
                        .send(Inbound::Control(Control::Resume(replayed)))
                        .unwrap();
                }
                Resynced(from, resumed) => {
                    pump.script.answers.lock().unwrap().push_back(Ok(*resumed));
                    let from = match from {
                        From::Start => ReplayFrom::Start(pump.host.clone()),
                        From::Cursor => ReplayFrom::Cursor,
                    };
                    let (replayed, _) = oneshot::channel();
                    let (gate, gate_receiver) = oneshot::channel();
                    let _ = gate.send(());
                    let resync = Resync {
                        from,
                        setup: SessionSetup::default(),
                        replayed,
                        gate: gate_receiver,
                    };
                    pump.inbound
                        .send(Inbound::Control(Control::Resync(Box::new(resync))))
                        .unwrap();
                    // The pump attaches after what it read before the
                    // detach, as `Inbound::Drained` it sends itself says.
                    pump.flush().await;
                    pump.flush().await;
                }
            }
        }
        pump.flush().await;
        assert_eq!(*pump.host.turns.lock().unwrap(), expected, "{label}");
    }
}

// Covers: a session read in an editor stayed unread everywhere else. It is
// seen when the host is told how a turn ended: its own prompt's, and over ACP
// v2 also another client's; not when an ACP v1 host never hears that end, nor
// when the pump fell behind and the end is no longer replayed.
// Owner: ACP session pump
#[tokio::test]
async fn a_session_is_seen_once_the_host_hears_a_turn_end() {
    let end = || Routed::Event {
        seq: Seq(2),
        event: ended("t1", answered("a")),
        after_entry: None,
        origin: None,
        about: None,
        notification: None,
    };
    for (name, turns, prompted, last, seen) in [
        ("own prompt", Turns::Prompted, true, end(), 1),
        ("another's turn, v1", Turns::Prompted, false, end(), 0),
        ("another's turn, v2", Turns::Any, false, end(), 1),
        (
            "end not replayed",
            Turns::Any,
            true,
            Routed::Detached(DetachReason::Lagged),
            0,
        ),
    ] {
        let idle = || attach_response(Replay::Reset, 0, JobState::Idle, None);
        let script = Script::default();
        script.answers.lock().unwrap().push_back(Ok(idle()));
        let mut pump = Pump::told_of(turns, idle(), script);
        let _prompt = prompted.then(|| pump.arm(Some("t1")));
        pump.live(running("t1"));
        pump.routed(last);
        pump.flush().await;
        assert_eq!(pump.script.seen.load(Ordering::Relaxed), seen, "{name}");
    }
}

// Covers: an attachment that fell behind is resumed after the cursor at
// once; a tail's missed events act as live, and a reset's skipped replay
// settles the armed prompt by its turn's id: the turn's end ends it, the
// turn's user message accepts it, another turn's does neither, and a
// replay that no longer holds the turn's end fails it (C9).
// Owner: ACP session pump
#[tokio::test]
async fn lagged_attachments_resume_and_settle_the_prompt() {
    struct Case {
        label: &'static str,
        /// Live events before the lag, after arming.
        before: Vec<SessionEvent>,
        resumed: SessionAttachResponse,
        replay: Vec<(u64, SessionEvent)>,
        /// Live events after the replay.
        after: Vec<SessionEvent>,
        resumed_after: Option<Seq>,
        expected: Seen,
    }
    let unreplayed = AcpError::internal_error().data(
        "the prompt's turn ended while this client was behind, and the rho daemon no longer replays how",
    );
    let cases = [
        Case {
            label: "tail holds the turn's end",
            before: vec![running("t1"), user("m1")],
            resumed: attach_response(Replay::Tail, 1, JobState::Completed, Some("t1")),
            replay: vec![(3, ended("t1", answered("a")))],
            after: vec![],
            resumed_after: Some(Seq(2)),
            expected: Seen {
                outcome: Some(Ok(answered("a"))),
                accepted: Some("m1".into()),
                echoed: vec![],
            },
        },
        Case {
            label: "reset after the prompt's turn ended",
            before: vec![running("t1"), user("m1")],
            resumed: attach_response(Replay::Reset, 4, JobState::Completed, Some("t1")),
            replay: vec![
                (0, user("m0")),
                (0, user("m1")),
                (2, ended("t0", answered("old"))),
                (3, ended("t1", answered("a"))),
            ],
            after: vec![],
            resumed_after: Some(Seq(2)),
            expected: Seen {
                outcome: Some(Ok(answered("a"))),
                accepted: Some("m1".into()),
                echoed: vec![],
            },
        },
        Case {
            label: "reset while the prompt's turn runs",
            before: vec![],
            resumed: attach_response(Replay::Reset, 4, JobState::Running, Some("t1")),
            replay: vec![
                (0, user("m0")),
                (1, ended("t0", answered("old"))),
                (2, running("t1")),
                (3, user("m1")),
            ],
            after: vec![ended("t1", answered("a"))],
            resumed_after: None,
            expected: Seen {
                outcome: Some(Ok(answered("a"))),
                accepted: Some("m1".into()),
                echoed: vec![],
            },
        },
        Case {
            label: "reset once another turn began: the prompt's end is no longer replayed",
            before: vec![running("t1"), user("m1")],
            resumed: attach_response(Replay::Reset, 3, JobState::Running, Some("t2")),
            replay: vec![(0, user("m1")), (4, running("t2")), (5, user("m2"))],
            after: vec![ended("t2", answered("another client's"))],
            resumed_after: Some(Seq(2)),
            expected: Seen {
                outcome: Some(Err(unreplayed)),
                accepted: Some("m1".into()),
                echoed: vec![],
            },
        },
    ];
    for case in cases {
        let script = Script::default();
        script.answers.lock().unwrap().push_back(Ok(case.resumed));
        let mut pump = Pump::start(JobState::Idle, None, script);
        let mut prompt = pump.arm(Some("t1"));
        for event in case.before {
            pump.live(event);
        }
        pump.routed(Routed::Detached(DetachReason::Lagged));
        for (seq, event) in case.replay {
            pump.event(seq, event);
        }
        pump.seq = 10;
        for event in case.after {
            pump.live(event);
        }
        pump.flush().await;
        let seen = Seen {
            outcome: prompt.outcome(),
            accepted: prompt.accepted(),
            echoed: pump.host.echoed(),
        };
        assert_eq!(seen, case.expected, "{}", case.label);
        assert_eq!(
            *pump.script.after.lock().unwrap(),
            vec![case.resumed_after],
            "{}",
            case.label
        );
    }
}

// Covers: an attachment that ends fails the armed prompt, marks the
// session stale (attach again) or deleted, releases whoever waits for the
// running job to finish (a delete, C4), drops the ended attachment's later
// events, and refuses prompts armed after it.
// Owner: ACP session pump
#[tokio::test]
async fn ended_attachments_fail_the_prompt_and_release_job_waits() {
    let resume_failed = AcpError::internal_error().data("attach refused");
    let cases = [
        (
            "connection lost",
            Routed::Lost,
            None,
            daemon::lost(),
            Attachment::Stale,
        ),
        (
            "daemon stopping",
            Routed::Detached(DetachReason::DaemonStopping),
            None,
            AcpError::internal_error().data("rho daemon is stopping"),
            Attachment::Stale,
        ),
        (
            "daemon restarting",
            Routed::Detached(DetachReason::Restarting),
            None,
            AcpError::internal_error().data("rho daemon restarted"),
            Attachment::Stale,
        ),
        (
            "deleted",
            Routed::Detached(DetachReason::Deleted),
            None,
            crate::app::acp::resource_not_found(Some(SESSION.to_owned())),
            Attachment::Deleted,
        ),
        (
            "lagged and the reattach failed",
            Routed::Detached(DetachReason::Lagged),
            Some(Err(resume_failed.clone())),
            resume_failed,
            Attachment::Stale,
        ),
    ];
    for (label, ending, answer, error, attachment) in cases {
        let script = Script::default();
        script.answers.lock().unwrap().extend(answer);
        let mut pump = Pump::start(JobState::Running, Some("t1"), script);
        let mut prompt = pump.arm(Some("t1"));
        // The pump marks the session attached before it reads anything.
        pump.flush().await;
        assert!(pump.attachment().busy(), "{label}");
        pump.routed(ending);
        pump.live(user("m9"));
        let mut late = pump.arm(Some("t2"));
        pump.flush().await;
        assert_eq!(
            (
                prompt.outcome(),
                late.outcome(),
                // What a delete waiting for the job reads: no longer busy.
                pump.attachment(),
                pump.host.echoed(),
            ),
            (
                Some(Err(error)),
                Some(Err(daemon::lost())),
                attachment,
                vec![],
            ),
            "{label}"
        );
    }
}

// Covers: a host hears background work change with the foreground it was
// told, never `running` for a turn it does not follow, so the repeated
// state cannot leave it showing a turn that ended, and no state at all
// while its prompt waits to be acknowledged, as an `idle` then would end
// that prompt; its prompt's end comes before any later change; and a
// reattach reports what changed while it was behind.
// Owner: ACP session pump
#[tokio::test]
async fn background_changes_repeat_the_state_the_host_was_told() {
    let work = |status| {
        vec![BackgroundWork {
            item: BackgroundItem::Process { id: "p".into() },
            title: "serve".into(),
            status,
            exit_code: None,
        }]
    };
    let background = |status| SessionEvent::Background { work: work(status) };
    let behind = {
        let mut resumed = attach_response(Replay::Tail, 0, JobState::Idle, Some("t1"));
        resumed.background = work(BackgroundStatus::Completed);
        resumed
    };

    let mut pump = Pump::start(JobState::Idle, None, Script::default());
    pump.live(background(BackgroundStatus::Running));
    let _prompt = pump.arm(Some("t1"));
    pump.live(running("t1"));
    pump.live(background(BackgroundStatus::Cancelled));
    pump.live(user("m1"));
    pump.live(background(BackgroundStatus::Running));
    pump.live(ended("t1", answered("a")));
    pump.script.answers.lock().unwrap().push_back(Ok(behind));
    pump.routed(Routed::Detached(DetachReason::Lagged));
    pump.flush().await;

    assert_eq!(
        *pump.host.background.lock().unwrap(),
        [
            (Some(Foreground::Idle), work(BackgroundStatus::Running)),
            // The prompt's message has not shown: its acknowledgement's
            // `running` carries the list, and an `idle` first would end
            // the host's pending prompt.
            (None, work(BackgroundStatus::Cancelled)),
            (Some(Foreground::Running), work(BackgroundStatus::Running)),
            (Some(Foreground::Idle), work(BackgroundStatus::Completed)),
        ]
    );
    assert_eq!(
        *pump.host.turns.lock().unwrap(),
        [
            "background",
            "background",
            "background",
            "EndTurn",
            "background"
        ]
    );
}
