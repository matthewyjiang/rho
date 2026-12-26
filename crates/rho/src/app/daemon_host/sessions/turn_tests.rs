use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;
use tokio::sync::{mpsc, watch};

use super::{
    AtTurnEnd, DaemonView, PromptStart, StartedTurn, TurnLimit, TurnTask, UNEXPECTED_STOP,
};
use crate::app::daemon_host::sessions::{
    prompt_keys::PromptMessage,
    queued::Queued,
    test_events::{
        approval, approval_withdrawn, plan, plan_withdrawn, question, question_withdrawn,
    },
};
use crate::app::daemon_host::settings::ConfigStore;
use crate::app::prompt_content::Prompt;
use crate::{
    app::{
        daemon_host::{
            jobs::{
                JobId, JobRecord, JobRegistry, JobState, JobStore, PersonWaits, Pushes, StoreGate,
                TurnEnd, TurnRecord, Word,
            },
            sessions::{open::OpenedSession, t3_wake::WakeDir, LoadedSession},
        },
        mesh::addressed::Addressed,
        pull_requests::{PullRequests, ScriptedForge},
        session_runtime::{
            host_woken_runtime_on, reporting_runtime_on, unattended_runtime_on, HangUntilCancel,
            InsertedMessage, QuestionSupport, SessionEvent, TurnKeys,
        },
        starter_report::ReportKind,
    },
    config::Config,
    session_environment::SessionEnvironment,
    tools::ui::{Found, SurfaceRequest},
};

/// A prompt of `text` alone.
fn text_prompt(text: &str) -> Prompt {
    Prompt::parse(&[rho_protocol::ContentBlock::Text { text: text.into() }]).unwrap()
}

/// Bounds each wait on an explicit signal; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(5);

fn inserted() -> SessionEvent {
    SessionEvent::MessageInserted(InsertedMessage::Unreplayed)
}

/// A job in `jobs` whose turn has started.
fn started_job(jobs: &JobRegistry) -> JobId {
    let record = JobRecord::new_session(
        JobId::generate(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    );
    let job = record.id.clone();
    jobs.register(record).unwrap();
    jobs.start_turn(
        &job,
        TurnRecord::starting(/*key*/ None),
        crate::caller_context::CallerContext::ROOT,
    )
    .unwrap();
    job
}

/// The id of the turn `job` has under way.
fn turn_of(jobs: &JobRegistry, job: &JobId) -> rho_protocol::TurnId {
    jobs.get(job).unwrap().turn.unwrap().id
}

/// A view of `session`'s turn under way, and where it tells how the turn
/// began.
fn view_of(
    session: Arc<LoadedSession>,
    stopping: rho_sdk::CancellationToken,
) -> (DaemonView, watch::Receiver<PromptStart>) {
    let (started, start) = watch::channel(PromptStart::Pending);
    let turn = turn_of(&session.jobs, &session.job);
    let message = PromptMessage::default();
    (
        DaemonView::new(session, turn, started, message, stopping),
        start,
    )
}

/// What a turn's end reads pull requests through, over `home`'s state and no
/// forge.
fn test_pull_requests(home: &Path) -> AtTurnEnd {
    AtTurnEnd {
        service: PullRequests::open(&home.join("daemon"), ScriptedForge::new()),
        folder_repos: Default::default(),
    }
}

/// The turn `session` has under way, as a prompt starts it, which `cancel`
/// cancels, and where it tells how it began.
fn started_turn(
    session: &LoadedSession,
    cancel: rho_sdk::CancellationToken,
) -> (StartedTurn, watch::Receiver<PromptStart>) {
    let (start, started) = watch::channel(PromptStart::Pending);
    let turn = StartedTurn {
        id: turn_of(&session.jobs, &session.job),
        cancel,
        runtime: Queued::join(&session.engine),
        budget: None,
        start,
        message: PromptMessage::default(),
        user_key: None,
        limit: None,
    };
    (turn, started)
}

/// How a turn began, if it has said.
fn told(start: &watch::Receiver<PromptStart>) -> Option<PromptStart> {
    Some(start.borrow().clone()).filter(|start| *start != PromptStart::Pending)
}

/// How a turn began, once it says, or `None` for one that ended without
/// saying.
async fn began(mut start: watch::Receiver<PromptStart>) -> Option<PromptStart> {
    let told = tokio::time::timeout(
        TEST_BUDGET,
        start.wait_for(|start| *start != PromptStart::Pending),
    )
    .await
    .expect("the turn answers its prompt");
    told.ok().map(|start| start.clone())
}

/// The host a test session runs under.
#[derive(Clone, Copy, Debug)]
enum Host {
    /// Nobody watches it.
    Unattended,
    /// It runs the session's children and wakes the idle session, as T3
    /// Code does, so `/rho-wake` prompts wait for its signal.
    Waking,
    /// The daemon wakes it, and it reports to the session that started it.
    Reporting,
}

/// Session `job`, loaded in `root` with a provider that never answers, so
/// nothing but the test drives its turns.
async fn loaded_session(root: &Path, jobs: &Arc<JobRegistry>, job: JobId) -> Arc<LoadedSession> {
    loaded_session_under(Host::Unattended, root, jobs, job).await
}

/// [`loaded_session`] under `host`.
async fn loaded_session_under(
    host: Host,
    root: &Path,
    jobs: &Arc<JobRegistry>,
    job: JobId,
) -> Arc<LoadedSession> {
    let config = Config::with_test_model();
    let provider: Arc<dyn rho_sdk::provider::ModelProvider> = Arc::new(HangUntilCancel);
    let sdk = rho_sdk::Rho::builder()
        .provider_shared(Arc::clone(&provider))
        .build()
        .unwrap();
    let runtime = match host {
        Host::Unattended => {
            unattended_runtime_on(root, &config, QuestionSupport::Unavailable, sdk, provider).await
        }
        Host::Waking => host_woken_runtime_on(root, &config, sdk, provider).await,
        Host::Reporting => reporting_runtime_on(root, &config, sdk, provider).await,
    };
    Arc::new(LoadedSession::new(
        &jobs.get(&job).unwrap(),
        Arc::clone(jobs),
        OpenedSession {
            freshness: super::super::Freshness::New,
            local_starter: None,
            engine: super::super::engine::Engine::Rho(Box::new(runtime)),
            config,
            global: Arc::new(Config::with_test_model()),
            environment: SessionEnvironment::default(),
            setup: rho_protocol::SessionSetup::default(),
            owner: None,
            held_context: Default::default(),
            browser: None,
            model_slot: Arc::default(),
        },
        /*auths*/ &[],
        &WakeDir::in_home(root),
        &Arc::new(ConfigStore::new(
            root,
            crate::app::agent_concurrency::AgentConcurrency::from_config(Some(
                crate::config::DEFAULT_AGENT_CONCURRENCY,
            )),
        )),
    ))
}

/// Shows `events` to `view` as one model turn.
async fn show(view: &mut DaemonView, events: Vec<SessionEvent>) {
    let (event_sender, event_receiver) = mpsc::unbounded_channel();
    for event in events {
        event_sender.send(event).unwrap();
    }
    drop(event_sender);
    let (control, _control_receiver) = mpsc::unbounded_channel();
    view.show(event_receiver, control, super::cost::TurnCost::unpriced())
        .await;
}

/// A turn that shows `events`, and the job's `state` and the prompt
/// request's `start` after them.
struct WaitingCase {
    name: &'static str,
    events: Vec<SessionEvent>,
    state: JobState,
    start: Option<PromptStart>,
}

/// A turn that shows `events`, then lets go of its view as `release` says;
/// the prompt request then got `start`.
struct EndCase {
    name: &'static str,
    events: Vec<SessionEvent>,
    release: Release,
    start: Option<PromptStart>,
}

// Covers: a turn that comes to accept its prompt once the daemon stops, as
// after a wait to prepare a handoff, accepts nothing, since the prompt is
// refused by then; one that accepted it before still has it to save.
// Owner: daemon session turn view.
#[tokio::test]
async fn a_stop_refuses_only_a_prompt_not_accepted_yet() {
    let root = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    for accepted_before in [false, true] {
        let session = loaded_session(root.path(), &jobs, started_job(&jobs)).await;
        let stopping = rho_sdk::CancellationToken::new();
        let (mut view, start) = view_of(session, stopping.clone());
        if accepted_before {
            assert!(view.accept());
        }
        stopping.cancel();

        assert_eq!(
            (view.accept(), view.owes_prompt(), told(&start)),
            (
                accepted_before,
                accepted_before,
                accepted_before.then_some(PromptStart::Began)
            ),
        );
    }
}

// Covers: a session's job is waiting_for_input exactly while some approval,
// plan approval, or question of its turn is open, whichever kind and in
// whatever order they open and close, and running otherwise; and the prompt
// request is answered once the turn saved its message, not before.
// Owner: daemon session turn view.
#[tokio::test]
async fn the_job_waits_for_input_while_any_request_is_open() {
    let began = || Some(PromptStart::Began);
    let cases = vec![
        WaitingCase {
            name: "no request",
            events: vec![
                inserted(),
                SessionEvent::RunStarted {
                    keys: TurnKeys::for_tests("turn"),
                },
            ],
            state: JobState::Running,
            start: began(),
        },
        WaitingCase {
            name: "an open approval",
            events: vec![inserted(), approval(0)],
            state: JobState::WaitingForInput,
            start: began(),
        },
        WaitingCase {
            name: "an approval withdrawn",
            events: vec![inserted(), approval(0), approval_withdrawn(0)],
            state: JobState::Running,
            start: began(),
        },
        WaitingCase {
            name: "one of two approvals withdrawn",
            events: vec![inserted(), approval(0), approval(1), approval_withdrawn(1)],
            state: JobState::WaitingForInput,
            start: began(),
        },
        WaitingCase {
            name: "a plan open after the question closed",
            events: vec![inserted(), question("q"), plan(0), question_withdrawn("q")],
            state: JobState::WaitingForInput,
            start: began(),
        },
        WaitingCase {
            name: "every kind opened and withdrawn",
            events: vec![
                inserted(),
                approval(0),
                plan(0),
                question("q"),
                plan_withdrawn(0),
                approval_withdrawn(0),
                question_withdrawn("q"),
            ],
            state: JobState::Running,
            start: began(),
        },
        WaitingCase {
            name: "a withdrawal of a request never opened",
            events: vec![inserted(), approval_withdrawn(3), question_withdrawn("x")],
            state: JobState::Running,
            start: began(),
        },
        WaitingCase {
            name: "events before the message is saved",
            events: vec![SessionEvent::Notice {
                text: "reopened".into(),
            }],
            state: JobState::Running,
            start: None,
        },
    ];
    let root = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    for case in cases {
        let job = started_job(&jobs);
        let session = loaded_session(root.path(), &jobs, job.clone()).await;
        let (mut view, start) = view_of(session, rho_sdk::CancellationToken::new());

        show(&mut view, case.events).await;

        assert_eq!(
            (jobs.get(&job).map(|record| record.state), told(&start)),
            (Some(case.state), case.start),
            "{}",
            case.name
        );
    }
}

/// How a test lets go of a view.
enum Release {
    /// The turn task records the turn's end: what clients are told, and
    /// what the job records.
    End((Option<rho_protocol::TurnOutcome>, TurnEnd)),
    /// The view drops without an end, as when the turn task panics.
    Drop,
}

impl Release {
    /// The end the job records once the view is let go.
    fn recorded_end(&self) -> TurnEnd {
        match self {
            Self::End((_, end)) => end.clone(),
            Self::Drop => TurnEnd::Failed(UNEXPECTED_STOP.into()),
        }
    }
}

// Covers: the job records how the turn ended, and the prompt request learns
// how the turn began: saved once the message is, else how the turn ended
// before it (a completed turn saved its prompt); a turn interrupted before
// saving leaves the request to the daemon's stop; a view dropped without an
// end, as by a panicking turn task, records the turn failed and tells a
// request still waiting so.
// Owner: daemon session turn view.
#[tokio::test]
async fn the_turn_end_is_recorded_once_and_reaches_a_waiting_prompt() {
    let completed = || {
        let answer = rho_protocol::TurnOutcome::Answered {
            text: "done".into(),
            stop: rho_protocol::AnswerStop::EndTurn,
        };
        (Some(answer), TurnEnd::Completed)
    };
    let failed = || {
        let (outcome, end) = super::failed(rho_protocol::TurnError {
            kind: rho_protocol::TurnErrorKind::Provider,
            message: "provider refused the request".into(),
        });
        (Some(outcome), end)
    };
    let cases = vec![
        EndCase {
            name: "completed after saving",
            events: vec![inserted()],
            release: Release::End(completed()),
            start: Some(PromptStart::Began),
        },
        EndCase {
            name: "failed after saving",
            events: vec![inserted()],
            release: Release::End(failed()),
            start: Some(PromptStart::Began),
        },
        EndCase {
            name: "completed without a saved message",
            events: vec![],
            release: Release::End(completed()),
            start: Some(PromptStart::Began),
        },
        EndCase {
            name: "cancelled before saving",
            events: vec![],
            release: Release::End((
                Some(rho_protocol::TurnOutcome::Cancelled),
                TurnEnd::Cancelled,
            )),
            start: Some(PromptStart::Ended(rho_protocol::TurnOutcome::Cancelled)),
        },
        EndCase {
            name: "interrupted before saving",
            events: vec![],
            release: Release::End((None, TurnEnd::Interrupted)),
            start: None,
        },
        EndCase {
            name: "failed before saving",
            events: vec![],
            release: Release::End(failed()),
            start: failed().0.map(PromptStart::Ended),
        },
        EndCase {
            name: "dropped while waiting for input",
            events: vec![inserted(), approval(0)],
            release: Release::Drop,
            start: Some(PromptStart::Began),
        },
        EndCase {
            name: "dropped before saving",
            events: vec![],
            release: Release::Drop,
            start: Some(PromptStart::Ended(rho_protocol::TurnOutcome::Failed {
                error: rho_protocol::TurnError {
                    kind: rho_protocol::TurnErrorKind::Other,
                    message: UNEXPECTED_STOP.into(),
                },
            })),
        },
    ];
    let root = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    for case in cases {
        let job = started_job(&jobs);
        let session = loaded_session(root.path(), &jobs, job.clone()).await;
        let (mut view, start) = view_of(session, rho_sdk::CancellationToken::new());
        show(&mut view, case.events).await;
        let expected_end = case.release.recorded_end();

        match case.release {
            Release::End((outcome, end)) => view.end(outcome, end).await,
            Release::Drop => drop(view),
        }

        assert_eq!(
            (jobs.get(&job).map(|record| record.state), told(&start)),
            (Some(JobState::Ended(expected_end)), case.start),
            "{}",
            case.name
        );
    }
}

// Covers: a turn does nothing, not even end for a stop, until its start is
// on disk, so a daemon killed meanwhile left no work it does not know of.
// Owner: daemon session turn task.
#[tokio::test]
async fn a_turn_runs_once_its_start_is_on_disk() {
    let root = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let (gate, store) = StoreGate::before(JobStore::open(home.path()).unwrap());
    let jobs = Arc::new(JobRegistry::open(store));
    let record =
        JobRecord::new_session(JobId::generate(), "/work".into(), rho_sdk::SessionId::new());
    let job = record.id.clone();
    jobs.register(record).unwrap();
    let hanging = gate.hang(None);
    let start = TurnRecord::starting(/*key*/ None);
    let grant = crate::caller_context::CallerContext::ROOT;
    jobs.start_turn(&job, start, grant).unwrap();
    let session = loaded_session(root.path(), &jobs, job.clone()).await;
    let stopping = rho_sdk::CancellationToken::new();
    stopping.cancel();
    let (turn, _start) = started_turn(&session, rho_sdk::CancellationToken::new());
    let task = TurnTask {
        session,
        turn,
        stopping,
        pull_requests: test_pull_requests(home.path()),
    };
    let state = || jobs.get(&job).unwrap().state;

    let run = task.run(super::TurnInput::Prompt {
        admitted: super::PersistentReasoningTurn::start(),
        input: text_prompt("hello"),
        author: rho_protocol::PromptAuthor::Person,
        sender: super::marks::Sender::Person,
        written_by: None,
        asker: crate::app::bot::Asker::Other,
        user_key: None,
    });
    tokio::pin!(run);
    let while_stuck = (futures_util::poll!(run.as_mut()).is_pending(), state());
    drop(hanging);
    tokio::time::timeout(TEST_BUDGET, run)
        .await
        .expect("the disk works again");

    assert_eq!(
        (while_stuck, state()),
        (
            (true, JobState::Running),
            JobState::Ended(TurnEnd::Interrupted)
        )
    );
}

// Covers: clients hear a turn end, and the job moves on, only once a later
// daemon would find that end on disk.
// Owner: daemon session turn task.
#[tokio::test]
async fn a_turns_end_is_told_once_it_is_on_disk() {
    let root = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let (gate, store) = StoreGate::before(JobStore::open(home.path()).unwrap());
    let jobs = Arc::new(JobRegistry::open(store));
    let job = started_job(&jobs);
    let session = loaded_session(root.path(), &jobs, job.clone()).await;
    let (view, _start) = view_of(Arc::clone(&session), rho_sdk::CancellationToken::new());
    let seen = || {
        let ends = session
            .feed
            .buffered_for_tests()
            .into_iter()
            .filter(|event| matches!(event, rho_protocol::SessionEvent::TurnEnded { .. }))
            .count();
        (ends, jobs.get(&job).unwrap().state)
    };

    let hanging = gate.hang(None);
    let outcome = Some(rho_protocol::TurnOutcome::Cancelled);
    let ending = view.end(outcome, TurnEnd::Cancelled);
    tokio::pin!(ending);
    let while_stuck = (futures_util::poll!(ending.as_mut()).is_pending(), seen());
    drop(hanging);
    tokio::time::timeout(TEST_BUDGET, ending)
        .await
        .expect("the disk works again");

    assert_eq!(
        (while_stuck, seen()),
        (
            (true, (0, JobState::Running)),
            (1, JobState::Ended(TurnEnd::Cancelled))
        )
    );
}

/// Shows a question on a surface of `session` and answers it there, in an
/// action the turn takes.
fn answer_on_surface(session: &LoadedSession) {
    let surfaces = session.background.surfaces().unwrap();
    let (jobs, job) = (Arc::clone(&session.jobs), session.job.clone());
    surfaces.follow(move |waiting, found| {
        let _ = jobs.set_waiting(&job, waiting, found, Pushes::Off);
    });
    let request = SurfaceRequest {
        express: r#"root = Collapsible("Which store?", ok, waits=true)
ok = Button(Text("File"), action=Event("file"))"#
            .into(),
        surface: Some("board".into()),
    };
    surfaces.show("call-1", &request).unwrap();
    surfaces.tell_waiting(Found::New);
    let action = serde_json::json!({"version": "1.0", "action": {
        "name": "file",
        "surfaceId": "board",
        "sourceComponentId": "ok",
        "timestamp": "2026-01-01T00:00:00Z",
        "context": {},
    }});
    surfaces.act("board", &action, /*data_model*/ None).unwrap();
    surfaces.take_actions();
}

/// How a turn of a session that reports to its starter goes before it ends.
#[derive(Clone, Copy, Debug)]
enum Went {
    /// Its answer is the report.
    Reports,
    /// It wrote a report, and went on.
    Reported,
    Silent,
    /// Its question is open still.
    Asks,
    /// It leaves a question on a surface that the person answered there.
    LeavesAnswered,
    NeverBegan,
}

// Covers: a daemon killed once a turn's end is on disk, before the turn
// recorded it, finds all that the turn records: the reports it made, which
// their starter is told as it loads, what it owes its starter and the session
// that prompted it, its outcome, who waits on it and what waits on its
// surfaces. Kills: a first write of
// the end alone, which loses a child's report for good, and a question
// withdrawn only after it, which writes the turn as running again.
// Owner: daemon session turn task.
#[tokio::test]
async fn an_end_written_first_holds_all_the_turn_records() {
    let answered = || {
        let outcome = rho_protocol::TurnOutcome::Answered {
            text: "all done".into(),
            stop: rho_protocol::AnswerStop::EndTurn,
        };
        (outcome, TurnEnd::Completed)
    };
    let cancelled = || (rho_protocol::TurnOutcome::Cancelled, TurnEnd::Cancelled);
    // How the turn went and ended, and how many reports the job keeps.
    let cases = [
        (Went::Reports, answered(), 1),
        (Went::Reported, cancelled(), 1),
        (Went::Silent, answered(), 0),
        (Went::Silent, cancelled(), 0),
        (Went::Asks, cancelled(), 0),
        (Went::LeavesAnswered, answered(), 0),
        (Went::NeverBegan, cancelled(), 0),
    ];
    for (went, (outcome, end), reports) in cases {
        let root = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let (gate, gated) = StoreGate::before(store.clone());
        let jobs = Arc::new(JobRegistry::open(gated));
        let job = started_job(&jobs);
        let session = loaded_session_under(Host::Reporting, root.path(), &jobs, job.clone()).await;
        let starter = session.peer_wake.reports_to().unwrap().clone();
        let turn = turn_of(&jobs, &job);
        let prompter = Addressed::Here(rho_sdk::SessionId::new());
        jobs.owe_word(&job, &starter);
        jobs.owe_starter(&job, &turn, &starter);
        jobs.owe_prompter(&job, &turn, &prompter);
        jobs.person_joined(&job, PersonWaits::NextTurn);
        let report = {
            let engine = session.engine.lock().await;
            let runtime = engine.as_ref().unwrap().as_rho().unwrap();
            runtime.starter_report().unwrap().clone()
        };
        let (mut view, _start) = view_of(Arc::clone(&session), rho_sdk::CancellationToken::new());
        if !matches!(went, Went::NeverBegan) {
            view.began();
        }
        match went {
            Went::Reports => report.mark(ReportKind::Done),
            Went::Reported => {
                report.mark(ReportKind::Blocked);
                report.replied("stuck");
            }
            Went::Asks => show(&mut view, vec![question("color")]).await,
            Went::LeavesAnswered => answer_on_surface(&session),
            Went::Silent | Went::NeverBegan => {}
        }
        jobs.flush().await;
        // As a later daemon finds it, but for what tells two writes apart.
        let on_disk = || {
            let mut record = store.load().unwrap().remove(0);
            record.updated_at = 0;
            // A session that settles stops owing word in a change after its
            // turn's end, which a later daemon makes as the starter loads.
            if let Some(owed) = &mut record.word {
                if let Word::Stopped {
                    answer: Some(answer),
                } = &owed.word
                {
                    owed.word = Word::Unreported {
                        answer: answer.clone(),
                    };
                }
            }
            let mut record = serde_json::to_value(record).unwrap();
            // Each write reads the clock.
            let ended_at = &mut record["seen"]["turn_ended_at_ms"];
            *ended_at = ended_at.is_number().into();
            let kept = record.get("reports").and_then(|kept| kept.as_array());
            let kept = kept.map_or(0, |kept| kept.len());
            (kept, record)
        };

        let hanging = gate.hang(None);
        let ending = view.end(Some(outcome), end);
        tokio::pin!(ending);
        let first = futures_util::poll!(ending.as_mut()).is_pending();
        drop(hanging);
        // Not polled meanwhile, so the turn has not recorded its end.
        jobs.saved(&job).await;
        let ahead = on_disk();
        let running = jobs.get(&job).unwrap().state;
        tokio::time::timeout(TEST_BUDGET, ending)
            .await
            .expect("the disk works again");
        jobs.flush().await;
        let recorded = on_disk();

        assert_eq!((first, running), (true, JobState::Running), "{went:?}");
        assert_eq!(ahead.0, reports, "{went:?}");
        assert_eq!(ahead, recorded, "{went:?}");
    }
}

// Covers: a cancel sent before the turn begins its prompt ends the turn
// cancelled before it saves the prompt or calls the model (whose provider
// would wait for a cancel), so the prompt request learns it was cancelled
// and the session holds no message.
// Owner: daemon session turn task.
#[tokio::test]
async fn a_cancel_before_the_prompt_begins_saves_nothing() {
    let root = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let job = started_job(&jobs);
    let session = loaded_session(root.path(), &jobs, job.clone()).await;
    let cancel = rho_sdk::CancellationToken::new();
    cancel.cancel();

    let (turn, start) = started_turn(&session, cancel);
    TurnTask {
        session: Arc::clone(&session),
        turn,
        stopping: rho_sdk::CancellationToken::new(),
        pull_requests: test_pull_requests(home.path()),
    }
    .spawn(
        text_prompt("hello"),
        rho_protocol::PromptAuthor::Person,
        super::marks::Sender::Person,
        /*written_by*/ None,
        crate::app::bot::Asker::Other,
    );
    let start = began(start).await;
    // Released once the turn recorded its end.
    let messages = session
        .engine
        .lock()
        .await
        .as_ref()
        .map(|engine| engine.as_rho().unwrap().history_for_tests().len());

    assert_eq!(
        (start, jobs.get(&job).map(|record| record.state), messages),
        (
            Some(PromptStart::Ended(rho_protocol::TurnOutcome::Cancelled)),
            Some(JobState::Ended(TurnEnd::Cancelled)),
            Some(0)
        )
    );
}

// Covers: removing a trigger while its delivery waits leaves a job to
// complete, but nothing to send to the model (which would hang here).
// Owner: daemon session turn task.
#[tokio::test]
async fn an_empty_delivery_completes_without_calling_the_model() {
    let root = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let job = started_job(&jobs);
    let session = loaded_session_under(Host::Waking, root.path(), &jobs, job.clone()).await;
    let (turn, _start) = started_turn(&session, rho_sdk::CancellationToken::new());
    let task = TurnTask {
        session,
        turn,
        stopping: rho_sdk::CancellationToken::new(),
        pull_requests: test_pull_requests(home.path()),
    };
    let delivery = super::TurnInput::Daemon(super::DaemonTurn::delivery());
    tokio::time::timeout(TEST_BUDGET, task.run(delivery))
        .await
        .expect("nothing to deliver");
    assert_eq!(
        jobs.get(&job).unwrap().state,
        JobState::Ended(TurnEnd::Completed)
    );
}

// Covers: a prompt the client sends on the person's behalf runs only as a
// workflow start; any other, a model prompt or a host-woken session's
// `/rho-wake` wait, ends the turn as a configuration failure before it
// saves or shows anything, so it never runs as the person's message.
// Owner: daemon session turn task.
#[tokio::test]
async fn a_client_prompt_that_starts_no_workflow_saves_nothing() {
    let cases = [
        (Host::Unattended, "hello".to_owned()),
        (
            Host::Waking,
            "/rho-wake 123e4567-e89b-12d3-a456-426614174000".to_owned(),
        ),
    ];

    for (host, prompt) in cases {
        let root = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
        let job = started_job(&jobs);
        let session = loaded_session_under(host, root.path(), &jobs, job.clone()).await;

        let (turn, start) = started_turn(&session, rho_sdk::CancellationToken::new());
        TurnTask {
            session: Arc::clone(&session),
            turn,
            stopping: rho_sdk::CancellationToken::new(),
            pull_requests: test_pull_requests(home.path()),
        }
        .spawn(
            text_prompt(&prompt),
            rho_protocol::PromptAuthor::Client,
            super::marks::Sender::Person,
            /*written_by*/ None,
            crate::app::bot::Asker::Other,
        );
        let start = began(start).await;
        // Released once the turn recorded its end.
        let messages = session
            .engine
            .lock()
            .await
            .as_ref()
            .map(|engine| engine.as_rho().unwrap().history_for_tests().len());
        let kind = match start {
            Some(PromptStart::Ended(rho_protocol::TurnOutcome::Failed { error })) => {
                Some(error.kind)
            }
            _ => None,
        };

        assert_eq!(
            (kind, messages),
            (Some(rho_protocol::TurnErrorKind::Configuration), Some(0)),
            "{host:?} {prompt}"
        );
    }
}

/// A turn with a time limit of `timeout_ms`, whose session is busy until
/// the limit passed when `busy`, with a client's cancel sent before that when
/// `cancelled_first`. A turn whose session is free reaches its limit after
/// it saved its prompt, by the test moving the clock there.
struct LimitCase {
    name: &'static str,
    timeout_ms: u64,
    busy: bool,
    cancelled_first: bool,
    start: PromptStart,
    end: TurnEnd,
    saved: usize,
}

// Covers: the daemon cancels a turn still running at its time limit, and
// the turn ends timed out with the limit: one whose limit passed while it
// waited for the session, which the limit counts, saves nothing and answers
// the prompt with how it ended; one that saved first runs, its model call
// hanging, until the limit cancels it. A client's cancel that came before
// the limit stays a cancel, though the turn had not ended by then.
// Owner: daemon session turn task.
#[tokio::test]
async fn the_daemon_times_a_turn_out_at_its_limit() {
    let ended = |end: &TurnEnd| {
        PromptStart::Ended(match *end {
            TurnEnd::TimedOut { timeout_ms } => rho_protocol::TurnOutcome::TimedOut { timeout_ms },
            _ => rho_protocol::TurnOutcome::Cancelled,
        })
    };
    let cases = [
        LimitCase {
            name: "limit passed waiting for the session",
            timeout_ms: 1,
            busy: true,
            cancelled_first: false,
            start: ended(&TurnEnd::TimedOut { timeout_ms: 1 }),
            end: TurnEnd::TimedOut { timeout_ms: 1 },
            saved: 0,
        },
        LimitCase {
            name: "limit passed mid-turn",
            // Never reached in real time: the test moves the clock there.
            timeout_ms: 3_600_000,
            busy: false,
            cancelled_first: false,
            start: PromptStart::Began,
            end: TurnEnd::TimedOut {
                timeout_ms: 3_600_000,
            },
            saved: 1,
        },
        LimitCase {
            name: "cancelled before the limit passed",
            timeout_ms: 1,
            busy: true,
            cancelled_first: true,
            start: ended(&TurnEnd::Cancelled),
            end: TurnEnd::Cancelled,
            saved: 0,
        },
    ];
    let root = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    for case in cases {
        let job = started_job(&jobs);
        let session = loaded_session(root.path(), &jobs, job.clone()).await;
        let runtime = case.busy.then(|| session.engine.try_lock().unwrap());
        if case.busy {
            // The limit starts on a stopped clock, so only the test moves it
            // past the limit, after any cancel below.
            tokio::time::pause();
        }

        // The session's own cancel, as a prompt passes it, which the
        // limit's cancel trips.
        let cancel = session.turn().cancel.clone();
        let (turn, start) = started_turn(&session, cancel);
        let turn = StartedTurn {
            limit: Some(TurnLimit::starting_now(case.timeout_ms)),
            ..turn
        };
        TurnTask {
            session: Arc::clone(&session),
            turn,
            stopping: rho_sdk::CancellationToken::new(),
            pull_requests: test_pull_requests(home.path()),
        }
        .spawn(
            text_prompt("hello"),
            rho_protocol::PromptAuthor::Person,
            super::marks::Sender::Person,
            /*written_by*/ None,
            crate::app::bot::Asker::Other,
        );
        if case.cancelled_first {
            session.cancel_turn();
        }
        if let Some(runtime) = runtime {
            // Moves the clock past the limit, not the turn, which waits for this.
            tokio::time::advance(Duration::from_millis(case.timeout_ms + 1)).await;
            drop(runtime);
            tokio::time::resume();
        }
        let start = began(start).await;
        if !case.busy {
            // The prompt is saved and the model call hangs: move the clock
            // to the limit rather than wait for it, then let it run again for
            // the budget below.
            tokio::time::pause();
            tokio::time::advance(Duration::from_millis(case.timeout_ms)).await;
            tokio::time::resume();
        }
        // Released once the turn recorded its end.
        let messages = tokio::time::timeout(
            super::super::test_sessions::TEST_BUDGET,
            session.engine.lock(),
        )
        .await
        .expect("the limit ends the turn within test_sessions::TEST_BUDGET (10 s)")
        .as_ref()
        .map(|engine| engine.as_rho().unwrap().history_for_tests().len());

        assert_eq!(
            (start, jobs.get(&job).map(|record| record.state), messages),
            (
                Some(case.start),
                Some(JobState::Ended(case.end)),
                Some(case.saved)
            ),
            "{}",
            case.name
        );
    }
}
