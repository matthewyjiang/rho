//! Re-executing the daemon in place (#1713), through the real binary: a
//! replaced executable is re-executed once the daemon is idle, never during
//! a turn, and the daemon keeps its pid, lock, and socket, so a client that
//! connects meanwhile waits for it; `rho daemon restart` interrupts the
//! turns under way, which continue once their clients attach again.

use std::{
    ffi::CString,
    fs,
    future::Future,
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{symlink, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{InstructionsFileGet, Replace, SessionAttach, SessionCancel, SessionNew, Status},
    AnswerStop, Client, ClientError, ClientHello, ClientInfo, Cursor, DaemonEnding, DaemonFeature,
    DaemonNotification, DaemonStoppingParams, DetachReason, ErrorCode, IdleWake,
    InstructionsFileGetParams, JobState, MessageOrigin, Notifications, PendingUpgrade,
    ReplaceParams, Replay, RhoNotice, SessionAttachParams, SessionAttachResponse,
    SessionCancelParams, SessionEvent, SessionId, SessionNewParams, SessionNewResponse,
    SessionSetup, StatusParams, TurnId, TurnOutcome,
};
use serde_json::json;
use tempfile::TempDir;
use tokio::net::UnixStream;

use super::{
    git_repo::init_repo,
    message_origins::replayed_user_messages,
    sessions::{settled_job, Sandbox, DEADLINE, REPLY},
};

/// `rho` installed at a path a test replaces, as an upgrade does: at first
/// a symlink to the binary under test.
pub(super) struct Install {
    pub(super) dir: TempDir,
    pub(super) path: PathBuf,
}

impl Install {
    pub(super) fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("rho");
        symlink(env!("CARGO_BIN_EXE_rho"), &path).unwrap();
        Self { dir, path }
    }

    /// Puts a new executable at the installed path, by a rename as an
    /// installer does: a script that runs the binary under test. A daemon
    /// it starts first waits until `gate`, a FIFO, is opened for writing,
    /// when given, so the test acts while the daemon re-executes.
    fn upgrade(&self, gate: Option<&Path>) {
        self.upgrade_to(env!("CARGO_PKG_VERSION"), gate);
    }

    /// [`Self::upgrade`] to an executable that says it is `version`.
    pub(super) fn upgrade_to(&self, version: &str, gate: Option<&Path>) {
        let wait = gate
            .map(|gate| {
                format!(
                    "if [ \"$1\" = daemon ]; then read _ < '{}'; fi\n",
                    gate.display()
                )
            })
            .unwrap_or_default();
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'rho {version}'; exit; fi\n{wait}exec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_rho")
        );
        let staged = self.dir.path().join("rho.new");
        rho_tui_pty::write_program(&staged, &script);
        fs::rename(&staged, &self.path).unwrap();
    }
}

/// Makes a FIFO at `path`: opening it blocks until the other end opens.
pub(super) fn fifo(path: PathBuf) -> PathBuf {
    let name = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `name` is a NUL-terminated path that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    path
}

/// Opens FIFO `gate` for writing once something opened it to read, and
/// writes a line, which lets that reader go on.
pub(super) async fn open_gate(sandbox: &Sandbox, gate: &Path) {
    let mut writer = held_reader(sandbox, gate).await;
    writer.write_all(b"go\n").unwrap();
}

/// Opens FIFO `gate` for writing once something opened it to read. That
/// reader gets what is written, up to where the file is dropped.
pub(super) async fn held_reader(sandbox: &Sandbox, gate: &Path) -> fs::File {
    // Without a reader, a non-blocking open fails at once with ENXIO.
    sandbox
        .poll_until("something to wait on the gate", async || {
            fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(gate)
                .ok()
        })
        .await
}

/// Everything the daemon sends on a connection until it closes it.
pub(super) async fn until_closed(notifications: &mut Notifications) -> Vec<DaemonNotification> {
    let mut heard = Vec::new();
    while let Some(notification) = tokio::time::timeout(DEADLINE, notifications.recv())
        .await
        .expect("the daemon closes the connection")
    {
        heard.push(notification);
    }
    heard
}

/// Everything the daemon sends on a connection until the session's job
/// reaches `state`.
async fn until_state(
    notifications: &mut Notifications,
    state: JobState,
) -> Vec<DaemonNotification> {
    let mut heard = Vec::new();
    loop {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon sends the session's next event")
            .expect("the connection stays open");
        let reached = matches!(
            &notification,
            DaemonNotification::SessionEvent(params)
                if matches!(params.event, SessionEvent::State { state: got, .. } if got == state)
        );
        heard.push(notification);
        if reached {
            return heard;
        }
    }
}

/// The last turn end among `heard`: the turn's id and its outcome.
fn turn_ended(heard: &[DaemonNotification]) -> Option<(TurnId, TurnOutcome)> {
    heard
        .iter()
        .rev()
        .find_map(|notification| match notification {
            DaemonNotification::SessionEvent(params) => match &params.event {
                SessionEvent::TurnEnded { turn, outcome } => Some((turn.clone(), outcome.clone())),
                _ => None,
            },
            _ => None,
        })
}

/// What `heard` holds after its first `replayed` session events, the
/// replay of the attach it followed: the session's live events, and any
/// other notification among them.
fn after_replay(heard: &[DaemonNotification], replayed: u64) -> &[DaemonNotification] {
    let replayed = usize::try_from(replayed).unwrap();
    let start = heard
        .iter()
        .enumerate()
        .filter(|(_, notification)| matches!(notification, DaemonNotification::SessionEvent(_)))
        .nth(replayed)
        .map_or(heard.len(), |(at, _)| at);
    &heard[start..]
}

/// A message a client following a session was shown outside the agent's
/// reply.
#[derive(Debug, PartialEq, Eq)]
enum Told {
    Notice,
    UserMessage,
}

/// The notices and user messages among `heard`, in order.
fn told(heard: &[DaemonNotification]) -> Vec<Told> {
    heard
        .iter()
        .filter_map(|notification| match notification {
            DaemonNotification::SessionEvent(params) => match &params.event {
                SessionEvent::Notice { .. } => Some(Told::Notice),
                SessionEvent::UserMessage { .. } => Some(Told::UserMessage),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// What a client following a session saw of its job: each state, and why
/// it was detached.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    State(JobState),
    Detached(DetachReason),
}

fn seen(heard: &[DaemonNotification]) -> Vec<Seen> {
    heard
        .iter()
        .filter_map(|notification| match notification {
            DaemonNotification::SessionEvent(params) => match &params.event {
                SessionEvent::State { state, .. } => Some(Seen::State(*state)),
                _ => None,
            },
            DaemonNotification::SessionDetached(params) => Some(Seen::Detached(params.reason)),
            _ => None,
        })
        .collect()
}

/// Where a client that heard `heard` after attaching as `attached` is in
/// the session's stream.
fn cursor(attached: &SessionAttachResponse, heard: &[DaemonNotification]) -> Option<Cursor> {
    heard
        .iter()
        .rev()
        .find_map(|notification| match notification {
            DaemonNotification::SessionEvent(params) => Some(Cursor {
                stream: attached.stream.clone(),
                seq: params.seq,
            }),
            _ => None,
        })
}

async fn attach(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    after: Option<Cursor>,
) -> SessionAttachResponse {
    attach_with(sandbox, client, session, after, SessionSetup::default()).await
}

/// [`attach`] with `setup`, which applies when the attach reopens the
/// session.
async fn attach_with(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    after: Option<Cursor>,
    setup: SessionSetup,
) -> SessionAttachResponse {
    client
        .request::<SessionAttach>(&SessionAttachParams {
            session: session.clone(),
            after,
            environment: sandbox.client_environment(),
            setup,
        })
        .await
        .unwrap()
}

/// A bash call that blocks until FIFO `gate`, in the workspace, opens.
pub(super) fn blocked_on(gate: &str) -> serde_json::Value {
    json!({
        "id": "blocked",
        "name": "bash",
        "arguments": {"command": format!("read _ < {gate}")},
    })
}

// Covers: a daemon whose executable is replaced during a turn reports the
// upgrade pending and waiting for that turn, lets the turn run to its end,
// and only then re-executes: a client following the session sees the turn
// complete before it is detached as restarting, and reattaching with its
// cursor reaches the same pid, which resets it to the completed turn.
// Owner: daemon upgrade in place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replaced_daemon_upgrades_only_once_the_running_turn_ends() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let install = Install::new();
    let (daemon, client) = sandbox
        .spawn_daemon(sandbox.rho_at(&install.path, "tool-call"), &[])
        .await;
    let session = sandbox.new_session(&client).await;
    let release = fifo(sandbox.workspace.join("release.fifo"));
    let (follower, mut notifications) = sandbox.connect_following().await;
    let attached = attach(&sandbox, &follower, &session, None).await;
    sandbox
        .prompt_tool_call(&client, &session, &blocked_on("release.fifo"))
        .await;

    install.upgrade(None);
    let pending = pending_upgrade(&sandbox, &client).await;
    open_gate(&sandbox, &release).await;
    let heard = until_closed(&mut notifications).await;
    // Waits while the daemon re-executes.
    let reconnected = sandbox.connect().await;
    let status = reconnected
        .request::<Status>(&StatusParams {})
        .await
        .unwrap();
    let reattached = attach(&sandbox, &reconnected, &session, cursor(&attached, &heard)).await;

    assert_eq!(
        (
            pending,
            seen(&heard),
            (status.pid, status.upgrade),
            (reattached.replay, reattached.state),
        ),
        (
            PendingUpgrade {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                waiting_for: 1,
            },
            vec![
                Seen::State(JobState::Running),
                Seen::State(JobState::Completed),
                Seen::Detached(DetachReason::Restarting),
            ],
            (daemon.id(), None),
            (Replay::Reset, JobState::Completed),
        ),
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Polls `rho/daemon/status` until the upgrade is pending, and returns it.
async fn pending_upgrade(sandbox: &Sandbox, client: &Client) -> PendingUpgrade {
    sandbox
        .poll_until("the upgrade to be pending", async || {
            client
                .request::<Status>(&StatusParams {})
                .await
                .unwrap()
                .upgrade
        })
        .await
}

/// Has each new worktree of the workspace, a repository now, wait in the
/// repository's own hook, until the FIFO in `dir` this returns is written to.
fn held_checkouts(sandbox: &Sandbox, dir: &Path) -> PathBuf {
    init_repo(&sandbox.workspace);
    let release = fifo(dir.join("checkout.fifo"));
    let hook = sandbox.workspace.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    rho_tui_pty::write_program(
        &hook,
        &format!("#!/bin/sh\nread _ < '{}'\n", release.display()),
    );
    release
}

/// Opens a session in a new worktree on `opener`, which it gives back with
/// the answer, so that the connection stays open.
fn open_in_worktree(
    sandbox: &Sandbox,
    opener: Client,
) -> tokio::task::JoinHandle<(Result<SessionNewResponse, ClientError>, Client)> {
    let params = SessionNewParams {
        cwd: sandbox.workspace.clone(),
        environment: sandbox.client_environment(),
        agent: None,
        setup: SessionSetup::default(),
        parent: None,
        grant: None,
        worktree: true,
    };
    tokio::spawn(async move { (opener.request::<SessionNew>(&params).await, opener) })
}

// Covers: a daemon whose executable is replaced while a session is still
// being opened, here one whose new worktree waits on the repository's own
// hook, counts that session as what the upgrade waits for, lets it open, and
// only then re-executes.
// Owner: daemon upgrade in place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upgrade_waits_for_a_session_being_opened() {
    let sandbox = Sandbox::new();
    let install = Install::new();
    let release = held_checkouts(&sandbox, install.dir.path());
    let (daemon, client) = sandbox
        .spawn_daemon(sandbox.rho_at(&install.path, "tool-call"), &[])
        .await;
    let (opener, mut notifications) = sandbox.connect_following().await;
    let opening = open_in_worktree(&sandbox, opener);
    let mut hook = held_reader(&sandbox, &release).await;

    install.upgrade(None);
    let pending = pending_upgrade(&sandbox, &client).await;
    hook.write_all(b"go\n").unwrap();
    drop(hook);
    let (opened, _opener) = opening.await.unwrap();
    until_closed(&mut notifications).await;
    // Waits while the daemon re-executes.
    let status = sandbox
        .connect()
        .await
        .request::<Status>(&StatusParams {})
        .await
        .unwrap();

    assert_eq!(
        (
            pending.waiting_for,
            opened.map(|opened| opened.worktree.is_some()).ok(),
            (status.pid, status.upgrade),
        ),
        (1, Some(true), (daemon.id(), None)),
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a replaced daemon with no turn under way still waits for a
// background process a session's turn started and outlived, which the
// restart would kill, and upgrades once it ended and its result was taken
// by the next prompt.
// Owner: daemon upgrade in place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upgrade_waits_for_a_sessions_background_work() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let install = Install::new();
    let (_daemon, client) = sandbox
        .spawn_daemon(sandbox.rho_at(&install.path, "tool-call"), &[])
        .await;
    let session = sandbox.new_session(&client).await;
    let release = fifo(sandbox.workspace.join("background.fifo"));
    let background = json!({
        "id": "background",
        "name": "process",
        "arguments": {
            "action": "start",
            "command": "touch started && read _ < background.fifo",
        },
    });
    sandbox
        .prompt_tool_call(&client, &session, &background)
        .await;
    sandbox
        .poll_until("the background process to start", async || {
            sandbox.workspace.join("started").exists().then_some(())
        })
        .await;
    // A turn waits for the processes it started, so only its cancel lets
    // one outlive it.
    client
        .request::<SessionCancel>(&SessionCancelParams {
            session: session.clone(),
        })
        .await
        .unwrap();
    let cancelled = settled_job(&sandbox, &client, &session).await.state;
    let (_watcher, mut notifications) = sandbox.connect_following().await;

    install.upgrade(None);
    let pending = pending_upgrade(&sandbox, &client).await;
    open_gate(&sandbox, &release).await;
    let prompted = sandbox.prompt(&client, &session).await;
    until_closed(&mut notifications).await;

    assert_eq!(
        (cancelled, pending.waiting_for, prompted),
        (JobState::Cancelled, 1, Ok(())),
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a replaced daemon waits while a client follows a session that
// has saved nothing yet, which a restarted daemon could not reopen for it,
// and upgrades once that client leaves.
// Owner: daemon upgrade in place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upgrade_waits_while_a_client_follows_an_unsaved_session() {
    let sandbox = Sandbox::new();
    let install = Install::new();
    let (_daemon, client) = sandbox
        .spawn_daemon(sandbox.rho_at(&install.path, "fixed"), &[])
        .await;
    let session = sandbox.new_session(&client).await;
    let (follower, _events) = sandbox.connect_following().await;
    attach(&sandbox, &follower, &session, None).await;
    let (_watcher, mut notifications) = sandbox.connect_following().await;

    install.upgrade(None);
    let pending = pending_upgrade(&sandbox, &client).await;
    drop(follower);
    until_closed(&mut notifications).await;

    assert_eq!(
        pending.waiting_for,
        1,
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an idle daemon whose executable is replaced re-executes it as the
// same process and keeps its socket: the connections it had are closed,
// each told last that the daemon upgrades to the replacement's version
// (#1995), even one that follows no session, and a client that connects
// while the new binary starts waits in the socket's backlog until that
// binary answers, instead of failing, with no upgrade left pending.
// Owner: daemon upgrade in place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_daemon_upgrades_in_place_while_a_new_client_waits() {
    let sandbox = Sandbox::new();
    let install = Install::new();
    let (daemon, _client) = sandbox
        .spawn_daemon(sandbox.rho_at(&install.path, "fixed"), &[])
        .await;
    let (before, mut notifications) = sandbox.connect_following().await;
    let gate = fifo(install.dir.path().join("gate"));

    install.upgrade(Some(&gate));
    let heard = until_closed(&mut notifications).await;
    // The new binary waits on the gate, so this connection lands in the
    // socket's backlog before anything can accept it.
    let stream = UnixStream::connect(sandbox.isolated.daemon_socket().unwrap())
        .await
        .expect("the restarting daemon keeps its socket");
    let waiting = tokio::spawn(Client::handshake(
        stream,
        ClientHello::command(ClientInfo {
            name: "daemon-upgrade-test".into(),
            version: "0".into(),
        }),
    ));
    open_gate(&sandbox, &gate).await;
    let (client, _, hello) = tokio::time::timeout(DEADLINE, waiting)
        .await
        .expect("the upgraded daemon answers the waiting client")
        .unwrap()
        .unwrap();
    let status = client.request::<Status>(&StatusParams {}).await.unwrap();

    assert_eq!(
        (
            before
                .daemon_features()
                .contains(&DaemonFeature::StoppingNotice),
            heard,
            hello.daemon.pid,
            status.upgrade,
        ),
        (
            true,
            // The replacement runs the binary under test.
            vec![DaemonNotification::DaemonStopping(
                DaemonStoppingParams::new(DaemonEnding::upgrade(env!("CARGO_PKG_VERSION")))
            )],
            daemon.id(),
            None,
        ),
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: `rho/daemon/replace`, which the commands that start another
// daemon in this one's place send, stops the daemon as a stop does, but
// tells even a client that follows no session that another daemon follows,
// not that it was stopped (#1995).
// Owner: daemon replace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replaced_daemon_tells_its_clients_and_exits() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let (_watcher, mut notifications) = sandbox.connect_following().await;

    client
        .request::<Replace>(&ReplaceParams::default())
        .await
        .unwrap();
    let heard = until_closed(&mut notifications).await;
    let exited = daemon.wait().unwrap();

    assert_eq!(
        (heard, exited.success()),
        (
            vec![DaemonNotification::DaemonStopping(
                DaemonStoppingParams::new(DaemonEnding::Replace)
            )],
            true,
        ),
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: `rho daemon restart` during turns re-executes the daemon as the
// same process: the client following a session is detached as restarting,
// then told last that the daemon restarts (#1995), and the job lists the
// turn interrupted until a client that takes the daemon's turns, as the TUI
// does, attaches again. That attach finds a new
// turn running, which continues the interrupted one, streams to that
// client, shown as the daemon's notice rather than a message the user
// sent, and completes with the model's answer; a later replay shows the
// note it began with as rho's, not the user's. The daemon's continuing
// turn runs with no limit, so it never continues a turn of a session opened
// to take no daemon turns, as `rho run --detach` opens one, nor a turn that
// had a time limit: such a session stays interrupted when the same client
// attaches.
// Owner: daemon restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_continues_the_interrupted_turn_once_its_client_attaches_again() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let (daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    // As the TUI opens and reopens its sessions.
    let taking_turns = || SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let session = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    let detached = sandbox.new_session(&client).await;
    let limited = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    fifo(sandbox.workspace.join("never.fifo"));
    let (follower, mut notifications) = sandbox.connect_following().await;
    let attached = attach(&sandbox, &follower, &session, None).await;
    let blocked = blocked_on("never.fifo");
    sandbox.prompt_tool_call(&client, &session, &blocked).await;
    sandbox.prompt_tool_call(&client, &detached, &blocked).await;
    sandbox
        .prompt_tool_call_limited(&client, &limited, &blocked, 600_000)
        .await;

    let restarted = sandbox
        .rho("tool-call")
        .args(["daemon", "restart"])
        .status()
        .unwrap();
    let heard = until_closed(&mut notifications).await;
    let (follower, mut notifications) = sandbox.connect_following().await;
    let interrupted = settled_job(&sandbox, &follower, &session).await.state;
    // The setup applies, since each attach reopens its session.
    let other = sandbox.connect().await;
    let mut kept = Vec::new();
    for kept_session in [&detached, &limited] {
        let reattached = attach_with(&sandbox, &other, kept_session, None, taking_turns()).await;
        kept.push(reattached.state);
    }
    let after = cursor(&attached, &heard);
    let reattached = attach_with(&sandbox, &follower, &session, after, taking_turns()).await;
    let followed = until_state(&mut notifications, JobState::Completed).await;
    // The restarted daemon's stream is new, so the attach resets: it
    // replays the saved conversation first, the interrupted turn's prompt
    // among it. The continuing turn is what follows, live.
    let followed = after_replay(&followed, reattached.replay_events);
    let status = follower.request::<Status>(&StatusParams {}).await.unwrap();
    let (_reader, _, replayed) = replayed_user_messages(&sandbox, &session).await;
    let written_by: Vec<_> = replayed.into_iter().map(|(_, origin)| origin).collect();

    assert_eq!(
        (
            restarted.success(),
            seen(&heard).last(),
            heard.last(),
            interrupted,
            kept,
            reattached.state,
            told(followed),
            turn_ended(followed),
            status.pid,
            written_by,
        ),
        (
            true,
            Some(&Seen::Detached(DetachReason::Restarting)),
            Some(&DaemonNotification::DaemonStopping(
                DaemonStoppingParams::new(DaemonEnding::Restart)
            )),
            JobState::Interrupted,
            vec![JobState::Interrupted, JobState::Interrupted],
            JobState::Running,
            vec![Told::Notice],
            reattached.turn.clone().map(|turn| (
                turn,
                TurnOutcome::Answered {
                    text: REPLY.to_owned(),
                    stop: AnswerStop::EndTurn,
                }
            )),
            daemon.id(),
            vec![None, Some(MessageOrigin::rho(RhoNotice::Restart))],
        ),
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Asks for the user's instructions and leaves the daemon reading them, a
/// FIFO with nothing in it, on a blocking thread, as a slow disk would. The
/// read ends only once the returned writer drops. Also returns what the
/// daemon refuses the request with.
async fn stuck_read(
    sandbox: &Sandbox,
    client: Client,
) -> (impl Future<Output = Option<ErrorCode>>, fs::File) {
    let instructions = fifo(sandbox.isolated.rho_home().join("AGENTS.md"));
    let asked = tokio::spawn(async move {
        match client
            .request::<InstructionsFileGet>(&InstructionsFileGetParams::new())
            .await
        {
            Err(ClientError::Rpc { error, .. }) => error.error_code(),
            answer => panic!("expected a refusal: {answer:?}"),
        }
    });
    let writer = sandbox
        .poll_until("the daemon to read the instructions", async || {
            fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&instructions)
                .ok()
        })
        .await;
    fs::remove_file(instructions).unwrap();
    let refused = async {
        tokio::time::timeout(DEADLINE, asked)
            .await
            .expect("the stopping daemon answers the stuck read")
            .unwrap()
    };
    (refused, writer)
}

// Covers: a request that only reads, stuck on a thread nothing can cancel,
// holds neither `rho daemon restart`, which re-executes the daemon as the
// same process, nor the process of a daemon `rho daemon stop` stops. The
// client that asked is told the daemon is stopping, so it can ask the next.
// Owner: daemon restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stuck_read_holds_neither_a_restart_nor_a_stop() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let command = |ending: &str| {
        let mut command = sandbox.rho("fixed");
        command.args(["daemon", ending]);
        move || command.status().unwrap().success()
    };

    let (asked, _restart_reading) = stuck_read(&sandbox, client).await;
    let restarted = tokio::task::spawn_blocking(command("restart"));
    let refused_by_restart = asked.await;
    let restarted = restarted.await.unwrap();
    let client = sandbox.connect().await;
    let pid = client
        .request::<Status>(&StatusParams {})
        .await
        .unwrap()
        .pid;

    let (asked, _stop_reading) = stuck_read(&sandbox, client).await;
    let stopped = tokio::task::spawn_blocking(command("stop"));
    let refused_by_stop = asked.await;
    let stopped = stopped.await.unwrap();
    let exited = sandbox
        .poll_until("the stopped daemon's process to end", async || {
            daemon.try_wait().unwrap()
        })
        .await;

    assert_eq!(
        (
            (refused_by_restart, restarted, pid),
            (refused_by_stop, stopped, exited.success()),
        ),
        (
            (Some(ErrorCode::DaemonStopping), true, daemon.id()),
            (Some(ErrorCode::DaemonStopping), true, true),
        ),
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a title request stuck reading the credentials it signs in with,
// as while a keychain asks the user, keeps no stopped daemon's process
// alive: nobody asked for that read, so nothing else ends the wait.
// Owner: daemon stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_title_stuck_on_its_credentials_does_not_hold_a_stop() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let session = sandbox.new_session(&client).await;
    let held = sandbox.hold_credentials().await;

    sandbox.prompt(&client, &session).await.unwrap();
    sandbox.credentials_asked().await;
    let mut stop = sandbox.rho("fixed");
    stop.args(["daemon", "stop"]);
    tokio::task::spawn_blocking(move || stop.status().unwrap())
        .await
        .unwrap();
    let exited = sandbox
        .poll_until("the stopped daemon's process to end", async || {
            daemon.try_wait().unwrap()
        })
        .await;
    drop(held);

    let log = sandbox.isolated.daemon_log();
    assert!(
        exited.success() && log.contains("gave up naming a session"),
        "{exited}; daemon log:\n{log}"
    );
}

// Covers: a session being opened whose new worktree waits in a hook that
// never ends holds no `rho daemon restart`: its client is told the daemon is
// stopping, the daemon answers again as the same process, and nothing of the
// worktree is left.
// Owner: daemon restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_ends_a_session_being_opened() {
    let sandbox = Sandbox::new();
    let dir = TempDir::new().unwrap();
    let hangs = held_checkouts(&sandbox, dir.path());
    let (daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let opening = open_in_worktree(&sandbox, client);
    let _hook = held_reader(&sandbox, &hangs).await;

    let mut restart = sandbox.rho("fixed");
    restart.args(["daemon", "restart"]);
    let restarted = tokio::task::spawn_blocking(move || restart.status().unwrap().success());
    let (refused, _opener) = opening.await.unwrap();
    let restarted = restarted.await.unwrap();
    let status = sandbox
        .connect()
        .await
        .request::<Status>(&StatusParams {})
        .await
        .unwrap();

    let refused = match refused {
        Err(ClientError::Rpc { error, .. }) => error.error_code(),
        other => panic!("{other:?}"),
    };
    let left = fs::read_dir(sandbox.isolated.rho_home().join("worktrees"))
        .unwrap()
        .count();
    assert_eq!(
        (refused, restarted, status.pid, left),
        (Some(ErrorCode::DaemonStopping), true, daemon.id(), 0),
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
