//! Sessions loaded into a [`Sessions`] as session tests use them.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use rho_protocol as wire;
use rho_sdk::{
    model::{ContentBlock as SavedBlock, Message},
    provider::ModelProvider,
    SessionId,
};
use tempfile::TempDir;
use tokio::time::timeout;

use super::{
    acp_turns::{settings::tests::claude_code, AcpTurns},
    background::SessionBackground,
    engine::Engine,
    open::OpenedSession,
    LoadedSession, Owner, SavedOpening, Sessions,
};
use crate::app::daemon_host::{
    jobs::{Admission, JobId, JobRecord, TurnRecord},
    wire::session_to_wire,
};
use rho_other_agents::grant_limits::Workspaces;
use rho_sessions::{
    app::session_runtime::{
        idle_woken_runtime_on, reporting_runtime_on, unattended_runtime_on,
        unsaved_unattended_runtime_on, HangUntilCancel, QuestionSupport,
    },
    caller_context::{Access, CallerContext, Scope},
    config::Config,
};
use rho_sessions::{
    session::{SessionOrigin, SessionProvenance},
    session_environment::SessionEnvironment,
};

// The catalog resolves the process-wide RHO_HOME. Give each delete test its
// own store without changing the environment of other library tests.
pub(super) fn isolated_delete_home() -> Option<PathBuf> {
    const CHILD: &str = "RHO_SESSION_DELETE_TEST";
    let thread = std::thread::current();
    let name = thread.name().expect("named test thread");
    if std::env::var(CHILD).as_deref() == Ok(name) {
        return Some(rho_other_agents::paths::rho_dir().unwrap());
    }
    let home = TempDir::new().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, name)
        .env("RHO_HOME", home.path())
        .status()
        .unwrap();
    assert!(status.success());
    assert!(
        home.path().join("sessions").exists(),
        "delete test did not run"
    );
    None
}

/// A folder named as a Rho home names the one its sessions are in, so the
/// sessions [`load`] saves in it are found in `home`.
pub(super) fn sessions_folder(home: &Path) -> TempDir {
    tempfile::Builder::new()
        .prefix("sessions")
        .rand_bytes(0)
        .tempdir_in(home)
        .unwrap()
}

/// How a test session is loaded.
#[derive(Clone, Copy)]
pub(super) enum Load {
    /// Saved, with no turn under way.
    Saved,
    /// As [`Self::Saved`], its client having asked the daemon to start a
    /// turn when its background work finishes idle (`idle_wake: turn`), so
    /// its tools hold its pull request inbox, and it has an inbox for the
    /// turns it starts in other sessions, as the daemon opens it.
    Waking,
    /// As [`Self::Waking`], its workspace the root of a git worktree the
    /// daemon added for it alone (#1673), as a worker a lead started has.
    WakingInOwnWorktree,
    /// As [`Self::Saved`], in a worktree of its own as
    /// [`Self::WakingInOwnWorktree`] is: a worker a lead opened through
    /// session control, which asks for no idle wake, so its tools hold no
    /// pull request inbox.
    InOwnWorktree,
    /// Saved, with its turn under way.
    Busy,
    /// Never saved, as a new session before its first prompt.
    Unsaved,
    /// As [`Self::Saved`], a session that reports to a starter not loaded.
    Reporting,
    /// As [`Self::Reporting`], in a worktree of its own as
    /// [`Self::WakingInOwnWorktree`] is.
    ReportingInOwnWorktree,
    /// As [`Self::Reporting`], with a question of its own open, its answer
    /// still to come.
    Asking,
}

/// A session loaded in `sessions` as `load` says, on a new job, with a
/// provider that never answers, so nothing but the test ends its turns.
pub(super) async fn load(sessions: &Sessions, root: &TempDir, load: Load) -> Arc<LoadedSession> {
    load_on(sessions, root, load, Arc::new(HangUntilCancel)).await
}

/// A session loaded in `sessions` as `load` says, on a new job, whose
/// turns `provider` answers.
pub(super) async fn load_on(
    sessions: &Sessions,
    root: &TempDir,
    load: Load,
    provider: Arc<dyn ModelProvider>,
) -> Arc<LoadedSession> {
    insert(
        sessions,
        opened(sessions, root, load, provider, /*parent*/ None).await,
    )
}

/// A saved session loaded in `sessions` as [`load`] loads it, whose
/// background work is what `background` makes of its id rather than its
/// runtime's tools'.
pub(super) async fn load_waiting_on(
    sessions: &Sessions,
    root: &TempDir,
    background: impl FnOnce(&str) -> SessionBackground,
) -> Arc<LoadedSession> {
    let session = opened(
        sessions,
        root,
        Load::Saved,
        Arc::new(HangUntilCancel),
        /*parent*/ None,
    )
    .await;
    let background = background(session.id.as_str());
    insert(
        sessions,
        LoadedSession {
            background,
            ..session
        },
    )
}

/// A saved session loaded in `sessions` as [`load`] loads it, owned by
/// `owner`, as a fork or a subagent's session a person reopened is.
pub(super) async fn load_owned(
    sessions: &Sessions,
    root: &TempDir,
    owner: Owner,
) -> Arc<LoadedSession> {
    let session = opened(
        sessions,
        root,
        Load::Saved,
        Arc::new(HangUntilCancel),
        /*parent*/ None,
    )
    .await;
    insert(
        sessions,
        LoadedSession {
            owner: Some(owner),
            ..session
        },
    )
}

/// A saved session loaded in `sessions` as [`load`] loads it, that
/// browses through `browser`.
#[cfg(feature = "browser")]
pub(super) async fn load_browsing(
    sessions: &Sessions,
    root: &TempDir,
    browser: rho_sessions::browser::SessionBrowser,
) -> Arc<LoadedSession> {
    let session = opened(
        sessions,
        root,
        Load::Saved,
        Arc::new(HangUntilCancel),
        /*parent*/ None,
    )
    .await;
    insert(
        sessions,
        LoadedSession {
            browser: Some(browser),
            ..session
        },
    )
}

/// A saved session loaded in `sessions` as [`load`] loads it, whose job
/// `starter`'s started, as session control's `new` opens one.
pub(super) async fn load_started(
    sessions: &Sessions,
    root: &TempDir,
    starter: &LoadedSession,
) -> Arc<LoadedSession> {
    let provider = Arc::new(HangUntilCancel);
    let session = opened(sessions, root, Load::Saved, provider, Some(&starter.job)).await;
    insert(sessions, session)
}

/// A saved session loaded in `sessions` as [`load`] loads it, whose turns
/// wait for a slot in the daemon-wide budget.
pub(super) async fn load_budgeted(sessions: &Sessions, root: &TempDir) -> Arc<LoadedSession> {
    load_budgeted_as(sessions, root, Load::Saved).await
}

/// As [`load_budgeted`], loaded as `load` says.
pub(super) async fn load_budgeted_as(
    sessions: &Sessions,
    root: &TempDir,
    load: Load,
) -> Arc<LoadedSession> {
    let provider = Arc::new(HangUntilCancel);
    let (record, opened) = opened_unadded(sessions, root, load, provider, /*parent*/ None).await;
    let job = record.id.clone();
    let record = JobRecord {
        admission: Admission::SharedBudget,
        ..record
    };
    sessions.jobs.register(record).unwrap();
    insert(sessions, recorded(sessions, &job, opened))
}

/// A session another runtime's agent, which is not installed here, runs.
pub(super) async fn agent_session(sessions: &Sessions, root: &TempDir) -> Arc<LoadedSession> {
    let id = SessionId::new();
    let provenance = SessionProvenance {
        origin: SessionOrigin::Daemon,
        parent: None,
        started_by: None,
    };
    let workspace = root.path().to_owned();
    let agent = claude_code(root.path());
    let turns = AcpTurns::create(id.clone(), workspace, agent, provenance).unwrap();
    let provider = Arc::new(HangUntilCancel);
    let (record, opened) =
        opened_unadded(sessions, root, Load::Saved, provider, /*parent*/ None).await;
    let job = record.id.clone();
    let record = JobRecord {
        admission: Admission::SharedBudget,
        ..JobRecord::new_session(job.clone(), record.workspace, id)
    };
    sessions.jobs.register(record).unwrap();
    let opened = OpenedSession {
        engine: Engine::Acp(Box::new(turns)),
        ..opened
    };
    insert(sessions, recorded(sessions, &job, opened))
}

/// How many messages in `session`'s file say `said`.
pub(super) async fn saved(session: &LoadedSession, said: &str) -> usize {
    let engine = session.engine.lock().await;
    let history = match engine.as_ref().unwrap() {
        Engine::Rho(runtime) => runtime.saved_file().unwrap().active_display_history(),
        Engine::Acp(turns) => turns.file().active_display_history(),
    };
    let says = |block: &SavedBlock| matches!(block, SavedBlock::Text(text) if text == said);
    history
        .unwrap()
        .into_iter()
        .filter(|row| matches!(&row.message, Message::User(blocks) if blocks.iter().any(says)))
        .count()
}

/// A session that takes daemon turns, as [`load`] loads one, opened but not
/// yet added, so a test can record what waits for its id before it loads.
pub(super) async fn opened_waking(sessions: &Sessions, root: &TempDir) -> LoadedSession {
    let provider = Arc::new(HangUntilCancel);
    opened(sessions, root, Load::Waking, provider, /*parent*/ None).await
}

/// A session as [`load`] loads one [`Load::Unsaved`], opened but not yet
/// added.
pub(super) async fn opened_unsaved(sessions: &Sessions, root: &TempDir) -> LoadedSession {
    let provider = Arc::new(HangUntilCancel);
    opened(
        sessions,
        root,
        Load::Unsaved,
        provider,
        /*parent*/ None,
    )
    .await
}

/// A session loaded in `sessions` as [`load`] loads one, which works in
/// `workspace` as given (canonical, as `Workspace::parse` records one), as
/// its job records.
pub(super) async fn load_in(
    sessions: &Sessions,
    root: &TempDir,
    load: Load,
    workspace: PathBuf,
) -> Arc<LoadedSession> {
    let provider = Arc::new(HangUntilCancel);
    let (record, opened) = opened_unadded(sessions, root, load, provider, /*parent*/ None).await;
    let job = record.id.clone();
    sessions
        .jobs
        .register(JobRecord {
            workspace: workspace.clone(),
            ..record
        })
        .unwrap();
    let session = LoadedSession {
        workspace,
        ..recorded(sessions, &job, opened)
    };
    insert(sessions, session)
}

/// Adds `session` to `sessions`' loaded sessions, as the daemon adds one,
/// without the watchers it starts.
pub(super) fn insert(sessions: &Sessions, session: LoadedSession) -> Arc<LoadedSession> {
    let session = Arc::new(session);
    sessions
        .loaded()
        .insert(session.id.clone(), Arc::clone(&session));
    session
}

pub(super) async fn opened(
    sessions: &Sessions,
    root: &TempDir,
    load: Load,
    provider: Arc<dyn ModelProvider>,
    parent: Option<&JobId>,
) -> LoadedSession {
    let (record, opened) = opened_unadded(sessions, root, load, provider, parent).await;
    let job = record.id.clone();
    sessions.jobs.register(record).unwrap();
    match load {
        Load::Busy => {
            sessions
                .jobs
                .start_turn(
                    &job,
                    TurnRecord::starting(/*key*/ None),
                    rho_sessions::caller_context::CallerContext::ROOT,
                )
                .unwrap();
        }
        Load::Saved
        | Load::Waking
        | Load::WakingInOwnWorktree
        | Load::InOwnWorktree
        | Load::Unsaved
        | Load::Reporting
        | Load::ReportingInOwnWorktree
        | Load::Asking => {}
    }
    recorded(sessions, &job, opened)
}

/// `opened` as a loaded session of `sessions` on `job`, which its registry
/// already records, and which keeps what it opened with, as the daemon's
/// `add` has it.
pub(super) fn recorded(sessions: &Sessions, job: &JobId, opened: OpenedSession) -> LoadedSession {
    let mut session = LoadedSession::new(
        &sessions.jobs.get(job).unwrap(),
        Arc::clone(&sessions.jobs),
        opened,
        /*auths*/ &[],
        &sessions.wakes,
        &sessions.settings,
    );
    session.queue = sessions.queues.of(&session.id, session.persistence);
    sessions.jobs.set_opening(job, SavedOpening::of(&session));
    session
}

/// A session opened as [`load`] opens one, with the job record it runs
/// on, neither recorded nor added, as the daemon's `add` takes them.
pub(super) async fn opened_unadded(
    sessions: &Sessions,
    root: &TempDir,
    load: Load,
    provider: Arc<dyn ModelProvider>,
    parent: Option<&JobId>,
) -> (JobRecord, OpenedSession) {
    let config = Config::with_test_model();
    let sdk = rho_sdk::Rho::builder()
        .provider_shared(Arc::clone(&provider))
        .build()
        .unwrap();
    let runtime = match load {
        Load::Saved | Load::InOwnWorktree | Load::Busy => {
            let questions = QuestionSupport::Unavailable;
            unattended_runtime_on(root.path(), &config, questions, sdk, provider).await
        }
        Load::Waking | Load::WakingInOwnWorktree => {
            let inbox =
                |id: &rho_sdk::SessionId| Some(sessions.pull_requests.inbox(id, root.path()));
            idle_woken_runtime_on(root.path(), &config, sdk, provider, inbox).await
        }
        Load::Unsaved => unsaved_unattended_runtime_on(root.path(), &config, sdk, provider).await,
        Load::Reporting | Load::ReportingInOwnWorktree => {
            reporting_runtime_on(root.path(), &config, sdk, provider).await
        }
        Load::Asking => {
            let runtime = reporting_runtime_on(root.path(), &config, sdk, provider).await;
            let questions = runtime
                .self_questions()
                .expect("a reporting session's questions");
            let form = rho_sessions::tools::questionnaire_tool::form(
                serde_json::json!({"questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}]}),
            )
            .expect("a form");
            questions.ask(form);
            runtime
        }
    };
    let id = runtime.session_id().clone();
    let idle_wake = match load {
        Load::Waking | Load::WakingInOwnWorktree => wire::IdleWake::Turn,
        Load::Saved
        | Load::InOwnWorktree
        | Load::Busy
        | Load::Unsaved
        | Load::Reporting
        | Load::ReportingInOwnWorktree
        | Load::Asking => wire::IdleWake::Never,
    };
    let mut record = JobRecord {
        parent: parent.cloned(),
        ..JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), id)
    };
    match load {
        Load::WakingInOwnWorktree | Load::InOwnWorktree | Load::ReportingInOwnWorktree => {
            record.worktree = Some(wire::SessionWorktree {
                branch: "feature".into(),
                path: root.path().to_owned(),
                origin: root.path().to_owned(),
            });
        }
        Load::Saved
        | Load::Waking
        | Load::Busy
        | Load::Unsaved
        | Load::Reporting
        | Load::Asking => {}
    }
    (
        record,
        OpenedSession {
            freshness: super::Freshness::New,
            local_starter: parent
                .and_then(|job| sessions.jobs.runs_under(job))
                .map(|owner| super::choices::LocalStarter::New(owner.session)),
            engine: super::engine::Engine::Rho(Box::new(runtime)),
            config,
            global: Arc::new(Config::with_test_model()),
            environment: SessionEnvironment::default(),
            setup: wire::SessionSetup {
                idle_wake,
                ..Default::default()
            },
            rho_only: super::agent_fit::RhoOnly::NOTHING,
            owner: None,
            held_context: Default::default(),
            browser: None,
            model_slot: Arc::default(),
        },
    )
}

/// Bounds each wait on the daemon's own tasks; never the way a test syncs.
pub(super) const TEST_BUDGET: Duration = Duration::from_secs(10);

/// Runs the daemon's tasks until `done` holds. Nothing announces some of
/// what tests wait for, as an idle watcher's give-up, but what the session
/// publishes, so this looks again after each yield; [`TEST_BUDGET`] bounds
/// a hang.
pub(super) async fn until(done: impl Fn() -> bool, what: &str) {
    let wait = async {
        while !done() {
            tokio::task::yield_now().await;
        }
    };
    timeout(TEST_BUDGET, wait)
        .await
        .unwrap_or_else(|_| panic!("{what}"));
}

/// What a session's clients heard of its activity and its turns, each
/// change once.
#[derive(Debug, PartialEq)]
pub(super) enum Seen {
    Activity(wire::SessionActivity),
    TurnRunning,
    TurnEnded,
}

pub(super) fn seen(session: &LoadedSession) -> Vec<Seen> {
    let mut seen: Vec<Seen> = session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::Activity { state } => Some(Seen::Activity(state)),
            wire::SessionEvent::State { state, .. } if state.in_progress() => {
                Some(Seen::TurnRunning)
            }
            wire::SessionEvent::State { .. } => Some(Seen::TurnEnded),
            _ => None,
        })
        .collect();
    seen.dedup();
    seen
}

/// Runs `git args` in `dir`, isolated from the caller's repository and
/// config.
pub(super) fn git(dir: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    for name in rho_git::git::LOCATION_ENV {
        command.env_remove(name);
    }
    let output = command
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=rho", "-c", "user.email=rho@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// How many prompts `session`'s clients were shown.
pub(super) fn prompts_shown(session: &LoadedSession) -> usize {
    session
        .feed
        .buffered_for_tests()
        .iter()
        .filter(|event| matches!(event, wire::SessionEvent::UserMessage { .. }))
        .count()
}

/// The prompts clients of `session` were shown, in order.
pub(super) fn shown(session: &LoadedSession) -> Vec<String> {
    let events = session.feed.buffered_for_tests().into_iter();
    events
        .filter_map(|event| match event {
            wire::SessionEvent::UserMessage { content, .. } => content.into_iter().next(),
            _ => None,
        })
        .filter_map(|block| match block {
            wire::ContentBlock::Text { text } => Some(text),
            _ => None,
        })
        .collect()
}

/// Every file under `dir` by its path there, with what it holds, or where
/// a symlink leads; `.git` folders of repositories inside it too.
pub(super) fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(at) = pending.pop() {
        for entry in std::fs::read_dir(&at).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            let inside = entry.path().strip_prefix(dir).unwrap().to_owned();
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_symlink() {
                let target = std::fs::read_link(entry.path()).unwrap();
                files.insert(inside, target.into_os_string().into_encoded_bytes());
            } else {
                files.insert(inside, std::fs::read(entry.path()).unwrap());
            }
        }
    }
    files
}

/// Prompts `to` as session `from`'s `sessions` tool does: under a grant one
/// level down, naming `from`. Returns once the turn began; the provider
/// never answers, so it runs on.
pub(super) async fn prompt_from(sessions: &Sessions, from: &LoadedSession, to: &LoadedSession) {
    let grant = CallerContext {
        depth: 1,
        scope: Scope {
            access: Access::Write,
            workspaces: Workspaces::Any,
            origin: None,
            max_mode: None,
        },
    };
    let mut query = wire::SessionPromptQuery::from(wire::SessionPromptParams {
        author: wire::PromptAuthor::Person,
        session: session_to_wire(to.id.clone()),
        content: vec![wire::ContentBlock::Text {
            text: "hello".into(),
        }],
        timeout_ms: None,
        environment: std::iter::empty::<(String, String)>().collect(),
        idempotency_key: None,
        grant: Some(grant.into()),
    });
    query.from = Some(session_to_wire(from.id.clone()));
    timeout(TEST_BUDGET, sessions.prompt(query))
        .await
        .expect("the daemon answers the prompt")
        .expect("the prompt starts a turn");
}
