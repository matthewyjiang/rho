//! The session catalog over the daemon's socket (`rho/session/list`,
//! `rho/session/list_detailed`, `rho/session/rename`, `rho/session/mark`,
//! `rho/session/delete`), through the real binary: a list holds every
//! workspace's sessions or one workspace's, a detailed list names each
//! session's agent and the session that started it, a rename reaches
//! attached clients and the list, a mark does too and outlives the daemon,
//! and a delete detaches a loaded session's clients and removes it, removes
//! one the daemon has not loaded, but never runs under a running turn
//! (#1670, #1667). Paging itself is the session catalog's, covered in its
//! unit tests.

use std::{
    collections::HashSet,
    num::NonZeroU32,
    path::{Path, PathBuf},
    time::Duration,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        JobList, Method, SessionAttach, SessionCancel, SessionDelete, SessionList,
        SessionListDetailed, SessionMarkMethod, SessionNew, SessionPlace, SessionRename,
        SessionSearch,
    },
    Client, ClientError, DaemonNotification, DetachReason, ErrorCode, JobKind, JobListParams,
    NewSessionMark, Notifications, Place, RpcError, SessionAttachParams, SessionCancelParams,
    SessionDeleteParams, SessionDetachedParams, SessionEvent, SessionId, SessionListParams,
    SessionListResponse, SessionMark, SessionMarkParams, SessionMarkResponse, SessionNewParams,
    SessionPlaceParams, SessionPlaceResponse, SessionRenameParams, SessionRenameResponse,
    SessionSearchParams, SessionSetup, SessionSummary,
};

use super::sessions::{
    blue, first_request, settled_job, Follower, Sandbox, ARCHIVIST_AGENT, DEADLINE, UNLOAD_SOON,
};

/// Sends `M` with `params`; its result, or the error the daemon answered.
async fn call<M: Method>(client: &Client, params: &M::Params) -> Result<M::Result, RpcError> {
    client
        .request::<M>(params)
        .await
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => error,
            error => panic!("{} failed outside the protocol: {error}", M::NAME),
        })
}

/// Lists the sessions `params` asks for.
async fn list(client: &Client, params: SessionListParams) -> SessionListResponse {
    call::<SessionList>(client, &params).await.unwrap()
}

/// Opens a session in `cwd`, which saves nothing until its first prompt.
async fn open_session(sandbox: &Sandbox, client: &Client, cwd: PathBuf) -> SessionId {
    open_session_of(sandbox, client, cwd, /*parent*/ None).await
}

/// [`open_session`], started by session `parent`, if any.
async fn open_session_of(
    sandbox: &Sandbox,
    client: &Client,
    cwd: PathBuf,
    parent: Option<SessionId>,
) -> SessionId {
    call::<SessionNew>(
        client,
        &SessionNewParams {
            cwd,
            environment: sandbox.client_environment(),
            agent: None,
            setup: SessionSetup::default(),
            parent,
            grant: None,
            worktree: false,
        },
    )
    .await
    .unwrap()
    .session
}

/// Prompts `session` with "hello" and waits for the turn to end, so the
/// session is saved and listed.
async fn answer(sandbox: &Sandbox, client: &Client, session: &SessionId) {
    sandbox.prompt(client, session).await.unwrap();
    settled_job(sandbox, client, session).await;
}

/// A session opened in `cwd` and answered once.
async fn saved_session(sandbox: &Sandbox, client: &Client, cwd: PathBuf) -> SessionId {
    let session = open_session(sandbox, client, cwd).await;
    answer(sandbox, client, &session).await;
    session
}

/// What the list reports of a session the `fixed` fixture answered once,
/// saved in `cwd`. The save time is the daemon's to report;
/// [`without_time`] clears it.
fn prompted_once(session: &SessionId, cwd: &Path) -> SessionSummary {
    SessionSummary {
        session: session.clone(),
        cwd: cwd.to_path_buf(),
        added_dirs: Vec::new(),
        title: None,
        first_user_message: Some("hello".into()),
        last_user_message: Some("hello".into()),
        updated_at: 0,
    }
}

/// `sessions` with their save times cleared, for whole-object comparison.
fn without_time(sessions: &[SessionSummary]) -> Vec<SessionSummary> {
    sessions
        .iter()
        .cloned()
        .map(|summary| SessionSummary {
            updated_at: 0,
            ..summary
        })
        .collect()
}

/// The sessions the daemon lists the job of.
async fn sessions_with_jobs(client: &Client) -> HashSet<SessionId> {
    let listed = call::<JobList>(client, &JobListParams::default())
        .await
        .unwrap();
    let sessions = listed.jobs.into_iter().filter_map(|job| job.session);
    sessions.collect()
}

/// Attaches `session` on a connection of its own; the connection, kept
/// open so the attachment lasts, and its notifications.
async fn follow(sandbox: &Sandbox, session: &SessionId) -> (Client, Notifications) {
    let (client, notifications) = sandbox.connect_following().await;
    call::<SessionAttach>(
        &client,
        &SessionAttachParams {
            session: session.clone(),
            after: None,
            environment: sandbox.client_environment(),
            setup: SessionSetup::default(),
        },
    )
    .await
    .unwrap();
    (client, notifications)
}

/// A client that follows only the jobs.
async fn follow_jobs(sandbox: &Sandbox) -> (Client, Notifications) {
    let (client, heard) = sandbox.connect_following().await;
    let query = rho_protocol::JobListParams::following(rho_protocol::FinishedJobs::Include);
    call::<rho_protocol::methods::JobList>(&client, &query)
        .await
        .unwrap();
    (client, heard)
}

/// Waits until such a client hears that the list changed.
async fn list_changed(heard: &mut Notifications) {
    next_notification(heard, |notification| {
        matches!(notification, DaemonNotification::RemoteSessionsChanged(_)).then_some(())
    })
    .await;
}

/// Reads notifications until one satisfies `done`, and returns what it
/// found.
async fn next_notification<T>(
    notifications: &mut Notifications,
    mut done: impl FnMut(DaemonNotification) -> Option<T>,
) -> T {
    loop {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon sends the next notification")
            .expect("the connection stays open");
        if let Some(found) = done(notification) {
            return found;
        }
    }
}

// Covers: the list holds every workspace's saved sessions, or one
// workspace's when it names one; a `limit` cuts the page and its
// `next_cursor` says more follow; a page over the daemon's limit is refused
// naming that limit (#1670, #1667).
// Owner: daemon session catalog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_holds_every_workspace_or_one() {
    let sandbox = Sandbox::new();
    let other = sandbox.workspace.with_file_name("other-workspace");
    std::fs::create_dir_all(&other).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let first = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let elsewhere = saved_session(&sandbox, &client, other.clone()).await;
    let last = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;

    let all = list(&client, SessionListParams::default()).await;
    let mut listed = without_time(&all.sessions);
    listed.sort_by(|left, right| left.session.cmp(&right.session));
    let mut expected = vec![
        prompted_once(&first, &sandbox.workspace),
        prompted_once(&elsewhere, &other),
        prompted_once(&last, &sandbox.workspace),
    ];
    expected.sort_by(|left, right| left.session.cmp(&right.session));
    assert_eq!((listed, all.next_cursor.clone()), (expected, None));

    let page = list(
        &client,
        SessionListParams {
            limit: NonZeroU32::new(2),
            ..SessionListParams::default()
        },
    )
    .await;
    assert_eq!(
        (page.sessions, page.next_cursor.is_some()),
        (all.sessions[..2].to_vec(), true)
    );

    let one_workspace = list(
        &client,
        SessionListParams {
            cwd: Some(other.clone()),
            ..SessionListParams::default()
        },
    )
    .await;
    assert_eq!(
        (
            without_time(&one_workspace.sessions),
            one_workspace.next_cursor
        ),
        (vec![prompted_once(&elsewhere, &other)], None)
    );

    let too_many = call::<SessionList>(
        &client,
        &SessionListParams {
            limit: NonZeroU32::new(1001),
            ..SessionListParams::default()
        },
    )
    .await;
    assert_eq!(
        too_many,
        Err(RpcError::new(
            ErrorCode::InvalidParams,
            "limit 1001 is over the session list's page limit (MAX_PAGE_SIZE = 1000)",
        ))
    );
}

// Covers: an attached client that never hears a pinned session was moved, as
// its mark reads the same; a place left out of the list; and a place sent
// with another mark dropped without a word rather than refused.
// Owner: daemon session catalog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pin_takes_a_place_and_no_other_mark_does() {
    let sandbox = Sandbox::new();
    let (_daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let session = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let place = Place::since(1_792_133_980, session.as_str());
    let pin = SessionMarkParams::new(session.clone(), Some(NewSessionMark::Pinned));
    let pinned = call::<SessionMarkMethod>(&client, &pin).await.unwrap();
    let (_watcher, mut notifications) = follow(&sandbox, &session).await;

    let to_place = SessionMarkParams::pinned_at(session.clone(), place.clone());
    let moved = call::<SessionMarkMethod>(&client, &to_place).await.unwrap();
    let told = next_notification(&mut notifications, |notification| match notification {
        DaemonNotification::SessionEvent(params) => match params.event {
            SessionEvent::MarkChanged { mark } => Some(mark),
            _ => None,
        },
        notification => panic!("expected the session's events, got {notification:?}"),
    })
    .await;
    let mut refused = Vec::new();
    for mark in [Some(NewSessionMark::Kept), None] {
        let mut params = to_place.clone();
        params.mark = mark;
        let error = call::<SessionMarkMethod>(&client, &params).await.err();
        refused.push(error.and_then(|error| error.error_code()));
    }
    let listed = call::<SessionListDetailed>(&client, &SessionListParams::default())
        .await
        .unwrap();
    let listed: Vec<_> = (listed.sessions.into_iter())
        .map(|row| (row.mark, row.place))
        .collect();

    assert_eq!(
        (&moved.mark, &told, refused, listed),
        (
            &pinned.mark,
            &pinned.mark,
            vec![Some(ErrorCode::InvalidParams); 2],
            vec![(pinned.mark.clone(), Some(place))]
        )
    );
}

// Covers: a session the person moved back where it was, or anywhere else, by
// what isn't a move: a mark, one cleared, a turn, or a restart; one that is not
// pinned refused a place; an attached client that never hears of the move; a
// move that changes the mark; and a session listed as created at another time
// than it was, by which those never moved are ordered.
// Owner: daemon session catalog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moved_session_stays_at_its_place_until_it_is_moved() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let session = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let arranged = async |client: &Client| {
        let listed = call::<SessionListDetailed>(client, &SessionListParams::default())
            .await
            .unwrap();
        let [row] = <[_; 1]>::try_from(listed.sessions).expect("one session is listed");
        (row.place, row.created_at, row.mark)
    };
    let (unmoved, created_at, _) = arranged(&client).await;
    assert!(unmoved.is_none() && created_at.is_some(), "{created_at:?}");
    let place = |at| Place::since(at, session.as_str());
    let put = async |at| {
        let params = SessionPlaceParams::new(session.clone(), place(at));
        call::<SessionPlace>(&client, &params).await
    };

    let (watcher, mut notifications) = follow(&sandbox, &session).await;
    let moved = put(1_792_133_980).await;
    let told = next_notification(&mut notifications, |notification| match notification {
        DaemonNotification::SessionEvent(params) => match params.event {
            SessionEvent::MarkChanged { mark } => Some(mark),
            _ => None,
        },
        notification => panic!("expected the session's events, got {notification:?}"),
    })
    .await;
    assert_eq!((moved, told), (Ok(SessionPlaceResponse::default()), None));
    drop((watcher, notifications));

    let stays = (Some(place(1_792_133_980)), created_at);
    for mark in [
        Some(NewSessionMark::Done),
        // Far past any run of this test.
        Some(NewSessionMark::Snoozed {
            until: 4_102_444_800,
        }),
        Some(NewSessionMark::Kept),
        None,
        Some(NewSessionMark::Pinned),
        Some(NewSessionMark::Kept),
    ] {
        let params = SessionMarkParams::new(session.clone(), mark.clone());
        call::<SessionMarkMethod>(&client, &params).await.unwrap();
        let (place, created_at, _) = arranged(&client).await;
        assert_eq!((place, created_at), stays, "{mark:?}");
    }
    answer(&sandbox, &client, &session).await;
    let (place_after, created_after, kept) = arranged(&client).await;
    assert_eq!((place_after, created_after), stays, "a turn");

    put(1_792_133_990).await.unwrap();
    let again = (Some(place(1_792_133_990)), created_at, kept);
    assert_eq!(arranged(&client).await, again);
    drop(client);
    let stop = sandbox
        .rho("fixed")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("fixed").await;
    assert_eq!(arranged(&client).await, again);
}

/// Each session `rho/session/list_detailed` lists, in every workspace: its
/// id, agent, and parent, in id order.
async fn agents_and_parents(
    client: &Client,
) -> Vec<(SessionId, Option<String>, Option<SessionId>)> {
    let mut rows: Vec<_> = call::<SessionListDetailed>(client, &SessionListParams::default())
        .await
        .unwrap()
        .sessions
        .into_iter()
        .map(|row| (row.summary.session, row.agent, row.parent))
        .collect();
    rows.sort();
    rows
}

// Covers: the detailed list names the agent each session was saved as,
// `default` for the default agent, and the session its `parent` resolves
// to: the one named, or, for a subagent run's session, which no list holds,
// the session whose turn runs the subagent; a `parent` no job of the daemon
// writes records none.
// Owner: daemon session catalog and `rho/session/new`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_detailed_list_names_agents_and_the_sessions_that_started_them() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let archivist = sandbox.isolated.home.join(".agents/agents/archivist.md");
    std::fs::create_dir_all(archivist.parent().unwrap()).unwrap();
    std::fs::write(&archivist, ARCHIVIST_AGENT).unwrap();
    // The fixture makes the call a prompt spells out as JSON, and answers
    // any other prompt.
    let client = sandbox.start_daemon("tool-call").await;
    let lead = sandbox.new_session(&client).await;
    let (mut following, _) = Follower::attach(&sandbox, &lead, Vec::new(), None).await;
    // The run's prompt is a call too: it asks its parent and waits, so the
    // run is under way when a session starts from its session.
    let ask = serde_json::json!({
        "id": "ask",
        "name": "questionnaire",
        "arguments": {
            "questions": [{
                "id": "color",
                "question": "Which color?",
                "choices": ["Red", "Blue"],
            }],
        },
    });
    let delegate = serde_json::json!({
        "id": "delegate",
        "name": "agent",
        "arguments": {"agent_id": "worker", "prompt": ask.to_string()},
    });
    sandbox.prompt_tool_call(&client, &lead, &delegate).await;
    following
        .read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
        .await;
    let request = first_request(&following.events).id;
    let run_session = sandbox
        .poll_until("the run's session", async || {
            let jobs = call::<JobList>(&client, &JobListParams::default())
                .await
                .unwrap();
            jobs.jobs
                .into_iter()
                .find(|job| job.kind == JobKind::Subagent && job.state.in_progress())?
                .session
        })
        .await;
    let start = async |agent: Option<&'static str>, parent: SessionId| {
        let session = call::<SessionNew>(
            &client,
            &SessionNewParams {
                cwd: sandbox.workspace.clone(),
                environment: sandbox.client_environment(),
                agent: agent.map(str::to_owned),
                setup: SessionSetup::default(),
                parent: Some(parent),
                grant: None,
                worktree: false,
            },
        )
        .await
        .unwrap()
        .session;
        answer(&sandbox, &client, &session).await;
        session
    };
    let archived = start(Some("archivist"), lead.clone()).await;
    let from_run = start(None, run_session).await;
    let unknown = start(None, SessionId::new("no-session-of-this-daemon")).await;
    super::sessions::answer(&client, &lead, request, blue())
        .await
        .unwrap();
    settled_job(&sandbox, &client, &lead).await;

    let default = Some("default".to_owned());
    let mut expected = vec![
        (lead.clone(), default.clone(), None),
        (archived, Some("archivist".to_owned()), Some(lead.clone())),
        (from_run, default.clone(), Some(lead)),
        (unknown, default, None),
    ];
    expected.sort();
    assert_eq!(
        agents_and_parents(&client).await,
        expected,
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );

    let list = async |limit| {
        let params = SessionListParams {
            limit: NonZeroU32::new(limit),
            ..SessionListParams::default()
        };
        call::<SessionListDetailed>(&client, &params).await.unwrap()
    };
    let all = list(100).await;
    let last_main = all.sessions.iter().rposition(|row| row.parent.is_none());
    // Two have no parent, so the page before the last of them is not empty.
    let (newest, later) = all.sessions.split_at(last_main.unwrap());
    let first = list(newest.len() as u32).await;
    assert_eq!((all.top, first.sessions), (vec![], newest.to_vec()));
    assert_eq!(first.top, later[..1]);
}

// Covers: a rename saves the trimmed title, which an attached client
// receives as `title_changed`, the list reports and a client that follows
// only the jobs is told to read; a blank title, one
// with a control character, and one over the store's budget are refused,
// naming why (#1667).
// Owner: daemon session catalog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_reaches_attached_clients_and_the_list() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let session = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let (_watcher, mut notifications) = follow(&sandbox, &session).await;
    let (_viewer, mut heard) = follow_jobs(&sandbox).await;
    let rename = |title: String| {
        let params = SessionRenameParams {
            session: session.clone(),
            title,
        };
        let client = &client;
        async move { call::<SessionRename>(client, &params).await }
    };

    let refused = vec![
        rename(" \n ".into()).await,
        rename("Release\u{1b}[2J notes".into()).await,
        rename("t".repeat(501)).await,
    ];
    rename("  Release notes \n".into()).await.unwrap();
    list_changed(&mut heard).await;

    let told = next_notification(&mut notifications, |notification| match notification {
        DaemonNotification::SessionEvent(params) => match params.event {
            SessionEvent::TitleChanged { title } => Some((params.session, title)),
            _ => None,
        },
        notification => panic!("expected the session's events, got {notification:?}"),
    })
    .await;
    let listed = list(&client, SessionListParams::default()).await;
    let invalid = |message: &str| -> Result<SessionRenameResponse, RpcError> {
        Err(RpcError::new(ErrorCode::InvalidParams, message))
    };
    assert_eq!(
        (refused, told, without_time(&listed.sessions)),
        (
            vec![
                invalid("title must not be empty"),
                invalid("title must not contain control characters, but has '\\u{1b}'"),
                invalid(
                    "title is 501 characters, over the session title budget (MAX_TITLE_CHARS = 500)"
                ),
            ],
            (session.clone(), "Release notes".to_owned()),
            vec![SessionSummary {
                title: Some("Release notes".into()),
                ..prompted_once(&session, &sandbox.workspace)
            }],
        )
    );
}

// Covers: `rho sessions rename` has the daemon that runs tell its clients the
// title it saved: those attached to the session, and those that follow only the
// jobs, also of a session the daemon has unloaded.
// Owner: what the daemon keeps of a session, over `rho sessions rename`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_on_the_command_line_reaches_the_daemons_clients() {
    let sandbox = Sandbox::new();
    let (_daemon, client) = sandbox
        .spawn_daemon(sandbox.rho("fixed"), &UNLOAD_SOON)
        .await;
    let unloaded = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    sandbox.wait_unloaded(&unloaded, /*times*/ 1).await;
    let open = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let (_watcher, mut notifications) = follow(&sandbox, &open).await;
    let (_viewer, mut heard) = follow_jobs(&sandbox).await;

    for (session, title) in [(&open, "Release notes"), (&unloaded, "Old notes")] {
        let mut rename = sandbox.rho("fixed");
        rename.args(["sessions", "rename", session.as_str(), title]);
        assert!(rename.status().unwrap().success());
        list_changed(&mut heard).await;
    }

    let told = next_notification(&mut notifications, |notification| match notification {
        DaemonNotification::SessionEvent(params) => match params.event {
            SessionEvent::TitleChanged { title } => Some((params.session, title)),
            _ => None,
        },
        notification => panic!("expected the session's events, got {notification:?}"),
    })
    .await;
    let jobs = call::<JobList>(&client, &JobListParams::default())
        .await
        .unwrap()
        .jobs;
    let titles: HashSet<_> = jobs
        .into_iter()
        .filter_map(|job| Some((job.session?, job.title?)))
        .collect();
    assert_eq!(
        (told, titles),
        (
            (open.clone(), "Release notes".to_owned()),
            HashSet::from([
                (open, "Release notes".to_owned()),
                (unloaded, "Old notes".to_owned()),
            ]),
        )
    );
}

/// Each session `rho/session/list_detailed` lists, in every workspace, as
/// `rho/session/list` lists it, with its mark.
async fn marks(client: &Client) -> Vec<(SessionSummary, Option<SessionMark>)> {
    call::<SessionListDetailed>(client, &SessionListParams::default())
        .await
        .unwrap()
        .sessions
        .into_iter()
        .map(|row| (row.summary, row.mark))
        .collect()
}

// Covers: a session running in-process has no job in the daemon, but can
// still put away the worker it started there. No other session can.
// Owner: daemon session catalog over the socket.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_starter_without_a_daemon_job_can_mark_its_worker_done() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let starter = SessionId::new("in-process");
    let session = open_session_of(
        &sandbox,
        &client,
        sandbox.workspace.clone(),
        Some(starter.clone()),
    )
    .await;
    answer(&sandbox, &client, &session).await;
    let done = async |by| {
        let params = SessionMarkParams::new(session.clone(), Some(NewSessionMark::DoneBy { by }));
        call::<SessionMarkMethod>(&client, &params).await
    };
    assert_eq!(
        done(SessionId::new("another"))
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::InvalidParams)
    );
    assert!(matches!(
        done(starter).await.unwrap().mark,
        Some(SessionMark::Done { .. })
    ));
}

// Covers: a mark set over the socket is saved with the session: the
// daemon stamps its time and answers with it, an attached client hears it
// as `mark_changed`, and the detailed list reports it beside an
// `updated_at` the mark did not move; a daemon started later still lists
// it, and clears it on a session it has not loaded, which a client that
// follows only the jobs hears, as it does a rename and a delete; a deleted
// session has no mark to set.
// Owner: daemon session catalog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mark_reaches_attached_clients_and_the_list_and_outlives_the_daemon() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let session = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let deleted = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let mark = async |client: &Client, session: &SessionId, mark: Option<NewSessionMark>| {
        let params = SessionMarkParams::new(session.clone(), mark);
        call::<SessionMarkMethod>(client, &params).await
    };
    // Far past any run of this test.
    let snooze = NewSessionMark::Snoozed {
        until: 4_102_444_800,
    };
    let snoozed = Some(SessionMark::Snoozed {
        until: 4_102_444_800,
    });

    let delete = SessionDeleteParams {
        session: deleted.clone(),
        unless_attached: false,
        work: rho_protocol::DeleteWork::Refuse,
    };
    call::<SessionDelete>(&client, &delete).await.unwrap();
    let after_delete = mark(&client, &deleted, Some(NewSessionMark::Done)).await;
    let unmarked = marks(&client).await;
    let (watcher, mut notifications) = follow(&sandbox, &session).await;
    let pinned = mark(&client, &session, Some(NewSessionMark::Pinned))
        .await
        .unwrap();
    let told = next_notification(&mut notifications, |notification| match notification {
        DaemonNotification::SessionEvent(params) => match params.event {
            SessionEvent::MarkChanged { mark } => Some((params.session, mark)),
            _ => None,
        },
        notification => panic!("expected the session's events, got {notification:?}"),
    })
    .await;
    let replaced = mark(&client, &session, Some(snooze)).await;
    let marked = marks(&client).await;

    drop((watcher, client));
    let stop = sandbox
        .rho("fixed")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let after_restart = marks(&client).await;
    let (_viewer, mut heard) = follow_jobs(&sandbox).await;
    let cleared = mark(&client, &session, None).await;
    list_changed(&mut heard).await;
    let after_clear = marks(&client).await;
    let rename = SessionRenameParams {
        session: session.clone(),
        title: "Release notes".into(),
    };
    call::<SessionRename>(&client, &rename).await.unwrap();
    list_changed(&mut heard).await;
    let delete = SessionDeleteParams {
        session: session.clone(),
        ..delete
    };
    call::<SessionDelete>(&client, &delete).await.unwrap();
    list_changed(&mut heard).await;

    let Some(SessionMark::Pinned { at }) = pinned.mark else {
        panic!("the session is pinned, not {:?}", pinned.mark);
    };
    let [(saved, None)] = unmarked.as_slice() else {
        panic!("one session is listed, unmarked, not {unmarked:?}");
    };
    let snoozed_session = vec![(saved.clone(), snoozed.clone())];
    assert_eq!(
        (
            without_time(std::slice::from_ref(saved)),
            after_delete,
            (at >= saved.updated_at, told),
            replaced,
            marked,
            after_restart,
            (cleared, after_clear),
        ),
        (
            vec![prompted_once(&session, &sandbox.workspace)],
            Err(RpcError::new(
                ErrorCode::SessionNotFound,
                format!("no session is saved under {deleted}"),
            )),
            (true, (session.clone(), pinned.mark)),
            Ok(SessionMarkResponse::new(snoozed)),
            snoozed_session.clone(),
            snoozed_session,
            (Ok(SessionMarkResponse::new(None)), unmarked.clone()),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a delete that asks to spare attached sessions refuses one a
// client follows, as in use, and deletes it once that client has left: a
// client deleting sessions it is not showing never takes another's (#1667).
// Owner: daemon session catalog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_can_spare_a_session_a_client_is_attached_to() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let session = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let params = SessionDeleteParams {
        session: session.clone(),
        unless_attached: true,
        work: rho_protocol::DeleteWork::Refuse,
    };

    let (watcher, _notifications) = follow(&sandbox, &session).await;
    let while_attached = call::<SessionDelete>(&client, &params)
        .await
        .map_err(|error| error.error_code());
    drop(watcher);
    // The daemon reads the watcher's close on its own task.
    let after_it_left = tokio::time::timeout(DEADLINE, async {
        loop {
            match call::<SessionDelete>(&client, &params).await {
                Err(error) if error.error_code() == Some(ErrorCode::SessionInUse) => {
                    tokio::task::yield_now().await;
                }
                answer => break answer.map_err(|error| error.error_code()),
            }
        }
    })
    .await
    .expect("the daemon noticed the watcher leave");

    assert_eq!(
        (while_attached, after_it_left),
        (
            Err(Some(ErrorCode::SessionInUse)),
            Ok(rho_protocol::SessionDeleteResponse {})
        )
    );
}

// Covers: deleting an idle session the daemon has loaded detaches its
// attached client as `deleted`, drops it and its job from the lists, and
// leaves nothing to reattach, while the session it started stays in both
// (#1670, #1667).
// Owner: daemon session catalog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_detaches_a_loaded_sessions_clients_and_removes_it() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let deleted = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let cwd = sandbox.workspace.clone();
    let kept = open_session_of(&sandbox, &client, cwd, Some(deleted.clone())).await;
    answer(&sandbox, &client, &kept).await;
    let (_watcher, mut notifications) = follow(&sandbox, &deleted).await;

    call::<SessionDelete>(
        &client,
        &SessionDeleteParams {
            session: deleted.clone(),
            unless_attached: false,
            work: rho_protocol::DeleteWork::Refuse,
        },
    )
    .await
    .unwrap();

    let detached = next_notification(&mut notifications, |notification| match notification {
        DaemonNotification::SessionEvent(_) => None,
        DaemonNotification::SessionDetached(params) => Some(params),
        notification => panic!("expected the session's notifications, got {notification:?}"),
    })
    .await;
    let listed = list(&client, SessionListParams::default()).await;
    let jobs = sessions_with_jobs(&client).await;
    let reattached = call::<SessionAttach>(
        &client,
        &SessionAttachParams {
            session: deleted.clone(),
            after: None,
            environment: sandbox.client_environment(),
            setup: SessionSetup::default(),
        },
    )
    .await
    .map(|_| ());
    assert_eq!(
        (detached, without_time(&listed.sessions), jobs, reattached),
        (
            SessionDetachedParams {
                session: deleted.clone(),
                reason: DetachReason::Deleted,
            },
            vec![prompted_once(&kept, &sandbox.workspace)],
            HashSet::from([kept]),
            Err(RpcError::new(
                ErrorCode::SessionNotFound,
                format!("no session is saved under {deleted}"),
            )),
        )
    );
}

// Covers: a session the daemon has not loaded, here one it unloaded while
// idle, is deleted from its saved files and leaves the list; deleting it
// again finds nothing saved (#1670, #1667).
// Owner: daemon session catalog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_removes_a_session_the_daemon_has_not_loaded() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let session = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    sandbox.wait_unloaded(&session, /*times*/ 1).await;
    let delete = || {
        let params = SessionDeleteParams {
            session: session.clone(),
            unless_attached: false,
            work: rho_protocol::DeleteWork::Refuse,
        };
        let client = &client;
        async move { call::<SessionDelete>(client, &params).await }
    };

    let deleted = delete().await.map(|_| ());
    let listed = list(&client, SessionListParams::default()).await;
    let again = delete().await.map(|_| ());

    assert_eq!(
        (deleted, listed.sessions, again),
        (
            Ok(()),
            Vec::new(),
            Err(RpcError::new(
                ErrorCode::SessionNotFound,
                format!("no session is saved under {session}"),
            )),
        )
    );
}

// Covers: a session whose turn is under way refuses a delete, so a client
// learns to cancel first rather than the turn losing its file mid-write
// (#1667).
// Owner: daemon session catalog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_is_refused_while_the_turn_runs() {
    let sandbox = Sandbox::new();
    // The fixture holds the turn until it is cancelled.
    let client = sandbox.start_daemon("delay").await;
    let session = sandbox.new_session(&client).await;
    sandbox.prompt(&client, &session).await.unwrap();

    let refused = call::<SessionDelete>(
        &client,
        &SessionDeleteParams {
            session: session.clone(),
            unless_attached: false,
            work: rho_protocol::DeleteWork::Refuse,
        },
    )
    .await;

    assert_eq!(
        refused,
        Err(RpcError::new(
            ErrorCode::SessionBusy,
            "the session has a turn in progress; delete it once the turn ends",
        ))
    );
    call::<SessionCancel>(&client, &SessionCancelParams::new(session))
        .await
        .unwrap();
}

// Covers: `rho sessions rm` has the daemon that runs forget the session's
// job at once, and a daemon started after a session was deleted without one
// forgets its job; a session not deleted keeps its.
// Owner: what the daemon keeps of a session, over `rho sessions rm`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_removed_on_the_command_line_leaves_no_job() {
    // Under the minute after which the daemon looks by itself.
    const AT_ONCE: Duration = Duration::from_secs(30);
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox
        .spawn_daemon(sandbox.rho("fixed"), &UNLOAD_SOON)
        .await;
    let kept = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let removed = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let later = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    for session in [&removed, &later] {
        sandbox.wait_unloaded(session, /*times*/ 1).await;
    }
    let remove = |session: &SessionId| {
        let mut rm = sandbox.rho("fixed");
        rm.args(["sessions", "rm", "--yes", session.as_str()]);
        rm.status().unwrap().success()
    };

    assert!(remove(&removed));
    tokio::time::timeout(
        AT_ONCE,
        sandbox.poll_until("the daemon to forget the job", async || {
            let left = sessions_with_jobs(&client).await;
            (left == HashSet::from([kept.clone(), later.clone()])).then_some(())
        }),
    )
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the daemon forgets it only when it looks by itself; log:\n{}",
            sandbox.isolated.daemon_log()
        )
    });

    drop(client);
    let stop = sandbox
        .rho("fixed")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    assert!(remove(&later));
    let client = sandbox.start_daemon("fixed").await;
    sandbox
        .poll_until("the started daemon to forget the job", async || {
            let left = sessions_with_jobs(&client).await;
            (left == HashSet::from([kept.clone()])).then_some(())
        })
        .await;
}

// Covers: a session whose row could not be written is listed, or found, once the
// next list, or search, had the look at every session's file start again, before
// it is due.
// Owner: the daemon's session list and search over the socket.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_row_is_made_up_for_behind_the_next_list_or_search() {
    // Under the least rest between two looks.
    const BEFORE_IT_IS_DUE: Duration = Duration::from_secs(30);
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    #[derive(Clone, Copy, Debug)]
    enum Asks {
        List,
        Search,
    }
    let ids = async |asks: Asks| -> HashSet<SessionId> {
        match asks {
            Asks::List => {
                let page = list(&client, SessionListParams::default()).await;
                page.sessions.into_iter().map(|row| row.session).collect()
            }
            Asks::Search => {
                let hello = SessionSearchParams::new("hello", None, None, None);
                let page = call::<SessionSearch>(&client, &hello).await.unwrap();
                let hits = page.sessions.into_iter();
                hits.map(|hit| hit.session.summary.session).collect()
            }
        }
    };
    let first = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let mut saved = HashSet::from([first]);
    assert_eq!(ids(Asks::List).await, saved);

    let sessions = sandbox.isolated.rho_home().join("sessions");
    let index = rusqlite::Connection::open(sessions.join("index.sqlite3")).unwrap();
    let refuse = "create trigger refuse before insert on sessions
                      begin select raise(abort, 'refused'); end";
    for asks in [Asks::List, Asks::Search] {
        index.execute_batch(refuse).unwrap();
        saved.insert(saved_session(&sandbox, &client, sandbox.workspace.clone()).await);
        index.execute_batch("drop trigger refuse").unwrap();
        let made_up = sandbox.poll_until("the lost row to be written", async || {
            (ids(asks).await == saved).then_some(())
        });
        tokio::time::timeout(BEFORE_IT_IS_DUE, made_up)
            .await
            .unwrap_or_else(|_| panic!("{asks:?}, log:\n{}", sandbox.isolated.daemon_log()));
    }
}

// Covers: the pages Rho UI opens with, one, the rest and the first again, must
// not wait for the look at every session's file a daemon starts with, which goes
// on for minutes on a slow disk: here one session's transcript does not open. A
// page that waited would list that session too.
// Owner: the daemon's session list over the socket.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pages_answer_while_the_look_at_a_start_hangs() {
    use std::os::fd::AsRawFd;

    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let first = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    let second = saved_session(&sandbox, &client, sandbox.workspace.clone()).await;
    // Fills the index.
    list(&client, SessionListParams::default()).await;
    drop(client);
    let mut stop = sandbox.rho("fixed");
    assert!(stop.args(["daemon", "stop"]).status().unwrap().success());
    daemon.wait().unwrap();

    let copy = "0199aaaa-0000-7000-8000-000000000001";
    let folder = sandbox.session_dir(&first).unwrap();
    let text = std::fs::read_to_string(folder.join("session.jsonl")).unwrap();
    let folder = folder.with_file_name(format!("1_{copy}"));
    std::fs::create_dir(&folder).unwrap();
    let transcript = folder.join("session.jsonl");
    std::fs::write(&transcript, text.replace(first.as_str(), copy)).unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&transcript)
        .unwrap();
    // Every open of it now waits, for the kernel's `lease-break-time` at most.
    // SAFETY: neither call touches memory. The kernel tells a lease's holder of
    // an open with SIGIO, which would end this process.
    let leased = unsafe {
        libc::signal(libc::SIGIO, libc::SIG_IGN);
        libc::fcntl(held.as_raw_fd(), libc::F_SETLEASE, libc::F_WRLCK)
    };
    assert_eq!(leased, 0, "{}", std::io::Error::last_os_error());
    let client = sandbox.start_daemon("fixed").await;
    sandbox
        .poll_until("the look at the start to hang", async || {
            // SAFETY: as above. Names another kind once an open waits.
            let kind = unsafe { libc::fcntl(held.as_raw_fd(), libc::F_GETLEASE) };
            (kind != libc::F_WRLCK).then_some(())
        })
        .await;

    let mut listed = Vec::new();
    let mut cursor = None;
    for _ in 0..3 {
        let params = SessionListParams {
            cursor: cursor.take(),
            limit: NonZeroU32::new(1),
            ..Default::default()
        };
        let page = list(&client, params).await;
        listed.extend(page.sessions.into_iter().map(|row| row.session));
        cursor = page.next_cursor;
    }
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0], listed[2]);
    assert_eq!(HashSet::from_iter(listed), HashSet::from([first, second]));
}
