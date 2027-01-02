use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, methods::SessionSteerQueried, ContentBlock as WireBlock, PromptAuthor,
    SessionPromptParams, SessionSteerParams, SessionSteerQuery,
};
use rho_sdk::{
    model::{ContentBlock, ModelIdentity, ModelRequest, ModelResponse},
    provider::{ModelProvider, ProviderFuture, ScriptedProvider, ScriptedTurn},
    ProviderError, ProviderErrorKind, Retryability, SessionId,
};
use tempfile::TempDir;
use tokio::{sync::Notify, time::timeout};

use super::{
    super::{
        background::SessionBackground,
        background_history::tests::session_with_lost_task,
        pull_request_wake::{watch_for_tests, TEST_PULL_REQUEST},
        queue::{tests::message, Owner},
        test_sessions::{git, insert, load, opened, Load},
        LoadedSession, Sessions,
    },
    left, Left, TurnClose,
};
use crate::app::{
    daemon_host::{
        jobs::{
            JobEvent, JobId, JobRecord, JobRegistry, JobStore, Pushes, QuestionState,
            SavedQuestion, TurnEnd, TurnRecord,
        },
        wire::session_to_wire,
    },
    mesh::children::RemoteChildren,
};
use rho_bot::test_support::{Fake, CHANNEL};
use rho_other_agents::question_id::QuestionId;
use rho_pull_requests::{LinkOrigin, PullRequestInbox, ScriptedForge, LINKED_POLL};
use rho_sessions::{
    app::{session_runtime::BackgroundWait, starter_report::ReportKind, unix_ms},
    caller_context::CallerContext,
};
use rho_sessions::{
    session::{Session as StoredSession, SessionMark, SessionSummary},
    tools::{
        process::{KeepWarm, ProcessRole},
        ui::{Found, WaitingItem, WaitingItemId},
    },
};

/// Bounds each wait on the daemon's own tasks; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(10);

// Covers: how a turn that ended leaves its session's work: done as it
// reported so, as it was when it answered without a report, and open when it
// asked for something, or was refused with a starter to answer it. One that
// did not answer says nothing.
// Owner: daemon session marks.
#[test]
fn a_turn_leaves_the_work_as_its_end_says() {
    let answered = |stop| wire::TurnOutcome::Answered {
        text: "merged".into(),
        stop,
    };
    let (complete, refused) = (
        answered(wire::AnswerStop::EndTurn),
        answered(wire::AnswerStop::Refusal),
    );
    let cancelled = wire::TurnOutcome::Cancelled;
    let done = Some(ReportKind::Done);
    let cases = [
        (
            TurnEnd::Completed,
            Some(&complete),
            done,
            true,
            Some(Left::Done),
        ),
        (
            TurnEnd::Completed,
            Some(&complete),
            None,
            true,
            Some(Left::AsItWas),
        ),
        (
            TurnEnd::Completed,
            Some(&complete),
            Some(ReportKind::NeedsDecision),
            true,
            Some(Left::Asked),
        ),
        (
            TurnEnd::Completed,
            Some(&refused),
            None,
            true,
            Some(Left::Asked),
        ),
        (
            TurnEnd::Completed,
            Some(&wire::TurnOutcome::MaxSteps {
                text: "so far".into(),
            }),
            None,
            true,
            Some(Left::Asked),
        ),
        (TurnEnd::Failed("boom".into()), None, done, true, None),
        (TurnEnd::Cancelled, Some(&cancelled), None, true, None),
        (TurnEnd::Cancelled, Some(&cancelled), None, false, None),
        (TurnEnd::Interrupted, None, done, true, None),
    ];
    for (end, outcome, report, began, expected) in cases {
        let close = TurnClose {
            end: &end,
            outcome,
            began,
        };
        let case = format!("{end:?}, {report:?}");
        assert_eq!(left(&close, report, /*reports*/ true), expected, "{case}");
        if report.is_none() {
            let alone = expected.map(|_| Left::AsItWas);
            let left = left(&close, report, /*reports*/ false);
            assert_eq!(left, alone, "{case}, no starter");
        }
    }
}

/// What the agent answers the turn that tells it of the merge.
const NOTED: &str = "noted";

/// The agent answers a turn with `text`.
fn answer(text: &str) -> ScriptedTurn {
    let text = ContentBlock::Text(text.into());
    ScriptedTurn::completed(ModelResponse::Assistant(vec![text]))
}

/// What a session's clients heard of its mark and its turns, in order.
#[derive(Debug, PartialEq)]
enum Heard {
    TurnRunning,
    Mark(Option<wire::SessionMark>),
    /// The turn ended with this answer.
    Answered(String),
    /// The turn ended some other way.
    Unanswered(wire::TurnOutcome),
}

/// Which turn tells a session's agent news that waits for it.
enum Told {
    /// One the daemon starts as the news comes, the session idle.
    ByTheDaemon,
    /// The next the person prompts: the daemon starts none.
    AtTheNextPrompt,
    /// One its host starts, as T3 Code does, which nothing here plays.
    ByItsHost,
    /// The next the person prompts, its client taking no turns from the
    /// daemon.
    NeverIdle,
}

/// Serves steers as the daemon does, from its sessions.
struct Steering(Arc<Sessions>);

impl wire::SettingsService for Steering {}
impl wire::Service for Steering {
    fn refused_newer(&self, _: wire::ProtocolVersion) -> wire::RestartCost {
        unreachable!()
    }
    fn skewed(&self, _: &wire::ClientInfo, _: &wire::BuildId) -> wire::RestartCost {
        unreachable!()
    }
    async fn status(&self) -> wire::DaemonStatus {
        unreachable!()
    }
    async fn stop(&self) {}
    async fn restart(&self) {}
    async fn list_jobs(&self) -> wire::JobListResponse {
        unreachable!()
    }
    async fn steer_session_query(
        &self,
        query: SessionSteerQuery,
    ) -> Result<wire::SessionSteerResponse, wire::RpcError> {
        self.0.steer(query).await
    }
}

/// A session loaded in its own daemon and saved under that daemon's Rho
/// home, its first prompt answered, whose agent watches a pull request
/// `forge` scripts and answers one turn more with [`NOTED`].
struct Fixture {
    /// The home's `sessions` directory, also the session's workspace.
    root: TempDir,
    home: TempDir,
    forge: Arc<ScriptedForge>,
    sessions: Arc<Sessions>,
    session: Arc<LoadedSession>,
    /// How many events the session's feed held once it watched.
    told_before: usize,
}

impl Fixture {
    async fn watching(told: Told) -> Self {
        let mut fixture = Self::prompted(told, Load::Waking).await;
        watch_for_tests(&fixture.forge, &fixture.inbox()).await;
        fixture.told_before = fixture.session.feed.buffered_for_tests().len();
        fixture
    }

    /// As [`Self::watching`], loaded as `load` says, with no watch: its
    /// agent answers one turn more with [`NOTED`].
    async fn prompted(told: Told, load: Load) -> Self {
        Self::answering(told, load, [answer(NOTED)]).await
    }

    /// As [`Self::prompted`], its agent answering the requests after its
    /// first prompt's with `answers`.
    async fn answering(
        told: Told,
        load: Load,
        answers: impl IntoIterator<Item = ScriptedTurn>,
    ) -> Self {
        let answers: Vec<_> = std::iter::once(answer("hello")).chain(answers).collect();
        let provider = ScriptedProvider::new(ModelIdentity::new("test", "test", "model"), answers);
        Self::on(told, load, Arc::new(provider)).await
    }

    /// A lead's worker in a worktree of its own, on a branch whose pull
    /// request merged. It answers two turns more.
    async fn finished_worker() -> Self {
        const LINKED_AT: u64 = 1_700_000_000_000;
        let answers = [NOTED; 2].map(answer);
        let fixture = Self::answering(Told::AtTheNextPrompt, Load::InOwnWorktree, answers).await;
        fixture.forge.set_open(TEST_PULL_REQUEST, &[], &[]);
        let inbox = fixture.inbox();
        let linked = inbox.link(TEST_PULL_REQUEST, LinkOrigin::Agent, LINKED_AT);
        linked.await.unwrap();
        let service = fixture.sessions.pull_requests.service();
        service.tick(LINKED_AT + 60_000).await;
        fixture.forge.set_merged(TEST_PULL_REQUEST);
        service.tick(unix_ms()).await;
        assert!(fixture.is_done(), "its pull request merged");
        let root = fixture.root.path();
        git(root, &["init", "--quiet", "--initial-branch=feature"]);
        let origin = "git@github.com:acme/widgets.git";
        git(root, &["remote", "add", "origin", origin]);
        fixture.forge.set_branch(TEST_PULL_REQUEST, "feature");
        fixture
    }

    /// As [`Self::prompted`], its agent on `provider`.
    async fn on(told: Told, load: Load, provider: Arc<dyn ModelProvider>) -> Self {
        let home = TempDir::new().unwrap();
        let root = tempfile::Builder::new()
            .prefix("sessions")
            .rand_bytes(0)
            .tempdir_in(home.path())
            .unwrap();
        let forge = ScriptedForge::new();
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            forge.clone(),
        );
        let opened = opened(&sessions, &root, load, provider, /*parent*/ None).await;
        let session = match told {
            Told::ByItsHost | Told::NeverIdle => {
                let (id, processes) = (opened.id.as_str(), opened.background.processes());
                let wait = match told {
                    Told::NeverIdle => BackgroundWait::HoldPrompt,
                    _ => BackgroundWait::HostWakes,
                };
                let background = SessionBackground::for_tests(id, wait, processes, None);
                LoadedSession {
                    background,
                    idle_wake: None,
                    ..opened
                }
            }
            Told::ByTheDaemon | Told::AtTheNextPrompt => opened,
        };
        let session = insert(&sessions, session);
        // As the session is added.
        session.report_activity();
        match told {
            Told::ByTheDaemon => sessions.watch_idle_results(&session),
            Told::AtTheNextPrompt | Told::ByItsHost | Told::NeverIdle => {}
        }
        let fixture = Self {
            root,
            home,
            forge,
            sessions,
            session,
            told_before: 0,
        };
        // A turn that tells of news continues a conversation: give it one.
        fixture.prompt().await;
        fixture
    }

    /// A person's client, connected to the daemon.
    async fn connect(&self) -> wire::Client {
        let (stream, served) = tokio::io::duplex(64 * 1024);
        let info = wire::DaemonInfo {
            version: "test".into(),
            pid: 0,
            build: wire::BuildId::of_this_crate(),
        };
        let service = Arc::new(Steering(Arc::clone(&self.sessions)));
        tokio::spawn(async move {
            wire::serve_connection(served, &info, service, std::future::pending()).await
        });
        let hello = wire::ClientHello::frontend(wire::ClientInfo {
            name: "marks-test".into(),
            version: "0".into(),
        });
        wire::Client::handshake(stream, hello).await.unwrap().0
    }

    fn inbox(&self) -> PullRequestInbox {
        let (id, root) = (&self.session.id, self.root.path());
        self.sessions.pull_requests.inbox(id, root)
    }

    /// The person prompts the session, and the turn runs to its end.
    async fn prompt(&self) {
        self.prompt_with(/*grant*/ None).await;
    }

    /// The session is prompted with `grant`, as session control names one
    /// and a person's client does not, and the turn runs to its end.
    async fn prompt_with(&self, grant: Option<wire::SessionGrant>) {
        self.prompt_begins(grant).await;
        // The turn holds the runtime until its end is recorded.
        let ended = timeout(TEST_BUDGET, self.session.engine.lock());
        drop(ended.await.expect("the turn ends"));
    }

    /// The session is prompted with `grant`, and the turn begins.
    async fn prompt_begins(&self, grant: Option<wire::SessionGrant>) {
        let prompted = self.sessions.prompt(self.prompt_params(grant));
        timeout(TEST_BUDGET, prompted)
            .await
            .expect("the turn saves its prompt")
            .unwrap();
    }

    fn prompt_params(&self, grant: Option<wire::SessionGrant>) -> SessionPromptParams {
        SessionPromptParams {
            author: PromptAuthor::Person,
            session: session_to_wire(self.session.id.clone()),
            content: vec![WireBlock::Text {
                text: "hello".into(),
            }],
            timeout_ms: None,
            environment: std::iter::empty::<(String, String)>().collect(),
            idempotency_key: None,
            grant,
        }
    }

    /// The poll reads the watched pull request merged.
    async fn merge(&self) {
        self.forge.set_merged(TEST_PULL_REQUEST);
        let service = self.sessions.pull_requests.service();
        // As the daemon's clock says, which stamps what a person does.
        service.tick(unix_ms()).await;
    }

    /// The watched pull request merges, and the delivery turn its news
    /// starts on the idle session runs to its end.
    async fn merge_and_deliver(&self) {
        self.merge().await;
        self.turn_ended(/*turn*/ 1).await;
    }

    /// The daemon starts the session's `turn`th turn since it began to
    /// watch, and it runs to its end.
    async fn turn_ended(&self, turn: usize) {
        self.turn_started(turn).await;
        // The turn holds the runtime until its end is recorded.
        let ended = timeout(TEST_BUDGET, self.session.engine.lock());
        drop(ended.await.expect("the delivery turn ends"));
    }

    /// The daemon starts the session's `turn`th turn since it began to
    /// watch.
    async fn turn_started(&self, turn: usize) {
        let jobs = &self.sessions.jobs;
        let started = async {
            loop {
                // Enabled before the look, so a start after it wakes this.
                let changed = jobs.changed();
                tokio::pin!(changed);
                changed.as_mut().enable();
                let heard = self.heard();
                let running = heard.iter().filter(|heard| **heard == Heard::TurnRunning);
                if running.count() >= turn {
                    return;
                }
                changed.await;
            }
        };
        timeout(TEST_BUDGET, started)
            .await
            .expect("the daemon starts a delivery turn");
    }

    /// What the session's feed told of its mark and its turns since the
    /// session began to watch.
    fn heard(&self) -> Vec<Heard> {
        self.session
            .feed
            .buffered_for_tests()
            .into_iter()
            .skip(self.told_before)
            .filter_map(|event| match event {
                wire::SessionEvent::State {
                    state: wire::JobState::Running,
                    ..
                } => Some(Heard::TurnRunning),
                wire::SessionEvent::MarkChanged { mark } => Some(Heard::Mark(mark)),
                wire::SessionEvent::TurnEnded {
                    outcome: wire::TurnOutcome::Answered { text, .. },
                    ..
                } => Some(Heard::Answered(text)),
                wire::SessionEvent::TurnEnded { outcome, .. } => Some(Heard::Unanswered(outcome)),
                _ => None,
            })
            .collect()
    }

    /// Starts a background process as `role`, and returns its id.
    async fn starts(&self, role: ProcessRole) -> String {
        let processes = self.session.background.processes().unwrap();
        let started = processes.start_as("sleep 300".into(), self.root.path(), None, role);
        started.await.unwrap().process_id
    }

    /// Stops process `id`, and returns once it exited.
    async fn exit(&self, id: &str) {
        let processes = self.session.background.processes().unwrap();
        let exited = processes.notified_owned();
        processes.stop(id, Duration::ZERO).await.unwrap();
        timeout(TEST_BUDGET, exited).await.expect("it exits");
    }

    /// The mark a session list shows.
    fn mark(&self) -> Option<SessionMark> {
        let listed = self.listed();
        let finished_at = self.sessions.finished_at(&self.session.id);
        SessionMark::shown(listed.mark, finished_at, listed.updated_at)
    }

    /// Whether clients read the session as finished.
    fn is_done(&self) -> bool {
        let updated_at = self.listed().updated_at;
        matches!(self.mark(), Some(SessionMark::Done { at }) if updated_at <= at)
    }

    /// The session's clients are told it is done.
    async fn told_done(&self, case: &str) {
        let told = async {
            while !(self.heard().iter())
                .any(|heard| matches!(heard, Heard::Mark(Some(wire::SessionMark::Done { .. }))))
            {
                tokio::task::yield_now().await;
            }
        };
        let told = timeout(TEST_BUDGET, told).await;
        assert!(told.is_ok(), "{case}: its clients are not told");
    }

    /// The session's clients, told it was done, are told it no longer is.
    async fn told_active(&self, case: &str) {
        let told = async {
            while !matches!(self.heard().last(), Some(Heard::Mark(None))) {
                tokio::task::yield_now().await;
            }
        };
        let told = timeout(TEST_BUDGET, told).await;
        assert!(
            told.is_ok(),
            "{case}: its clients are not told it is active"
        );
    }

    /// The session comes to read as finished, or not.
    async fn comes_to(&self, done: bool, case: &str) {
        let came = async {
            while self.is_done() != done {
                tokio::task::yield_now().await;
            }
        };
        let came = timeout(TEST_BUDGET, came).await;
        assert!(came.is_ok(), "{case}: done is not {done}");
    }

    /// The session as a list reports it.
    fn listed(&self) -> SessionSummary {
        let root = self.root.path();
        let sessions = StoredSession::list_in_root_for_test(root, root).unwrap();
        let [session] = <[_; 1]>::try_from(sessions).expect("one session is saved");
        session
    }
}

/// A background task, whose exit wakes its session.
const TASK: ProcessRole = ProcessRole::Task {
    keep_warm: KeepWarm::Off,
};

/// What happens to a session with a background task once its pull request
/// merged.
#[derive(Clone, Copy, Debug)]
enum Then {
    /// The task's result reaches the agent in a turn that ends well.
    Answered,
    /// A client holds the session's results, and the task exits.
    Held,
    /// Its host wakes the session, not the daemon, and the task exits.
    HostWakes,
    /// Nothing wakes the session, whose client takes no turns from the
    /// daemon, and the task exits.
    NeverWoken,
    /// The daemon's turn is cancelled before it takes the result.
    CancelledBefore,
    /// The turn that takes the result fails.
    Fails,
    /// As `Fails`, and a lead's next turn ends well.
    FailsThenAnswers,
    /// The turn that takes the result is cancelled.
    Cancelled,
    /// The person steers the turn that takes the result.
    Steered,
    /// The person prompts, and the task exits.
    Prompted,
    /// A lead prompts through session control, and the task exits.
    LeadPrompts,
    /// The daemon restarts, which ends the task.
    Restarted,
}

// Covers: a session whose pull request merged is not done while its own task
// runs, and is once the task ended, whether or not any turn comes to take the
// result and across a restart; not when the turn with the result failed or was
// cancelled, nor once the person wrote. Its clients are told.
// Owner: daemon session marks.
macro_rules! merged_with_a_task {
    ($($name:ident: $then:ident => $done:literal,)*) => {
        mod merged_with_a_task {
            $(#[tokio::test]
            async fn $name() {
                super::merged_with_a_task(super::Then::$then, $done).await;
            })*
        }
    };
}
merged_with_a_task! {
    answered: Answered => true,
    held: Held => true,
    host_wakes: HostWakes => true,
    never_woken: NeverWoken => true,
    cancelled_before: CancelledBefore => true,
    fails: Fails => false,
    fails_then_answers: FailsThenAnswers => true,
    cancelled: Cancelled => false,
    steered: Steered => false,
    prompted: Prompted => false,
    lead_prompts: LeadPrompts => true,
    restarted: Restarted => true,
}

/// A session with a background task whose pull request merged, once `then`
/// happened, is `done` or not.
async fn merged_with_a_task(then: Then, done: bool) {
    let case = format!("{then:?}");
    let told = match then {
        Then::HostWakes => Told::ByItsHost,
        Then::NeverWoken => Told::NeverIdle,
        _ => Told::ByTheDaemon,
    };
    let result = match then {
        Then::Fails | Then::FailsThenAnswers => Reply::Fail,
        Then::Cancelled | Then::Steered => Reply::Wait,
        _ => Reply::Answer,
    };
    // The first prompt, the turn that tells of the merge, and the next.
    let provider = Arc::new(Replies::new([Reply::Answer, Reply::Answer, result]));
    let mut fixture = Fixture::on(told, Load::Waking, provider.clone()).await;
    watch_for_tests(&fixture.forge, &fixture.inbox()).await;
    fixture.told_before = fixture.session.feed.buffered_for_tests().len();
    let telling = tokio::spawn({
        let sessions = Arc::clone(&fixture.sessions);
        async move { sessions.tell_finished().await }
    });
    // As the session is added.
    let history = fixture
        .sessions
        .background_history
        .load(&fixture.session.id);
    fixture.sessions.watch_background(&fixture.session, history);
    let task = fixture.starts(TASK).await;
    match then {
        Then::HostWakes | Then::NeverWoken => fixture.merge().await,
        _ => fixture.merge_and_deliver().await,
    }
    assert!(!fixture.is_done(), "{case}: its task runs");

    match then {
        Then::Answered | Then::Fails => {
            fixture.exit(&task).await;
            fixture.turn_ended(2).await;
        }
        Then::FailsThenAnswers => {
            fixture.exit(&task).await;
            fixture.turn_ended(2).await;
            assert!(!fixture.is_done(), "{case}: the turn failed");
            fixture.prompt_with(Some(lead())).await;
        }
        Then::Held => {
            fixture.session.hold_wake();
            fixture.exit(&task).await;
        }
        Then::HostWakes | Then::NeverWoken => fixture.exit(&task).await,
        Then::CancelledBefore => {
            let runtime = fixture.session.engine.lock().await;
            fixture.exit(&task).await;
            fixture.turn_started(2).await;
            fixture.session.cancel_turn();
            drop(runtime);
        }
        Then::Cancelled | Then::Steered => {
            fixture.exit(&task).await;
            fixture.turn_started(2).await;
            provider.waited_on().await;
            if let Then::Cancelled = then {
                fixture.session.cancel_turn();
            } else {
                let steer = SessionSteerQuery::from(SessionSteerParams {
                    session: session_to_wire(fixture.session.id.clone()),
                    text: "use tabs".into(),
                });
                let client = fixture.connect().await;
                let steered = client.request::<SessionSteerQueried>(&steer);
                timeout(TEST_BUDGET, steered).await.unwrap().unwrap();
                provider.answer();
            }
            fixture.turn_ended(2).await;
        }
        Then::Prompted | Then::LeadPrompts => {
            let lead = matches!(then, Then::LeadPrompts).then(lead);
            fixture.prompt_with(lead).await;
            fixture.exit(&task).await;
            fixture.turn_ended(3).await;
        }
        Then::Restarted => {
            let home = fixture.home.path();
            let sessions = Sessions::new(
                Arc::new(JobRegistry::open(JobStore::open(home).unwrap())),
                home,
                fixture.forge.clone(),
            );
            assert!(sessions.finished_at(&fixture.session.id).is_some());
            fixture.exit(&task).await;
        }
    }
    fixture.comes_to(done, &case).await;
    if done {
        fixture.told_done(&case).await;
    }
    fixture.sessions.stopping.cancel();
    timeout(TEST_BUDGET, telling).await.unwrap().unwrap();
    assert_eq!(fixture.is_done(), done, "{case}");
    assert_eq!(fixture.listed().mark, None, "{case}: the daemon saves none");
}

// Covers: a bot's Rho chat and a channel's session are never done, whatever
// pull request of theirs merged, where another session is. Owner: daemon session marks.
#[tokio::test]
async fn a_bots_sessions_last() {
    const LINKED_AT: u64 = 1_700_000_000_000;
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let forge = ScriptedForge::new();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::with_bot(jobs, home.path(), forge.clone(), bots.clone());
    let chat = load(&sessions, &root, Load::Saved).await;
    let channel = load(&sessions, &root, Load::Saved).await;
    let other = load(&sessions, &root, Load::Saved).await;
    bots.set_chat(&chat.id).unwrap();
    bots.set_session(CHANNEL, channel.id.as_str()).unwrap();
    forge.set_open(TEST_PULL_REQUEST, &[], &[]);
    for session in [&chat, &channel, &other] {
        let inbox = sessions.pull_requests.inbox(&session.id, root.path());
        let linked = inbox.link(TEST_PULL_REQUEST, LinkOrigin::Agent, LINKED_AT);
        linked.await.unwrap();
    }
    let service = sessions.pull_requests.service();
    service.tick(LINKED_AT + 60_000).await;
    forge.set_merged(TEST_PULL_REQUEST);
    service.tick(unix_ms()).await;
    let done = [&chat, &channel, &other].map(|session| sessions.finished_at(&session.id).is_some());
    assert_eq!(done, [false, false, true]);
}

/// Has `jobs` end a turn of job `id` that left its session's work as `left`,
/// its branches unread. Returns when it ended.
fn end_a_turn(jobs: &JobRegistry, id: &JobId, left: Left) -> u64 {
    let turn = TurnRecord::starting(/*key*/ None);
    jobs.start_turn(id, turn, CallerContext::ROOT).unwrap();
    let ended = jobs.work_left(id, left).unwrap();
    jobs.record(id, JobEvent::TurnEnded(TurnEnd::Completed))
        .unwrap();
    ended
}

// Covers: only a starter can put a failed session away, never during a
// turn or while an answer is owed. The saved mark is the person's Done.
// Owner: daemon session marks.
#[tokio::test]
async fn a_starter_can_mark_a_failed_descendant_done() {
    use super::super::test_sessions::{load_started, sessions_folder};
    let home = TempDir::new().unwrap();
    let root = sessions_folder(home.path());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs.clone(), home.path(), ScriptedForge::new());
    let lead = load(&sessions, &root, Load::Saved).await;
    let worker = load_started(&sessions, &root, &lead).await;
    let child = load_started(&sessions, &root, &worker).await;
    let done = |by: &LoadedSession| {
        sessions.mark(wire::SessionMarkParams::new(
            session_to_wire(child.id.clone()),
            Some(wire::NewSessionMark::DoneBy {
                by: session_to_wire(by.id.clone()),
            }),
        ))
    };
    jobs.start_turn(
        &child.job,
        TurnRecord::starting(/*key*/ None),
        CallerContext::ROOT,
    )
    .unwrap();
    assert!(done(&worker).await.unwrap_err().message.contains("running"));
    jobs.record(&child.job, JobEvent::InputOpened).unwrap();
    assert!(done(&lead)
        .await
        .unwrap_err()
        .message
        .contains("waiting for an answer"));
    jobs.record(
        &child.job,
        JobEvent::TurnEnded(TurnEnd::Failed("signed out".into())),
    )
    .unwrap();
    assert!(done(&child)
        .await
        .unwrap_err()
        .message
        .contains("you started"));
    let saved = || StoredSession::is_done(home.path(), child.id.as_str(), /*moved_at*/ 0).unwrap();
    assert!(!saved());
    done(&lead).await.unwrap();
    assert!(saved());
}

// Covers: a session that is not loaded and turns done, as once a lookup of its
// branches succeeds, or active, as work it started runs, has those who follow
// the jobs list the sessions again. Otherwise their lists show it as it was until
// something else makes them list. What moves without changing that tells nobody.
// Owner: daemon session marks.
#[tokio::test]
async fn a_session_not_loaded_that_turns_done_or_active_has_the_list_read_again() {
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let children = RemoteChildren::load(home.path());
    sessions.list_remote_children(children.clone());
    let mut told = children.changes();
    let job = JobRecord::new_session(JobId::generate(), "/work".into(), SessionId::new());
    let id = job.id.clone();
    sessions.jobs.register(job).unwrap();
    end_a_turn(&sessions.jobs, &id, Left::Done);
    let ended = end_a_turn(&sessions.jobs, &id, Left::AsItWas);

    let telling = sessions.tell_finished();
    tokio::pin!(telling);
    let mut tells = Vec::new();
    let mut look = |step| {
        assert!(futures_util::FutureExt::now_or_never(telling.as_mut()).is_none());
        tells.push((step, told.has_changed().unwrap()));
        told.mark_unchanged();
    };
    look("first looked at");
    sessions.jobs.work_moved(&id);
    look("still active");
    sessions.jobs.branches_read(&id, ended);
    look("done");
    sessions.jobs.work_moved(&id);
    look("still done");
    let mut worker = JobRecord::new_session(JobId::generate(), "/work".into(), SessionId::new());
    worker.parent = Some(id);
    let id = worker.id.clone();
    sessions.jobs.register(worker).unwrap();
    let turn = TurnRecord::starting(/*key*/ None);
    let starts = sessions.jobs.start_turn(&id, turn, CallerContext::ROOT);
    starts.unwrap();
    look("work it started runs");
    let expected = [
        ("first looked at", true),
        ("still active", false),
        ("done", true),
        ("still done", false),
        ("work it started runs", true),
    ];
    assert_eq!(tells, expected);
}

// Covers: a background command a restart took keeps a session active that
// reported done before the turn that started it, until a turn takes the news.
// No job of the command's says so.
// Owner: daemon session marks.
#[tokio::test]
async fn a_command_a_restart_took_keeps_the_session_active() {
    let home = TempDir::new().unwrap();
    let id = session_with_lost_task(home.path()).await;
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let job = JobRecord::new_session(JobId::generate(), "/work".into(), id.clone());
    let job_id = job.id.clone();
    sessions.jobs.register(job).unwrap();
    for left in [Left::Done, Left::AsItWas] {
        let ended = end_a_turn(&sessions.jobs, &job_id, left);
        sessions.jobs.branches_read(&job_id, ended);
    }
    assert_eq!(sessions.finished_at(&id), None);
    drop(sessions.background_history.lost(&id).take());
    assert!(sessions.finished_at(&id).is_some());
}

// Covers: a job the session started, as a subagent run, holds a merge's
// `done` back while it is in progress. Owner: daemon session marks.
#[tokio::test]
async fn a_job_the_session_started_keeps_it_active() {
    let fixture = Fixture::watching(Told::AtTheNextPrompt).await;
    let run = JobRecord::new_subagent(
        fixture.session.job.clone(),
        PathBuf::from("/work"),
        /*session*/ None,
        "run".into(),
        /*worktree*/ None,
    );
    let (jobs, id) = (&fixture.sessions.jobs, run.id.clone());
    jobs.register(run).unwrap();
    fixture.merge().await;
    let while_it_runs = fixture.is_done();
    jobs.record(&id, JobEvent::TurnEnded(TurnEnd::Completed))
        .unwrap();
    assert_eq!((while_it_runs, fixture.is_done()), (false, true));
}

/// What waits in a finished session.
#[derive(Clone, Copy, Debug)]
enum Waits {
    /// A question it asked, which nobody answered.
    Question,
    /// A part of its surface the person has to act on.
    Surface,
    /// The person's message, held in its queue.
    Message,
}

// Covers: a session whose pull request merged is active while a question, a
// surface or a message of it waits, as a later daemon
// says too, and done once none does. Its clients are told both times: a
// daemon that hides it hides what waits for the person.
// Owner: daemon session marks.
macro_rules! something_waits {
    ($($name:ident: $waits:ident,)*) => {
        mod something_waits {
            $(#[tokio::test]
            async fn $name() {
                super::something_waits(super::Waits::$waits).await;
            })*
        }
    };
}
something_waits! {
    a_question: Question,
    a_surface: Surface,
    a_message: Message,
}

async fn something_waits(waits: Waits) {
    let case = format!("{waits:?}");
    let fixture = Fixture::watching(Told::AtTheNextPrompt).await;
    let (sessions, session) = (&fixture.sessions, &fixture.session);
    let telling = tokio::spawn({
        let sessions = Arc::clone(sessions);
        async move { sessions.tell_finished().await }
    });
    fixture.merge().await;
    sessions.jobs.work_moved(&session.job);
    fixture.told_done(&case).await;

    let question = QuestionId::generate();
    let message = message("then this", Owner::Person);
    let show = |items: &[WaitingItem]| {
        let _ = (sessions.jobs).set_waiting(&session.job, items, Found::New, Pushes::Off);
    };
    match waits {
        Waits::Question => {
            let asked = SavedQuestion {
                id: question.clone(),
                arguments: serde_json::Value::Null,
                ask: "Which color?".into(),
                state: QuestionState::Open { held_by: None },
            };
            sessions.jobs.ask_question(&session.job, asked);
        }
        Waits::Surface => show(&[WaitingItem {
            id: WaitingItemId::for_tests("approve"),
            title: None,
        }]),
        Waits::Message => {
            session.queue_message(&message).unwrap();
            session.hold_queue();
        }
    }
    assert!(!fixture.is_done(), "{case}: it waits");
    fixture.told_active(&case).await;
    let home = fixture.home.path();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home).unwrap()));
    let later = Sessions::new(jobs, home, fixture.forge.clone());
    assert_eq!(later.finished_at(&session.id), None, "{case}: later");

    match waits {
        Waits::Question => sessions.jobs.close_question(&session.job, &question),
        Waits::Surface => show(&[]),
        Waits::Message => session.leave_queue(&message.turn),
    }
    fixture.comes_to(/*done*/ true, &case).await;
    sessions.stopping.cancel();
    timeout(TEST_BUDGET, telling).await.unwrap().unwrap();
}

/// What the branch of a finished worker's own worktree has as a lead's turn
/// ends.
#[derive(Clone, Copy, Debug)]
enum Branch {
    /// The merged pull request.
    Merged,
    /// A new one, open.
    Retasked,
    /// As `Retasked`, but git fails there.
    Unreadable,
}

// Covers: a lead's turn on a finished worker leaves it finished once the
// lookup of its branch found nothing new, and active while a pull request the
// turn opened is unmerged, or the branch could not be read. Until the forge
// answers it stays active, and a prompt meanwhile waits for nothing.
// Owner: daemon session marks.
#[tokio::test]
async fn a_finished_worker_stays_so_unless_its_branch_has_more() {
    const NEW_PULL_REQUEST: &str = "acme/widgets#13";
    let cases = [
        (Branch::Merged, true),
        (Branch::Retasked, false),
        (Branch::Unreadable, false),
    ];
    for (branch, done) in cases {
        let case = format!("{branch:?}");
        let fixture = Fixture::finished_worker().await;
        let service = fixture.sessions.pull_requests.service();
        match branch {
            Branch::Merged => {}
            Branch::Retasked | Branch::Unreadable => {
                fixture.forge.set_open(NEW_PULL_REQUEST, &["ci"], &[]);
                fixture.forge.set_branch(NEW_PULL_REQUEST, "feature");
            }
        }
        if let Branch::Unreadable = branch {
            std::fs::write(fixture.root.path().join(".git/config"), "[not a config\n").unwrap();
        } else {
            fixture.forge.hang();
        }

        fixture.prompt_with(Some(lead())).await;
        fixture.prompt_with(Some(lead())).await;
        if !matches!(branch, Branch::Unreadable) {
            let asked = timeout(TEST_BUDGET, fixture.forge.waited_on());
            asked.await.expect("the turn's end asks the forge");
            assert!(!fixture.is_done(), "{case}: the forge has yet to answer");
            let answered = timeout(TEST_BUDGET, fixture.forge.resume());
            answered.await.expect("the forge answers what waited");
        }
        fixture.comes_to(done, &case).await;
        if let Branch::Retasked = branch {
            // It isn't done before the answer links the new one either, and
            // a tick reads only what is linked.
            let linked = async {
                while !service.standing(&fixture.session.id).unmerged {
                    tokio::task::yield_now().await;
                }
            };
            let linked = timeout(TEST_BUDGET, linked).await;
            linked.expect("the lookup links the new pull request");
            fixture.forge.set_merged(NEW_PULL_REQUEST);
            service.tick(unix_ms() + 10 * 60_000).await;
            assert!(fixture.is_done(), "{case}: the new one merged");
        }
    }
}

// Covers: a finished worker whose branch the forge failed to answer for once
// is done again once it answers, though the session was unloaded meanwhile,
// which frees it at once.
// Owner: daemon session marks.
#[tokio::test]
async fn a_failed_branch_lookup_is_made_again_without_the_session() {
    let fixture = Fixture::finished_worker().await;
    fixture.forge.hang();
    fixture.prompt_with(Some(lead())).await;
    let asked = timeout(TEST_BUDGET, fixture.forge.waited_on());
    asked.await.expect("the turn's end asks the forge");

    let Fixture {
        root: _root,
        home: _home,
        forge,
        sessions,
        session,
        ..
    } = fixture;
    let (id, kept) = (session.id.clone(), Arc::downgrade(&session));
    drop(session);
    let freed = async {
        while kept.strong_count() > 0 {
            sessions.sweep(Duration::ZERO).await;
            tokio::task::yield_now().await;
        }
    };
    let freed = timeout(TEST_BUDGET, freed).await;
    freed.expect("the unload frees the session");
    assert_eq!(
        sessions.finished_at(&id),
        None,
        "the forge has yet to answer"
    );

    forge.time_out_next();
    let answered = timeout(TEST_BUDGET, forge.resume());
    answered.await.expect("the forge answers what waited");
    // The paused clock moves only once the failed lookup waits for its next
    // try. That try starts git, which needs the real one.
    tokio::time::pause();
    // timing-ok: the clock is paused
    tokio::time::sleep(LINKED_POLL + Duration::from_millis(1)).await;
    tokio::time::resume();
    let done = async {
        while sessions.finished_at(&id).is_none() {
            tokio::task::yield_now().await;
        }
    };
    let done = timeout(TEST_BUDGET, done).await;
    done.expect("the next lookup makes it done");
}

/// The grant a lead's prompt through session control carries.
fn lead() -> wire::SessionGrant {
    wire::SessionGrant {
        depth: 1,
        access: wire::GrantAccess::Write,
        workspaces: wire::GrantWorkspaces::Any,
        origin: None,
        max_permission_mode: None,
    }
}

// Covers: the pull request a session's own worktree's branch has, found
// open while a client lists the session, marks the session done when it
// merges, though nothing linked it and the worktree is gone by the time the
// merge is read; a pinned session stays pinned; a session in a checkout it
// may share, as a clone a person switches branches in, gets no link, so
// that branch's merge leaves it listed. A daemon that counts only what
// something linked leaves the first unmarked; one that ignores the
// person's mark unpins the second; one that links any checkout's pull
// request hides the third. Owner: daemon session marks.
#[tokio::test]
async fn the_merge_of_its_own_branch_pull_request_marks_a_session_done() {
    use wire::PullRequestLinkOrigin::Branch;
    // Past the list's 5-minute cadence, so the next list reads the link.
    const LATER: u64 = 6 * 60 * 1000;
    let done = Some(std::mem::discriminant(&SessionMark::Done { at: 0 }));
    let pinned = Some(std::mem::discriminant(&SessionMark::Pinned { at: 0 }));
    let cases = [
        (Load::WakingInOwnWorktree, None, (vec![Branch], done)),
        (
            Load::WakingInOwnWorktree,
            Some(wire::NewSessionMark::Pinned),
            (vec![Branch], pinned),
        ),
        (Load::Waking, None, (Vec::new(), None)),
    ];
    let (mut settled, mut expected) = (Vec::new(), Vec::new());
    for (load, asked, outcome) in cases {
        let fixture = Fixture::prompted(Told::AtTheNextPrompt, load).await;
        let (sessions, root) = (&fixture.sessions, fixture.root.path());
        git(root, &["init", "--quiet", "--initial-branch=feature"]);
        let origin = "git@github.com:acme/widgets.git";
        git(root, &["remote", "add", "origin", origin]);
        fixture.forge.set_open(TEST_PULL_REQUEST, &[], &[]);
        fixture.forge.set_branch(TEST_PULL_REQUEST, "feature");
        let id = session_to_wire(fixture.session.id.clone());
        if asked.is_some() {
            let params = wire::SessionMarkParams::new(id.clone(), asked);
            sessions.mark(params).await.unwrap();
        }
        let list_and_poll = async |now: u64| {
            let params = wire::SessionPullRequestListParams::new(vec![id.clone()]);
            sessions.pull_request_list(params, now).await.unwrap();
            sessions.pull_requests.service().tick(now).await;
        };

        let listed_at = unix_ms();
        list_and_poll(listed_at).await;
        // The worktree goes, as cleanup removes a merged one: the session's
        // checkout no longer names the branch.
        std::fs::remove_dir_all(root.join(".git")).unwrap();
        fixture.forge.set_merged(TEST_PULL_REQUEST);
        list_and_poll(listed_at + LATER).await;

        let view = sessions
            .pull_requests
            .service()
            .view(&fixture.session.id, listed_at + LATER);
        let origins: Vec<_> = view.linked.iter().map(|linked| linked.origin).collect();
        let mark = fixture.mark().as_ref().map(std::mem::discriminant);
        settled.push((view.branch.map(|branch| branch.lookup), (origins, mark)));
        expected.push((Some(wire::BranchLookup::NotGit), outcome));
    }
    assert_eq!(settled, expected);
}

/// How [`Replies`] replies to a request.
#[derive(Clone, Copy)]
enum Reply {
    Answer,
    Fail,
    /// Answers once told to ([`Replies::answer`]).
    Wait,
}

/// A provider that replies to its requests as told, then answers each.
struct Replies {
    replies: Mutex<VecDeque<Reply>>,
    waited_on: Notify,
    answer: Notify,
}

impl Replies {
    fn new(replies: impl IntoIterator<Item = Reply>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            waited_on: Notify::new(),
            answer: Notify::new(),
        }
    }

    /// A request waits for its answer.
    async fn waited_on(&self) {
        let waited_on = timeout(TEST_BUDGET, self.waited_on.notified());
        waited_on.await.expect("a request waits");
    }

    fn answer(&self) {
        self.answer.notify_one();
    }
}

impl ModelProvider for Replies {
    fn identity(&self) -> ModelIdentity {
        ModelIdentity::new("test", "test", "model")
    }

    fn send_turn<'a>(&'a self, request: ModelRequest<'a>) -> ProviderFuture<'a> {
        let reply = self.replies.lock().unwrap().pop_front();
        Box::pin(async move {
            match reply.unwrap_or(Reply::Answer) {
                Reply::Answer => {}
                Reply::Fail => {
                    let kind = ProviderErrorKind::Other;
                    return Err(ProviderError::new(kind, "refused", Retryability::Permanent));
                }
                Reply::Wait => {
                    self.waited_on.notify_one();
                    tokio::select! {
                        () = self.answer.notified() => {}
                        () = request.cancellation.cancelled() => {
                            return Err(ProviderError::interrupted("cancelled"));
                        }
                    }
                }
            }
            let text = ContentBlock::Text(NOTED.into());
            Ok(ModelResponse::Assistant(vec![text]))
        })
    }
}

#[path = "marks_reports_tests.rs"]
mod reports;
