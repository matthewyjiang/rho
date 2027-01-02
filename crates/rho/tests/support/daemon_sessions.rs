//! Sessions the daemon hosts, through the real binary and its socket: a
//! turn outlives the client that started it, every way a turn can end early
//! is recorded on its job, and clients that attach, leave, and come back see
//! the same events.

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        JobList, SessionAnswer, SessionAttach, SessionCancel, SessionDetach, SessionHold,
        SessionNew, SessionOwned, SessionPrompt,
    },
    AgentRuntime, AnswerStop, ApprovalAsk, ApprovalSource, Ask, BackgroundItem, BackgroundWork,
    ChildRole, Client, ClientEnvironment, ClientError, ClientHello, ClientInfo, CompactionStatus,
    ContentBlock, Cursor, DaemonEnding, DaemonNotification, DaemonStoppingParams, DetachReason,
    ErrorCode, IdempotencyKey, InputAnswer, InputRequest, InputRequestId, JobId, JobKind,
    JobListParams, JobState, JobSummary, Notifications, Operation, OwnedAs, PastEnd, PathScope,
    Replay, Resolution, RpcError, Seq, SessionActivity, SessionAnswerParams, SessionAttachParams,
    SessionAttachResponse, SessionCancelParams, SessionDetachParams, SessionDetachedParams,
    SessionEvent, SessionEventParams, SessionHoldParams, SessionId, SessionNewParams,
    SessionOwnedParams, SessionPromptParams, SessionPromptResponse, SessionSetup, StreamId,
    SubagentRef, ToolCallId, ToolContent, ToolStatus, TurnError, TurnErrorKind, TurnId,
    TurnOutcome,
};
use rho_tui_pty::IsolatedHome;
use tokio::io::{AsyncBufReadExt, BufReader};

/// Failure bound for each wait on the daemon. Every turn here answers from
/// the fixture provider without network, and a daemon timer a test waits
/// on is shortened to seconds; this only stops a hung test.
pub(super) const DEADLINE: Duration = Duration::from_secs(60);

/// How often a wait polls the daemon's socket, process, or job list. The
/// daemon pushes nothing to clients yet (#1657), so polling is the only way
/// to see it change.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// `rho daemon run` flags for a test that waits on an idle unload: a session
/// sits idle one to two graces before the daemon unloads it, or discards it
/// when it saved nothing. Nothing holds a session between `rho/session/new`
/// returning and its first attach or prompt (#2447), so the grace must
/// outlast that gap, and a test holds a [`Follower`] across any later step
/// an unload must not split.
//
// Measured 12-10 with the daemon logging each new session's load-to-first-use
// gap, over the 34 tests that use it at `--test-threads 8`: 1,399 gaps across Linux
// (local), macOS and Windows (CI runners), max 298.5 ms (Windows; p99
// 47.6 ms there, 78.9 ms on macOS). 3 s is ten times the max. At 200 ms the
// Windows run lost a session to the discard (the gap CI flaked on).
pub(super) const UNLOAD_SOON: [&str; 2] = ["--unload-idle-after", "3s"];

/// The reply the fixture provider gives, which the test finds in the
/// session file.
pub(super) const REPLY: &str = "reply saved by the daemon session";

pub(super) const CLASSIFIER: &str = r#"[internal_agents.permission-classifier]
provider = "xai"
model = "grok-fixture"
auth = "xai-oauth"
"#;

const CONFIG: &str = r#"[model]
provider = "xai"
model = "grok-fixture"
auth = "xai-oauth"

[web_search]
mode = "off"
"#;

/// A one-node workflow whose agent replies from the fixture provider.
pub(super) const WORKFLOW: &str = r#"def build(inputs):
    return workflow(name = "daemon-run", nodes = [
        agent(
            name = "inspect",
            agent = "fixture",
            prompt = "inspect the workspace",
            access = "mutating",
            timeout_seconds = 600,
            max_output_bytes = 100000,
        ),
    ])

WORKFLOW = define(inputs = {}, build = build)
"#;

/// An agent a session is saved as, other than the default.
pub(super) const ARCHIVIST_AGENT: &str = "---
description: Fixture agent a session is saved as
---

Archive.
";

pub(super) const WORKFLOW_AGENT: &str = "---
description: Fixture agent for a daemon workflow run
---

Do the task.
";

/// An [`IsolatedHome`] with the fixture provider's config, whose daemon a
/// test starts itself or a client in it starts. Dropping it stops that
/// daemon, also while a test panics. Its clients should share one fixture
/// mode (see [`IsolatedHome`]).
pub(super) struct Sandbox {
    /// The sandbox's home, log, and socket: tests reach them only here.
    pub(super) isolated: IsolatedHome,
    /// The session's workspace, canonicalized as the daemon records it:
    /// on Windows, without the verbatim prefix.
    pub(super) workspace: PathBuf,
}

impl Sandbox {
    pub(super) fn new() -> Self {
        let isolated = IsolatedHome::new().unwrap();
        let workspace = plain_canonical(&isolated.workspace);
        let sandbox = Self {
            isolated,
            workspace,
        };
        // Named, so that no start waits for a mode the file may not hold yet.
        sandbox.set_permission_mode("bypass");
        sandbox
    }

    /// `config.toml` as the daemon names it in errors: under its canonical
    /// home, on Windows without the verbatim prefix.
    pub(super) fn shown_config_path(&self) -> PathBuf {
        plain_canonical(&self.isolated.config_path)
    }

    /// The workspace as a session's tools name it: resolved by the file
    /// system, which on Windows puts the verbatim prefix on it, in a daemon
    /// and out of one.
    pub(super) fn resolved_workspace(&self) -> PathBuf {
        self.workspace.canonicalize().unwrap()
    }

    /// `rho` in the workspace, in the sandbox, with the fixture provider in
    /// `mode`.
    pub(super) fn rho(&self, mode: &str) -> Command {
        self.rho_at(Path::new(env!("CARGO_BIN_EXE_rho")), mode)
    }

    /// [`Self::rho`], run from the executable at `program`.
    pub(super) fn rho_at(&self, program: &Path, mode: &str) -> Command {
        let mut command = self.isolated.command(program);
        command
            .current_dir(&self.workspace)
            .env("RHO_AUTOMATION_TEST_MODE", mode)
            .env("RHO_AUTOMATION_TEST_RESPONSE", REPLY)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Starts `rho daemon run` with the fixture in `mode` and connects to
    /// it once it answers. The sandbox stops the daemon when it drops.
    pub(super) async fn start_daemon(&self, mode: &str) -> Client {
        self.start_daemon_with(mode, &[]).await
    }

    /// Starts `rho daemon run` with `args` and the fixture in `mode`, and
    /// connects to it once it answers.
    pub(super) async fn start_daemon_with(&self, mode: &str, args: &[&str]) -> Client {
        self.spawn_daemon(self.rho(mode), args).await.1
    }

    /// [`Self::start_daemon`], with the TUI fixture answering the title
    /// agent, whose provider skips the automation fixture: it names a
    /// session "Fixture session title".
    pub(super) async fn start_titling_daemon(&self, mode: &str) -> Client {
        let mut command = self.rho(mode);
        command.env("RHO_TUI_TEST_MODE", "matrix");
        self.spawn_daemon(command, &[]).await.1
    }

    /// Runs `command daemon run args`, and connects once the daemon answers.
    ///
    /// The returned process is for a test that waits for the daemon's exit
    /// or kills it, and must then wait for it. Dropping it does neither:
    /// the sandbox stops the daemon when it drops, and reaps it.
    pub(super) async fn spawn_daemon(
        &self,
        mut command: Command,
        args: &[&str],
    ) -> (Child, Client) {
        // Outside every session's workspace, as a service manager starts it,
        // so nothing a session runs can lean on the daemon's own directory.
        command
            .current_dir(self.isolated.rho_home())
            .args(["daemon", "run"])
            .args(args);
        own_process_group(&mut command);
        let daemon = command.spawn().unwrap();
        // A daemon killed earlier left its socket file behind, so wait for
        // one that answers rather than one that exists.
        let client = self
            .poll_until("the daemon to answer", async || self.try_connect().await)
            .await
            .0;
        (daemon, client)
    }

    pub(super) async fn connect(&self) -> Client {
        self.connect_following().await.0
    }

    /// A connection and the session events the daemon sends on it.
    pub(super) async fn connect_following(&self) -> (Client, Notifications) {
        self.try_connect().await.expect("the daemon answers")
    }

    async fn try_connect(&self) -> Option<(Client, Notifications)> {
        self.try_connect_as(ClientHello::frontend(test_client()))
            .await
    }

    /// A connection whose client knows the setting that trusts projects'
    /// hooks, as the terminal's does; [`Self::connect`]'s does not, as
    /// clients before the setting.
    pub(super) async fn connect_knowing_hooks_setting(&self) -> Client {
        let stream = self.stream().await.expect("the daemon listens");
        let hello = ClientHello::frontend(test_client()).with_hooks_setting();
        Client::handshake(stream, hello)
            .await
            .expect("the daemon answers")
            .0
    }

    /// A connection that declares an agent's session control, as
    /// `rho mcp serve` and the `sessions` tool do.
    pub(super) async fn connect_as_agent(&self) -> Client {
        self.try_connect_as(ClientHello::agent(test_client()))
            .await
            .expect("the daemon answers")
            .0
    }

    /// A raw connection to the sandbox's daemon, before any hello; `None`
    /// while none listens.
    #[cfg(unix)]
    pub(super) async fn stream(&self) -> Option<tokio::net::UnixStream> {
        tokio::net::UnixStream::connect(self.isolated.daemon_socket()?)
            .await
            .ok()
    }

    /// A raw connection to the sandbox's daemon, before any hello; `None`
    /// while none listens. A pipe whose every instance is taken for a
    /// moment is tried again, as rho's own client does.
    #[cfg(windows)]
    pub(super) async fn stream(
        &self,
    ) -> Option<rho_protocol::CloseOnShutdown<tokio::net::windows::named_pipe::NamedPipeClient>>
    {
        // ERROR_PIPE_BUSY.
        const BUSY: i32 = 231;
        let socket = self.isolated.daemon_socket()?;
        let started = Instant::now();
        loop {
            match tokio::net::windows::named_pipe::ClientOptions::new().open(&socket) {
                // A pipe cannot close one direction alone, so a client that
                // is dropped must stop reading for the daemon to see it go.
                Ok(stream) => return Some(rho_protocol::CloseOnShutdown::new(stream)),
                Err(error)
                    if error.raw_os_error() == Some(BUSY) && started.elapsed() < DEADLINE =>
                {
                    // timing-ok: retry interval while the pipe is busy, behind the DEADLINE tripwire.
                    tokio::time::sleep(POLL_INTERVAL).await;
                }
                Err(_) => return None,
            }
        }
    }

    async fn try_connect_as(&self, hello: ClientHello) -> Option<(Client, Notifications)> {
        let stream = self.stream().await?;
        Client::handshake(stream, hello)
            .await
            .ok()
            .map(|(client, notifications, _)| (client, notifications))
    }

    /// Writes the fixture config with `permission_mode = "<mode>"`, which a
    /// daemon started after reads.
    pub(super) fn set_permission_mode(&self, mode: &str) {
        self.set_config(mode, "");
    }

    /// Writes the fixture config with `behavior.permission_mode = "<mode>"`
    /// and the TOML `tables` after it, which a daemon started after reads.
    /// Keys `tables` sets before any table header are `behavior` keys.
    pub(super) fn set_config(&self, mode: &str, tables: &str) {
        std::fs::write(
            &self.isolated.config_path,
            format!("{CONFIG}\n[behavior]\npermission_mode = \"{mode}\"\n\n{tables}"),
        )
        .unwrap();
    }

    /// Defines `on-rho`, an agent that names the config's model, so it runs
    /// on Rho's loop whatever runtime the session that starts it is on.
    pub(super) fn agent_on_rho(&self) {
        let agents = self.isolated.rho_home().join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(
            agents.join("on-rho.md"),
            "---\nid: on-rho\ndescription: Runs on Rho\nprovider: xai\nmodel: grok-fixture\nauth: xai-oauth\n---\nWork.\n",
        )
        .unwrap();
    }

    /// Holds up every read and save of the sandbox's credentials, as a
    /// keychain that asks the user does, until the returned file drops.
    #[cfg(unix)]
    pub(super) async fn hold_credentials(&self) -> std::fs::File {
        use std::os::unix::fs::PermissionsExt;
        // The one read of the credentials the daemon begins on its own.
        self.poll_until("the daemon to look for push's setup", async || {
            let log = self.isolated.daemon_log();
            log.contains("push notifications are off").then_some(())
        })
        .await;
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .open(self.credentials_lock())
            .unwrap();
        self.poll_until("the credentials to be free", async || {
            fs2::FileExt::try_lock_exclusive(&lock).ok()
        })
        .await;
        // What `credentials_asked` sees change.
        lock.set_permissions(std::fs::Permissions::from_mode(0o644))
            .unwrap();
        lock
    }

    /// Waits until a read or a save of the held credentials began: opening
    /// the lock file, before it waits for the lock, makes it private again.
    #[cfg(unix)]
    pub(super) async fn credentials_asked(&self) {
        use std::os::unix::fs::PermissionsExt;
        self.poll_until("the held credentials to be asked for", async || {
            let lock = std::fs::metadata(self.credentials_lock()).unwrap();
            (lock.permissions().mode() & 0o777 == 0o600).then_some(())
        })
        .await;
    }

    /// The file whose lock each read and save of the credentials takes.
    #[cfg(unix)]
    fn credentials_lock(&self) -> PathBuf {
        self.isolated.rho_home().join("credentials/secrets.lock")
    }

    /// Calls `attempt` every [`POLL_INTERVAL`] until it returns `Some`, and
    /// fails with the daemon log once [`DEADLINE`] passes.
    pub(super) async fn poll_until<T>(
        &self,
        what: &str,
        attempt: impl AsyncFnMut() -> Option<T>,
    ) -> T {
        self.poll_until_seeing(what, String::new, attempt).await
    }

    /// [`Self::poll_until`], whose failure also says what `seen` says the
    /// last attempt saw.
    pub(super) async fn poll_until_seeing<T>(
        &self,
        what: &str,
        seen: impl Fn() -> String,
        mut attempt: impl AsyncFnMut() -> Option<T>,
    ) -> T {
        let started = Instant::now();
        loop {
            if let Some(value) = attempt().await {
                return value;
            }
            // timing-ok: the tripwire deadline of the poll helper, failing loud with the daemon log.
            assert!(
                started.elapsed() < DEADLINE,
                "timed out after {DEADLINE:?} waiting for {what}{}; daemon log:\n{}",
                seen(),
                self.isolated.daemon_log()
            );
            // timing-ok: the poll interval inside the tripwire helper.
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Waits until the daemon's log records it unloading idle `session` for
    /// the `times`th time since it started.
    pub(super) async fn wait_unloaded(&self, session: &SessionId, times: usize) {
        self.poll_until("the daemon to unload the idle session", async || {
            let unloads = self
                .isolated
                .daemon_log()
                .lines()
                .filter(|line| {
                    line.contains("unloaded idle session") && line.contains(session.as_str())
                })
                .count();
            (unloads >= times).then_some(())
        })
        .await;
    }

    /// Opens a new session in the workspace.
    pub(super) async fn new_session(&self, client: &Client) -> SessionId {
        self.new_session_with_environment(client, self.client_environment())
            .await
    }

    /// Opens a new session in the workspace for a client with `environment`.
    pub(super) async fn new_session_with_environment(
        &self,
        client: &Client,
        environment: ClientEnvironment,
    ) -> SessionId {
        self.try_new_session(client, environment).await.unwrap()
    }

    /// Opens a new session in the workspace with `setup`.
    pub(super) async fn new_session_with_setup(
        &self,
        client: &Client,
        setup: SessionSetup,
    ) -> SessionId {
        self.try_new_session_with(client, self.client_environment(), setup)
            .await
            .unwrap()
    }

    /// [`Self::new_session_with_environment`]; the error that refused it.
    pub(super) async fn try_new_session(
        &self,
        client: &Client,
        environment: ClientEnvironment,
    ) -> Result<SessionId, RpcError> {
        self.try_new_session_with(client, environment, SessionSetup::default())
            .await
    }

    pub(super) fn new_session_params(&self, environment: ClientEnvironment) -> SessionNewParams {
        SessionNewParams::new(self.workspace.clone(), environment)
    }

    /// [`Self::try_new_session`], opened with `setup`.
    pub(super) async fn try_new_session_with(
        &self,
        client: &Client,
        environment: ClientEnvironment,
        setup: SessionSetup,
    ) -> Result<SessionId, RpcError> {
        client
            .request::<SessionNew>(&self.new_session_params(environment).setup(setup))
            .await
            .map(|opened| opened.session)
            .map_err(|error| match error {
                ClientError::Rpc { error, .. } => error,
                error => panic!("the open failed outside the protocol: {error}"),
            })
    }

    /// Prompts `session` with "hello"; the error code of a refused prompt.
    pub(super) async fn prompt(
        &self,
        client: &Client,
        session: &SessionId,
    ) -> Result<(), Option<ErrorCode>> {
        self.prompt_text(client, session, "hello").await
    }

    /// Prompts `session` with `text`; the error code of a refused prompt.
    pub(super) async fn prompt_text(
        &self,
        client: &Client,
        session: &SessionId,
        text: &str,
    ) -> Result<(), Option<ErrorCode>> {
        self.prompt_keyed(client, session, text, None)
            .await
            .map(|_| ())
    }

    /// Prompts `session` with `text`, naming `key`; the turn the daemon
    /// answers with, or the error code of a refused prompt.
    pub(super) async fn prompt_keyed(
        &self,
        client: &Client,
        session: &SessionId,
        text: &str,
        key: Option<&str>,
    ) -> Result<TurnId, Option<ErrorCode>> {
        self.prompt_answered(client, session, text, key)
            .await
            .map(|prompted| prompted.turn)
    }

    /// [`Self::prompt_keyed`], with the daemon's whole answer.
    pub(super) async fn prompt_answered(
        &self,
        client: &Client,
        session: &SessionId,
        text: &str,
        key: Option<&str>,
    ) -> Result<SessionPromptResponse, Option<ErrorCode>> {
        client
            .request::<SessionPrompt>(&SessionPromptParams {
                author: rho_protocol::PromptAuthor::Person,
                session: session.clone(),
                content: vec![ContentBlock::Text { text: text.into() }],
                timeout_ms: None,
                environment: self.client_environment(),
                idempotency_key: key.map(IdempotencyKey::new),
                grant: None,
            })
            .await
            .map_err(|error| match error {
                ClientError::Rpc { error, .. } => error.error_code(),
                error => panic!("prompt failed outside the protocol: {error}"),
            })
    }

    /// Prompts `session` with the tool call `call`, which the `tool-call`
    /// fixture makes; returns once the turn saved the prompt.
    pub(super) async fn prompt_tool_call(
        &self,
        client: &Client,
        session: &SessionId,
        call: &serde_json::Value,
    ) {
        let environment = self.client_environment();
        self.prompt_tool_call_with_environment(client, session, call, environment)
            .await;
    }

    /// [`Self::prompt_tool_call`] from a client whose environment is
    /// `environment`.
    pub(super) async fn prompt_tool_call_with_environment(
        &self,
        client: &Client,
        session: &SessionId,
        call: &serde_json::Value,
        environment: ClientEnvironment,
    ) {
        self.send_tool_call(client, session, call, environment, /*timeout_ms*/ None)
            .await;
    }

    /// [`Self::prompt_tool_call`] for a turn the daemon times out after
    /// `timeout_ms`.
    pub(super) async fn prompt_tool_call_limited(
        &self,
        client: &Client,
        session: &SessionId,
        call: &serde_json::Value,
        timeout_ms: u64,
    ) {
        let environment = self.client_environment();
        self.send_tool_call(client, session, call, environment, Some(timeout_ms))
            .await;
    }

    async fn send_tool_call(
        &self,
        client: &Client,
        session: &SessionId,
        call: &serde_json::Value,
        environment: ClientEnvironment,
        timeout_ms: Option<u64>,
    ) {
        client
            .request::<SessionPrompt>(&SessionPromptParams {
                author: rho_protocol::PromptAuthor::Person,
                session: session.clone(),
                content: vec![ContentBlock::Text {
                    text: call.to_string(),
                }],
                timeout_ms,
                environment,
                idempotency_key: None,
                grant: None,
            })
            .await
            .unwrap();
    }

    /// The environment a client in the sandbox sends, which its sessions'
    /// processes run with (#1659): [`IsolatedHome::command_env`], the whole
    /// environment a child of the sandbox gets, so nothing a session runs
    /// reaches the developer's rho home or daemon. It has no fixture mode;
    /// only the daemon does.
    pub(super) fn client_environment(&self) -> ClientEnvironment {
        // Collected in order, so a later pair wins, as it does in a child's
        // environment.
        self.isolated.command_env().into_iter().collect()
    }

    /// The directory `session` is saved in, once it is: each session is a
    /// directory named for its id, below its workspace's.
    pub(super) fn session_dir(&self, session: &SessionId) -> Option<PathBuf> {
        let suffix = format!("_{session}");
        std::fs::read_dir(self.isolated.rho_home().join("sessions"))
            .ok()?
            .flatten()
            .filter_map(|workspace| std::fs::read_dir(workspace.path()).ok())
            .flatten()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().ends_with(&suffix))
            .map(|entry| entry.path())
    }

    /// Whether `session`'s file has saved a user message yet. A record still
    /// being written is skipped.
    fn saved_a_user_message(&self, session: &SessionId) -> bool {
        self.session_dir(session)
            .and_then(|dir| std::fs::read_to_string(dir.join("session.jsonl")).ok())
            .is_some_and(|file| {
                file.lines()
                    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                    .flat_map(|record| {
                        record["transition"]["delta"]["appended_history"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default()
                    })
                    .any(|message| message.get("User").is_some())
            })
    }

    /// The records saved in `session`'s file. A last record the daemon is
    /// still writing, without its line ending yet, is not one: tests poll
    /// the file while the daemon appends to it.
    pub(super) fn session_records(&self, session: &SessionId) -> Vec<serde_json::Value> {
        let session = self
            .session_dir(session)
            .unwrap_or_else(|| panic!("no session directory for {session}"));
        let file = std::fs::read_to_string(session.join("session.jsonl")).unwrap();
        let written = file.rfind('\n').map_or("", |end| &file[..end]);
        written
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

/// Every file under `root` that holds `needle`, relative to `root`.
pub(super) fn files_holding(root: &Path, needle: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                directories.push(path);
            } else if std::fs::read(&path).is_ok_and(|bytes| {
                bytes
                    .windows(needle.len())
                    .any(|window| window == needle.as_bytes())
            }) {
                found.push(path.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    found.sort();
    found
}

/// A `codemode` call, with provider id `id`, whose script calls tool `name`
/// with `arguments`, as an agent calls a tool that is not declared. The
/// script fails when the call does, so the codemode result's status is the
/// call's. `arguments` is written into the script as JSON, which Starlark
/// reads only while it holds no `true`, `false` or `null`.
pub(super) fn through_codemode(
    id: &str,
    name: &str,
    arguments: serde_json::Value,
) -> serde_json::Value {
    let script = format!(
        "result = call_tool({name:?}, {arguments})\nif result[\"is_error\"]:\n    fail(result[\"content\"])"
    );
    serde_json::json!({"id": id, "name": "codemode", "arguments": {"script": script}})
}

/// Polls `rho/job/list` until the job of `session`'s turns is in a state
/// other than running or waiting for input, and returns the job then.
pub(super) async fn settled_job(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
) -> JobSummary {
    settled(sandbox, client, |job| job.session.as_ref() == Some(session)).await
}

/// The background work of `session`, as `rho/job/list` lists it.
pub(super) async fn background(client: &Client, session: &SessionId) -> Vec<BackgroundWork> {
    let jobs = client
        .request::<JobList>(&JobListParams::of_sessions(vec![session.clone()]))
        .await
        .unwrap()
        .jobs;
    let live = jobs.into_iter().filter_map(|job| job.live);
    live.flat_map(|live| live.background).collect()
}

/// What a child job is, runs as and shows as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChildJob {
    role: Option<ChildRole>,
    agent: Option<String>,
    engine: Option<AgentRuntime>,
    title: Option<String>,
}

/// What `job` lists of itself as a child.
pub(super) fn shown(job: &JobSummary) -> ChildJob {
    ChildJob {
        role: job.role,
        agent: job.agent.clone(),
        engine: job.engine,
        title: job.title.clone(),
    }
}

/// A child of `role` running as `agent` on `engine`, shown as `title`.
pub(super) fn child_of(
    role: ChildRole,
    agent: &str,
    engine: AgentRuntime,
    title: &str,
) -> ChildJob {
    ChildJob {
        role: Some(role),
        agent: Some(agent.to_owned()),
        engine: Some(engine),
        title: Some(title.to_owned()),
    }
}

/// Polls `rho/job/list` until it lists the job `pick` picks, in a state
/// other than queued, running, or waiting for input, and returns the job
/// then. A job not listed yet is polled for as one still running is.
pub(super) async fn settled(
    sandbox: &Sandbox,
    client: &Client,
    pick: impl Fn(&JobSummary) -> bool,
) -> JobSummary {
    // What the last poll saw, which a timeout reports.
    let last = std::sync::Mutex::new(None);
    let seen = || match &*last.lock().unwrap() {
        Some(job) => format!(" (last seen: {job:?})"),
        None => " (never listed)".to_owned(),
    };
    sandbox
        .poll_until_seeing("the job to be listed and end", seen, async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            let job = jobs.jobs.into_iter().find(&pick)?;
            *last.lock().unwrap() = Some(job.clone());
            match job.state {
                JobState::Queued | JobState::Running | JobState::WaitingForInput => None,
                JobState::Idle
                | JobState::Completed
                | JobState::Failed
                | JobState::Cancelled
                | JobState::TimedOut
                | JobState::Interrupted => Some(job),
                state => panic!("the daemon sent a job state this test does not know: {state:?}"),
            }
        })
        .await
}

// Covers: a prompt returns once its turn saved the prompt, the turn runs on in the
// daemon after the client that sent it disconnects, a new client sees its
// job completed with the session's workspace and id, and the session file
// holds the model's reply. A session id no session has is not found.
// Owner: daemon session hosting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_outlives_the_client_that_prompted_it() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    assert_eq!(sandbox.prompt(&client, &session).await, Ok(()));
    drop(client);

    let client = sandbox.connect().await;
    let job = settled_job(&sandbox, &client, &session).await;
    let unknown = sandbox
        .prompt(&client, &SessionId::new("no-such-session"))
        .await;

    assert_eq!(
        (
            job.state,
            job.kind,
            job.workspace,
            job.started_by,
            job.session,
            job.error,
            unknown
        ),
        (
            JobState::Completed,
            JobKind::Session,
            sandbox.workspace.clone(),
            None,
            Some(session.clone()),
            None,
            Err(Some(ErrorCode::SessionNotFound))
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    let records = sandbox.session_records(&session);
    assert!(
        records
            .iter()
            .any(|record| record.to_string().contains(REPLY)),
        "the session saved the reply: {records:#?}"
    );
}

// Covers: a turn's end reaches attached clients as how it ended, before
// the job state that records it: the model's answer whole, or why it
// failed, with an authentication failure naming only the provider, auth,
// and how to log in, never the provider's text, here and in the job list
// (#1669).
// Owner: daemon session event feed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_tells_clients_how_it_ended() {
    let cases = [
        (
            "fixed",
            TurnOutcome::Answered {
                text: REPLY.into(),
                stop: AnswerStop::EndTurn,
            },
            JobState::Completed,
        ),
        (
            "fail",
            TurnOutcome::Failed {
                error: TurnError {
                    kind: TurnErrorKind::Provider,
                    message: "xai: provider failed: deterministic provider failure".into(),
                },
            },
            JobState::Failed,
        ),
        (
            "auth-failure",
            TurnOutcome::Failed {
                error: TurnError {
                    kind: TurnErrorKind::Authentication,
                    message: "authentication failed for xai (auth: xai-oauth); run /login xai or pass --auth xai-api-key".into(),
                },
            },
            JobState::Failed,
        ),
    ];
    for (mode, outcome, state) in cases {
        let sandbox = Sandbox::new();
        let client = sandbox.start_daemon(mode).await;
        let session = sandbox.new_session(&client).await;
        let (mut watcher, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        // A turn that fails before it saves the prompt answers the prompt
        // with the failure; the clients learn it all the same.
        let _ = sandbox.prompt(&client, &session).await;
        watcher.read_until(is_state(state)).await;

        let ending: Vec<SessionEvent> = watcher.events[watcher.events.len() - 2..]
            .iter()
            .map(|(_, event)| event.clone())
            .collect();
        // The turn's start named it, and its end and the state that
        // records the end carry the same id.
        let turn = watcher
            .events
            .iter()
            .find_map(|(_, event)| match event {
                SessionEvent::State {
                    state: JobState::Running,
                    turn,
                } => turn.clone(),
                _ => None,
            })
            .expect("the turn started");
        let listed = match &outcome {
            TurnOutcome::Failed { error } => Some(error.message.clone()),
            _ => None,
        };
        assert_eq!(
            ending,
            vec![
                SessionEvent::TurnEnded {
                    turn: turn.clone(),
                    outcome
                },
                SessionEvent::State {
                    state,
                    turn: Some(turn)
                }
            ],
            "{mode}: log:\n{}",
            sandbox.isolated.daemon_log()
        );
        let job = settled_job(&sandbox, &client, &session).await;
        assert_eq!((job.state, job.error), (state, listed), "{mode}: job list");
    }
}

// Covers: the provider diagnostic an authentication failure keeps from
// clients, since it may echo credentials, is written to the daemon's log
// as a warning, so the person running the daemon can read it.
// Owner: daemon turn failure reporting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_authentication_failures_diagnostic_goes_to_the_daemon_log_only() {
    // The `auth-failure` fixture provider's diagnostic.
    const DIAGNOSTIC: &str = "Authorization: Bearer fixture-secret";
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("auth-failure").await;
    let session = sandbox.new_session(&client).await;
    let (mut watcher, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let _ = sandbox.prompt(&client, &session).await;
    watcher.read_until(is_state(JobState::Failed)).await;

    let log = sandbox.isolated.daemon_log();
    let logged: Vec<&str> = log
        .lines()
        .filter(|line| line.contains(DIAGNOSTIC))
        .collect();
    assert!(
        matches!(logged[..], [line] if line.contains(" WARN ")),
        "one warning carries the diagnostic; log:\n{log}"
    );
    let told = serde_json::to_string(&watcher.events).unwrap();
    assert!(
        !told.contains("fixture-secret"),
        "clients were told the diagnostic: {told}"
    );
}

// Covers: `/compact` runs in a daemon session with no model turn: clients
// see the command, one compaction that starts and completes under one id,
// its usage, then what the compaction did as an agent message, which the
// turn answers with too, as a command's answer (#1670), so no client takes
// it for a reply a replay is missing.
// Owner: daemon session commands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compact_reports_its_compaction_and_answers_with_the_result() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    let (mut watcher, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    assert_eq!(sandbox.prompt(&client, &session).await, Ok(()));
    watcher.read_until(is_state(JobState::Completed)).await;
    let answered = watcher.events.len();
    assert_eq!(
        sandbox.prompt_text(&client, &session, "/compact").await,
        Ok(())
    );
    watcher.read_until(is_state(JobState::Completed)).await;

    let compact_turn = &watcher.events[answered..];
    // What the turn showed, in order: the kinds of its conversation's events
    // and the compaction's usage.
    let shown: Vec<_> = compact_turn
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::UserMessage { .. } => Some("user_message"),
            SessionEvent::Compaction {
                status: CompactionStatus::Started { .. },
                ..
            } => Some("compaction_started"),
            SessionEvent::Compaction {
                status: CompactionStatus::Completed { .. },
                ..
            } => Some("compaction_completed"),
            SessionEvent::Compaction { .. } => Some("compaction_unfinished"),
            SessionEvent::Usage { .. } => Some("usage"),
            SessionEvent::AgentMessageChunk { .. } => Some("agent_message_chunk"),
            SessionEvent::TurnEnded { .. } => Some("turn_ended"),
            _ => None,
        })
        .collect();
    let compaction_ids: Vec<_> = compact_turn
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::Compaction { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect();
    let reply = compact_turn.iter().find_map(|(_, event)| match event {
        SessionEvent::AgentMessageChunk { text, .. } => Some(text.clone()),
        _ => None,
    });
    let answer = compact_turn.iter().find_map(|(_, event)| match event {
        SessionEvent::TurnEnded {
            outcome: TurnOutcome::Answered { text, stop },
            ..
        } => Some((text.clone(), *stop)),
        _ => None,
    });
    // Both compaction events update one card.
    let one_id = matches!(compaction_ids.as_slice(), [first, second] if first == second);
    assert_eq!(
        (shown, one_id, answer),
        (
            vec![
                "user_message",
                "compaction_started",
                "compaction_completed",
                "usage",
                "agent_message_chunk",
                "turn_ended",
            ],
            true,
            reply.map(|text| (text, AnswerStop::Command)),
        ),
        "{compact_turn:#?}\nlog:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a prompt's image and resource blocks reach the model, the image
// as an image and the resource as its text fenced under its URI, and the
// prompt's user message shows clients what was saved; a prompt with no
// blocks, or an image that is not what it declares, is refused as invalid
// params before a turn starts (#1670).
// Owner: daemon session prompt content.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompts_image_and_resource_reach_the_model() {
    // A 1x1 PNG.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let sandbox = Sandbox::new();
    // The fixture answers with the request it got.
    let client = sandbox.start_daemon("inspect").await;
    let session = sandbox.new_session(&client).await;
    let (mut watcher, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let refused = [
        Vec::new(),
        vec![ContentBlock::Image {
            mime_type: "image/jpeg".into(),
            data: PNG.into(),
        }],
    ];
    for content in refused {
        let refusal = client
            .request::<SessionPrompt>(&SessionPromptParams {
                author: rho_protocol::PromptAuthor::Person,
                session: session.clone(),
                content: content.clone(),
                timeout_ms: None,
                environment: sandbox.client_environment(),
                idempotency_key: None,
                grant: None,
            })
            .await
            .map(|_| ())
            .map_err(|error| match error {
                ClientError::Rpc { error, .. } => error.error_code(),
                error => panic!("prompt failed outside the protocol: {error}"),
            });
        assert_eq!(refusal, Err(Some(ErrorCode::InvalidParams)), "{content:?}");
    }
    client
        .request::<SessionPrompt>(&SessionPromptParams {
            author: rho_protocol::PromptAuthor::Person,
            session: session.clone(),
            content: vec![
                ContentBlock::Text {
                    text: "describe these".into(),
                },
                ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: PNG.into(),
                },
                ContentBlock::Resource {
                    uri: "file:///notes.md".into(),
                    text: "remember the milk".into(),
                },
            ],
            timeout_ms: None,
            environment: sandbox.client_environment(),
            idempotency_key: None,
            grant: None,
        })
        .await
        .unwrap();
    watcher.read_until(is_state(JobState::Completed)).await;

    let fenced = "```resource file:///notes.md\nremember the milk\n```";
    let shown = watcher.events.iter().find_map(|(_, event)| match event {
        SessionEvent::UserMessage { content, .. } => Some(content.clone()),
        _ => None,
    });
    assert_eq!(
        shown,
        Some(vec![
            ContentBlock::Text {
                text: "describe these".into(),
            },
            ContentBlock::Image {
                mime_type: "image/png".into(),
                data: PNG.into(),
            },
            ContentBlock::Text {
                text: fenced.into(),
            },
        ]),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    let answer = watcher.events.iter().find_map(|(_, event)| match event {
        SessionEvent::TurnEnded {
            outcome: TurnOutcome::Answered { text, .. },
            ..
        } => Some(text.clone()),
        _ => None,
    });
    let request: serde_json::Value =
        serde_json::from_str(&answer.expect("the turn answered")).unwrap();
    let prompt = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|message| message.get("User").is_some())
        .cloned();
    assert_eq!(
        prompt,
        Some(serde_json::json!({"User": [
            {"Text": "describe these"},
            {"Image": {"data": PNG, "mime_type": "image/png"}},
            {"Text": fenced},
        ]}))
    );
}

// Covers: at a session's first prompt, the daemon titles it in the
// background, saves the title where session lists read it, and tells
// attached clients with `title_changed`; a client that attaches later,
// whose replay need not hold that event, gets it in the attach response
// (#1670).
// Owner: daemon session titles.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompted_session_is_titled_for_its_clients() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_titling_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    let (mut watcher, before) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    assert_eq!(sandbox.prompt(&client, &session).await, Ok(()));
    watcher
        .read_until(|event| matches!(event, SessionEvent::TitleChanged { .. }))
        .await;
    let (_, after) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    let listed = sandbox
        .rho("fixed")
        .args(["sessions", "list", "--json"])
        .stdout(Stdio::piped())
        .output()
        .unwrap();
    let listing: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let saved = listing["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|listed| listed["id"] == session.to_string())
        .map(|listed| listed["title"].clone());
    let title = "Fixture session title";
    assert_eq!(
        (
            before.title,
            watcher.events.last().map(|(_, event)| event.clone()),
            after.title,
            saved,
        ),
        (
            None,
            Some(SessionEvent::TitleChanged {
                title: title.into()
            }),
            Some(title.into()),
            Some(serde_json::Value::from(title)),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a successful conversation turn must not leave a session unnamed
// forever when the title agent returns nothing. Only the first prompt makes
// the fixture return an empty title, so both attempts must use that prompt.
// Owner: daemon session titles.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_untitled_session_retries_from_its_first_message() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_titling_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    for (attempt, prompt) in [(1, "fixture-untitled-session"), (2, "continue")] {
        sandbox
            .prompt_text(&client, &session, prompt)
            .await
            .unwrap();
        settled_job(&sandbox, &client, &session).await;
        sandbox
            .poll_until("the title failure", async || {
                let log = sandbox.isolated.daemon_log();
                let warnings = log.lines().filter(|line| {
                    line.contains("could not title session") && line.contains(session.as_str())
                });
                (warnings.count() >= attempt).then_some(())
            })
            .await;
    }
}

// Covers: a child job lists the title it shows as, a subagent's task and a
// started session's title, once it ended and after the daemon restarted,
// when nothing has it loaded and no live state remains to read it from,
// and a rename of the unloaded started session then. A miss lists a
// finished child untitled, or by a title it no longer has.
// Owner: daemon child jobs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_child_keeps_its_title_after_a_restart() {
    let sandbox = Sandbox::new();
    let mut titling = sandbox.rho("tool-call");
    titling.env("RHO_TUI_TEST_MODE", "matrix");
    let (mut daemon, client) = sandbox.spawn_daemon(titling, &[]).await;
    let session = sandbox.new_session(&client).await;
    let parent = settled_job(&sandbox, &client, &session).await;
    for call in [
        serde_json::json!({
            "id": "delegate",
            "name": "agent",
            "arguments": {"agent_id": "explorer", "prompt": "Look around."},
        }),
        serde_json::json!({
            "id": "start",
            "name": "sessions",
            "arguments": {"action": "new", "workspace": sandbox.workspace, "prompt": "Say hi."},
        }),
    ] {
        sandbox.prompt_tool_call(&client, &session, &call).await;
        settled_job(&sandbox, &client, &session).await;
    }
    // Titled in the background, which may land after the child ended.
    // By title: the two may start within the second that orders jobs.
    let titles = async |client: &Client| {
        let jobs = client
            .request::<JobList>(&JobListParams::default())
            .await
            .unwrap();
        let mut titles = jobs
            .jobs
            .into_iter()
            .filter(|job| job.parent() == Some(&parent.id))
            .filter(|job| job.state != JobState::Idle && !job.state.in_progress())
            .filter_map(|job| Some((job.role?, job.title)))
            .collect::<Vec<_>>();
        titles.sort_by(|(_, left), (_, right)| left.cmp(right));
        titles
    };
    // The fixture titles a run and a session apart. A run lists its task
    // until its title lands.
    let run = (ChildRole::Delegated, Some("Fixture run title".to_owned()));
    let titled = vec![
        run.clone(),
        (ChildRole::Started, Some("Fixture session title".to_owned())),
    ];
    let last = std::sync::Mutex::new(Vec::new());
    sandbox
        .poll_until_seeing(
            "both children to end titled",
            || format!(" (last seen: {:?})", last.lock().unwrap()),
            async || {
                let titles = titles(&client).await;
                last.lock().unwrap().clone_from(&titles);
                (titles == titled).then_some(())
            },
        )
        .await;
    drop(client);
    let stop = sandbox
        .rho("tool-call")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    let restarted = titles(&client).await;
    let started = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap()
        .jobs
        .into_iter()
        .find(|job| job.role == Some(ChildRole::Started))
        .and_then(|job| job.session)
        .expect("the started session's job is listed");
    client
        .request::<rho_protocol::methods::SessionRename>(&rho_protocol::SessionRenameParams {
            session: started,
            title: "Renamed child".to_owned(),
        })
        .await
        .unwrap();

    assert_eq!(
        (restarted, titles(&client).await),
        (
            titled,
            vec![run, (ChildRole::Started, Some("Renamed child".to_owned()))],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// How a test ends a turn the fixture holds open.
#[derive(Clone, Copy, Debug)]
enum Ending {
    /// `rho/session/cancel`.
    Cancel,
    /// `rho daemon stop`, then a new daemon.
    Stop,
    /// The daemon is killed, then a new daemon starts.
    Kill,
}

/// The sessions `session` owns, as `rho/session/owned` lists them, and what
/// each is to it.
async fn owned_sessions(client: &Client, session: &SessionId) -> Vec<(SessionId, OwnedAs)> {
    client
        .request::<SessionOwned>(&SessionOwnedParams::new(session.clone()))
        .await
        .expect("the session's owned sessions list")
        .sessions
        .into_iter()
        .map(|owned| (owned.session.session, owned.owned_as))
        .collect()
}

// Covers: a subagent a daemon session starts runs in the daemon and is
// listed as a child job of the session's job, delegated, in the session's
// workspace, completed once it finished, with the session it saved its
// reply in, which the session's owned sessions list.
// Owner: daemon subagent jobs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_is_a_child_job_of_its_session() {
    let sandbox = Sandbox::new();
    // The fixture makes the call the prompt spells out as JSON.
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let call = serde_json::json!({
        "id": "delegate",
        "name": "agent",
        "arguments": {"agent_id": "explorer", "prompt": "Look around."},
    });
    sandbox.prompt_tool_call(&client, &session, &call).await;

    let parent = settled_job(&sandbox, &client, &session).await;
    let child = settled(&sandbox, &client, |job| job.parent() == Some(&parent.id)).await;
    let owned = owned_sessions(&client, &session).await;
    assert_eq!(
        (
            (parent.state, parent.role),
            child.kind,
            child.state,
            shown(&child),
            child.workspace,
            child.error,
            child.queue,
            owned,
        ),
        (
            (JobState::Completed, None),
            JobKind::Subagent,
            JobState::Completed,
            child_of(
                ChildRole::Delegated,
                "explorer",
                AgentRuntime::Rho,
                "Look around."
            ),
            sandbox.workspace.clone(),
            None,
            None,
            child
                .session
                .clone()
                .map(|session| (session, OwnedAs::Subagent))
                .into_iter()
                .collect::<Vec<_>>(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    let child_session = child.session.expect("a Rho subagent writes a session");
    let records = sandbox.session_records(&child_session);
    assert!(
        records
            .iter()
            .any(|record| record.to_string().contains(REPLY)),
        "the subagent saved its reply: {records:#?}"
    );
}

/// Whether `session`'s file mentions `text` anywhere.
fn mentions(sandbox: &Sandbox, session: &SessionId, text: &str) -> bool {
    sandbox
        .session_records(session)
        .iter()
        .any(|record| record.to_string().contains(text))
}

/// Has `session` delegate "Look around." to `agent`, whose `tool-call`
/// fixture answers [`REPLY`], and waits until that result reached the
/// parent, in a turn the daemon woke it for, and that turn ended. Returns
/// the parent's job and the subagent's.
pub(super) async fn delegate_and_deliver(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    agent: &str,
) -> (JobSummary, JobSummary) {
    let delegate = serde_json::json!({
        "id": "delegate",
        "name": "agent",
        "arguments": {"agent_id": agent, "prompt": "Look around."},
    });
    sandbox.prompt_tool_call(client, session, &delegate).await;
    let parent = settled_job(sandbox, client, session).await;
    let first = settled(sandbox, client, |job| job.parent() == Some(&parent.id)).await;
    sandbox
        .poll_until("the first result to reach the parent", async || {
            mentions(sandbox, session, REPLY).then_some(())
        })
        .await;
    settled_job(sandbox, client, session).await;
    (parent, first)
}

/// What the scripted Antigravity of [`fake_antigravity`] answers.
#[cfg(unix)]
pub(super) const ANTIGRAVITY_REPLY: &str = "rho-antigravity-acp-e2e-ok";

/// Installs the `antigravity-worker` agent, on the Antigravity runtime, and
/// an `agy` whose `agy acp` plays the committed script
/// (`tests/fixtures/antigravity_acp/success.json`): one `cargo test` call,
/// then [`ANTIGRAVITY_REPLY`]. Any other `agy` command, such as a model
/// probe, fails at once. Returns the environment of a client that finds
/// that `agy` on its `PATH`.
#[cfg(unix)]
pub(super) fn fake_antigravity(sandbox: &Sandbox) -> ClientEnvironment {
    fake_antigravity_playing(sandbox, "success.json")
}

/// [`fake_antigravity`], whose `agy acp` plays `script`, a file among the
/// committed ones in `tests/fixtures/antigravity_acp`, and appends what it
/// heard and answered to [`fake_antigravity_journal`]. As agy does, it logs
/// the request that opens a session to `--log-file`.
#[cfg(unix)]
pub(super) fn fake_antigravity_playing(sandbox: &Sandbox, script: &str) -> ClientEnvironment {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity_acp");
    let agents = sandbox.isolated.rho_home().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::copy(
        fixtures.join("antigravity-worker.md"),
        agents.join("antigravity-worker.md"),
    )
    .unwrap();
    let bin = sandbox.workspace.parent().unwrap().join("fake-agy-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let agy = bin.join("agy");
    rho_tui_pty::write_program(
        &agy,
        &format!(
            "#!/bin/sh\ncase \" $* \" in *\" acp \"*) ;; *) exit 99 ;; esac\nafter=; for arg in \"$@\"; do [ \"$after\" != --log-file ] || echo session/new > \"$arg\"; after=\"$arg\"; done\nRHO_TUI_TEST_MODE=matrix exec '{}' __acp-fixture-agent --script '{}' --journal '{}'\n",
            env!("CARGO_BIN_EXE_rho"),
            fixtures.join(script).display(),
            fake_antigravity_journal(sandbox).display(),
        ),
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    sandbox
        .client_environment()
        .into_iter()
        .filter(|(name, _)| name != "PATH")
        .chain([("PATH".to_owned(), path)])
        .collect()
}

/// Where the scripted Antigravity of [`fake_antigravity_playing`] appends
/// each ACP request it heard and each reply it gave, as JSON lines.
#[cfg(unix)]
pub(super) fn fake_antigravity_journal(sandbox: &Sandbox) -> PathBuf {
    sandbox
        .workspace
        .parent()
        .unwrap()
        .join("fake-agy-bin/journal.jsonl")
}

/// A daemon session that delegated "Run the tests." to the scripted
/// Antigravity of [`fake_antigravity`], from a client that finds it once
/// the run ended and, for a session that saves, its result reached the
/// session and the turn that took the result ended.
#[cfg(unix)]
pub(super) struct ExternalRun {
    pub(super) daemon: std::process::Child,
    pub(super) client: Client,
    pub(super) session: SessionId,
    /// The environment of the client that prompted.
    pub(super) environment: ClientEnvironment,
    /// The run's job.
    pub(super) run: JobSummary,
}

#[cfg(unix)]
pub(super) async fn delegate_to_fake_antigravity(sandbox: &Sandbox) -> ExternalRun {
    delegate_to_fake_antigravity_from(sandbox, SessionSetup::default()).await
}

/// [`delegate_to_fake_antigravity`], from a session opened with `setup`.
#[cfg(unix)]
async fn delegate_to_fake_antigravity_from(sandbox: &Sandbox, setup: SessionSetup) -> ExternalRun {
    let environment = fake_antigravity(sandbox);
    // Antigravity runs only in modes whose permissions it can enforce.
    sandbox.set_permission_mode("bypass");
    let (daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = sandbox.new_session_with_setup(&client, setup).await;
    let delegate = serde_json::json!({
        "id": "delegate",
        "name": "agent",
        "arguments": {"agent_id": "antigravity-worker", "prompt": "Run the tests."},
    });
    sandbox
        .prompt_tool_call_with_environment(&client, &session, &delegate, environment.clone())
        .await;
    let parent = settled_job(sandbox, &client, &session).await;
    let run = settled(sandbox, &client, |job| job.parent() == Some(&parent.id)).await;
    // A parent that saves nothing shows the result in no file.
    if sandbox.session_dir(&session).is_some() {
        sandbox
            .poll_until("the run's result to reach the parent", async || {
                mentions(sandbox, &session, ANTIGRAVITY_REPLY).then_some(())
            })
            .await;
    }
    settled_job(sandbox, &client, &session).await;
    ExternalRun {
        daemon,
        client,
        session,
        environment,
        run,
    }
}

/// The status of the saved result of call `id` among `records`, as the
/// model was told it, if any.
fn tool_result_status(records: &[serde_json::Value], id: &str) -> Option<serde_json::Value> {
    fn find(value: &serde_json::Value, id: &str) -> Option<serde_json::Value> {
        match value {
            serde_json::Value::Object(object) => {
                if object.get("id").and_then(serde_json::Value::as_str) == Some(id)
                    && object.contains_key("content")
                {
                    if let Some(status) = object.get("status") {
                        return Some(status.clone());
                    }
                }
                object.values().find_map(|value| find(value, id))
            }
            serde_json::Value::Array(values) => values.iter().find_map(|value| find(value, id)),
            _ => None,
        }
    }
    records.iter().find_map(|record| find(record, id))
}

/// Has `session` follow up the subagent run `first` with `call`, a call its
/// `tool-call` fixture makes, and returns the follow-up's job once it ended.
pub(super) async fn follow_up(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    first: &JobSummary,
    call: &serde_json::Value,
) -> JobSummary {
    let follow_up = serde_json::json!({
        "id": "follow-up",
        "name": "agents",
        "arguments": {"action": "message", "id": first.run, "message": call.to_string()},
    });
    sandbox.prompt_tool_call(client, session, &follow_up).await;
    // The call starts the second run before the parent's turn ends.
    settled_job(sandbox, client, session).await;
    let second = |job: &JobSummary| job.kind == JobKind::Subagent && job.id != first.id;
    let jobs = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap();
    if !jobs.jobs.iter().any(second) {
        let answer = sandbox
            .session_records(session)
            .into_iter()
            .map(|record| record.to_string())
            .filter(|record| record.contains("\"follow-up\""))
            .collect::<Vec<_>>();
        panic!("the follow-up started no run; the parent's records of it: {answer:#?}");
    }
    settled(sandbox, client, second).await
}

// Covers: `agents message` to a subagent whose run ended follows it up: a
// second run of it, listed under the same parent job with the same run id,
// continues the subagent's own session, whose first turn it keeps, with the
// message as its next turn, and that run's result reaches the parent as the
// first run's did.
// Owner: subagent follow-up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_subagent_takes_a_follow_up() {
    const ANSWER: &str = "the follow-up's answer";
    let sandbox = Sandbox::new();
    // The fixture makes the call the prompt spells out as JSON, and a
    // child's reply is the last tool result its turn saw.
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let notes = sandbox.workspace.join("follow-up.txt");
    std::fs::write(&notes, ANSWER).unwrap();
    let (parent, first) = delegate_and_deliver(&sandbox, &client, &session, "explorer").await;
    let child_session = first
        .session
        .clone()
        .expect("a Rho subagent writes a session");

    let read = serde_json::json!({
        "id": "read",
        "name": "read_file",
        "arguments": {"path": notes},
    });
    let second = follow_up(&sandbox, &client, &session, &first, &read).await;
    sandbox
        .poll_until("the follow-up's result to reach the parent", async || {
            mentions(&sandbox, &session, ANSWER).then_some(())
        })
        .await;
    assert_eq!(
        (
            second.state,
            second.started_by,
            second.session,
            second.run,
            mentions(&sandbox, &child_session, REPLY),
            mentions(&sandbox, &child_session, ANSWER),
        ),
        (
            JobState::Completed,
            Some(parent.id.into()),
            Some(child_session),
            first.run,
            true,
            true,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Prompts the finished subagent's `session` with `text` as a person's
/// client does, attached to it first, as the TUI's `/resume`, and returns
/// the job of the session's turns once the turn, which answers, settled.
async fn prompt_as_a_person(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    text: &str,
) -> JobSummary {
    let (outcome, events) = super::setup::turn(sandbox, client, session, text).await;
    assert!(
        matches!(outcome, TurnOutcome::Answered { .. }),
        "the person's turn ended {outcome:?}: {events:#?}"
    );
    settled(sandbox, client, |job| {
        job.kind == JobKind::Session && job.session.as_ref() == Some(session)
    })
    .await
}

// Covers: a person prompts a finished subagent's session from a client: the
// daemon reopens it as a session of its own job, whose turn continues the
// subagent's conversation, keeping its first turn, and, as the subagent's
// did, starts no agents, though its agent (`worker`, with every tool) has
// the `agent` tool. That job is listed as the subagent, under its parent,
// whose own job the turn leaves alone; and one an earlier daemon recorded
// without whose subagent it was is so again from its next prompt on.
// Owner: daemon session reopen (subagent sessions).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_prompts_a_finished_subagents_session() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = sandbox.new_session(&client).await;
    let (_, first) = delegate_and_deliver(&sandbox, &client, &session, "worker").await;
    let child_session = first.session.clone().unwrap();
    let parent = settled_job(&sandbox, &client, &session).await;
    let delegate = serde_json::json!({
        "id": "delegate-again",
        "name": "agent",
        "arguments": {"agent_id": "explorer", "prompt": "Look further."},
    });

    let job = prompt_as_a_person(&sandbox, &client, &child_session, &delegate.to_string()).await;
    let jobs = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap();
    let started = jobs
        .jobs
        .iter()
        .filter(|started| started.parent() == Some(&job.id))
        .count();
    let parent_after = settled_job(&sandbox, &client, &session).await;
    drop(client);
    let stop = sandbox
        .rho("tool-call")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    let file = sandbox
        .isolated
        .rho_home()
        .join("daemon/jobs")
        .join(format!("{}.json", job.id.as_str()));
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let noted = record.as_object_mut().unwrap().remove("subagent_of");
    std::fs::write(&file, record.to_string()).unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    let earlier = settled(&sandbox, &client, |listed| listed.id == job.id).await;
    let again = prompt_as_a_person(&sandbox, &client, &child_session, "and then?").await;
    let child_of = |job: JobSummary| (job.id, job.started_by, job.role);
    let reopened = (
        job.id.clone(),
        Some(parent.id.clone().into()),
        Some(ChildRole::Delegated),
    );
    assert_eq!(
        (parent_after.seen, parent_after.updated_at),
        (parent.seen, parent.updated_at),
    );
    assert_eq!(
        (
            job.state,
            child_of(job),
            noted,
            earlier.started_by,
            child_of(again),
            started,
            mentions(&sandbox, &child_session, REPLY),
            mentions(&sandbox, &child_session, "delegate-again"),
        ),
        (
            JobState::Completed,
            reopened.clone(),
            Some(serde_json::json!(session)),
            None,
            reopened,
            0,
            true,
            true
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: while a person's client keeps a finished subagent's session
// loaded, its parent's follow-up of the subagent is refused before any run
// starts, as a run would write beside the person's turns in the daemon's
// process; once the session unloads, the same follow-up runs.
// Owner: subagent follow-up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follow_up_is_refused_while_a_person_has_the_session_open() {
    const ANSWER: &str = "the follow-up's answer";
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let session = sandbox.new_session(&client).await;
    // Followed, the parent stays loaded, and keeps its runs.
    let (_parent, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let notes = sandbox.workspace.join("follow-up.txt");
    std::fs::write(&notes, ANSWER).unwrap();
    let (_, first) = delegate_and_deliver(&sandbox, &client, &session, "explorer").await;
    let child_session = first.session.clone().unwrap();
    // A client following the session keeps it loaded.
    let (person, _) = Follower::attach(&sandbox, &child_session, Vec::new(), None).await;
    prompt_as_a_person(&sandbox, &client, &child_session, "what did you find?").await;
    let read = serde_json::json!({
        "id": "read",
        "name": "read_file",
        "arguments": {"path": notes},
    });
    let refused = serde_json::json!({
        "id": "refused-follow-up",
        "name": "agents",
        "arguments": {"action": "message", "id": first.run, "message": read.to_string()},
    });
    sandbox.prompt_tool_call(&client, &session, &refused).await;
    settled_job(&sandbox, &client, &session).await;
    let jobs = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap();
    let runs_while_open = jobs
        .jobs
        .iter()
        .filter(|job| job.kind == JobKind::Subagent)
        .count();
    person.leave().await;
    sandbox.wait_unloaded(&child_session, /*times*/ 1).await;

    let second = follow_up(&sandbox, &client, &session, &first, &read).await;
    assert_eq!(
        (
            runs_while_open,
            second.state,
            mentions(&sandbox, &child_session, ANSWER)
        ),
        (1, JobState::Completed, true),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: deleting a session while a person has its finished subagent's
// session loaded unloads that session first, as it does the session's
// forks, and deletes it with the rest, instead of being refused as long as
// the daemon keeps it loaded.
// Owner: daemon session delete (subagent sessions).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_session_unloads_its_reopened_subagents_session() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (_, first) = delegate_and_deliver(&sandbox, &client, &session, "explorer").await;
    let child_session = first.session.clone().unwrap();
    prompt_as_a_person(&sandbox, &client, &child_session, "what did you find?").await;

    let deleted = client
        .request::<rho_protocol::methods::SessionDelete>(&rho_protocol::SessionDeleteParams {
            session: session.clone(),
            unless_attached: false,
            work: rho_protocol::DeleteWork::Refuse,
        })
        .await
        .map(drop)
        .map_err(|error| error.error_code());
    assert_eq!(
        (deleted, sandbox.session_dir(&child_session)),
        (Ok(()), None),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a follow-up runs no looser than its parent does when it follows
// up, though its first run ran in a looser mode: a parent narrowed from
// bypass to plan gets a follow-up whose write is denied.
// Owner: subagent follow-up permissions.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follow_up_runs_in_its_parents_narrower_mode() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (_, first) = delegate_and_deliver(&sandbox, &client, &session, "worker").await;
    client
        .request::<rho_protocol::methods::SessionConfigure>(&rho_protocol::SessionConfigureParams {
            session: session.clone(),
            change: rho_protocol::SessionChange::PermissionMode {
                mode: rho_protocol::PermissionMode::Plan,
            },
        })
        .await
        .unwrap();

    let blocked = sandbox.workspace.join("blocked.txt");
    let write = serde_json::json!({
        "id": "write",
        "name": "write",
        "arguments": {"path": blocked, "content": "written in plan mode"},
    });
    let second = follow_up(&sandbox, &client, &session, &first, &write).await;
    assert_eq!(
        (second.state, blocked.exists()),
        (JobState::Completed, false),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: `agents message` to a run on an external agent runtime that
// ended is refused as one no Rho follow-up continues, though the daemon
// follows the run under a session of its own: that session holds what the
// run showed, not a conversation the Rho runtime can take up. No second
// run starts. The refusal names the runtime as its reason: while no file
// is saved for such a session, a follow-up that missed the runtime would
// be refused anyway, as one of a session never saved, which says nothing
// to the model about starting a new run on the same agent.
// Owner: subagent follow-up.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_external_runs_session_takes_no_rho_follow_up() {
    let sandbox = Sandbox::new();
    let ExternalRun {
        client,
        session,
        environment,
        run,
        ..
    } = delegate_to_fake_antigravity(&sandbox).await;

    let follow_up = serde_json::json!({
        "id": "follow-up",
        "name": "agents",
        "arguments": {"action": "message", "id": run.run, "message": "Run them again."},
    });
    sandbox
        .prompt_tool_call_with_environment(&client, &session, &follow_up, environment)
        .await;
    settled_job(&sandbox, &client, &session).await;
    let jobs = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap();
    let runs = jobs
        .jobs
        .iter()
        .filter(|job| job.kind == JobKind::Subagent)
        .count();
    assert_eq!(
        (
            run.session.is_some(),
            runs,
            tool_result_status(&sandbox.session_records(&session), "follow-up"),
            mentions(&sandbox, &session, "only a Rho-runtime run keeps a session"),
        ),
        (true, 1, Some(serde_json::json!("Failed")), true),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an external run's session file is its parent's subagent's, which
// no attach continues, as the TUI's resume would, names where the run's
// journal holds what it showed, and keeps its prompt and reply for
// listings, search and reading.
// Owner: daemon subagent runs (external session file).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_external_runs_session_file_records_its_run() {
    let sandbox = Sandbox::new();
    let ExternalRun {
        client,
        session,
        run,
        ..
    } = delegate_to_fake_antigravity(&sandbox).await;
    let run_session = run
        .session
        .clone()
        .expect("the run is recorded under a session");

    // An attach, as the TUI's resume, would continue it.
    let resumed = client
        .request::<SessionAttach>(&SessionAttachParams::new(
            run_session.clone(),
            sandbox.client_environment(),
        ))
        .await
        .map(drop)
        .map_err(|error| error.error_code());
    let records = sandbox.session_records(&run_session);
    let header = &records[0];
    assert_eq!(
        (
            header["origin"].clone(),
            header["parent_session"]["id"].clone(),
            header["engine"]["kind"].clone(),
            header["engine"]["artifacts"]
                .as_str()
                .is_some_and(|artifacts| artifacts.ends_with(run.run.as_deref().unwrap())),
            mentions(&sandbox, &run_session, "Run the tests."),
            mentions(&sandbox, &run_session, ANTIGRAVITY_REPLY),
            resumed,
        ),
        (
            serde_json::json!("subagent"),
            serde_json::json!(session.as_str()),
            serde_json::json!("acp"),
            true,
            true,
            true,
            Err(Some(ErrorCode::SessionOpenFailed)),
        ),
        "{records:#?}"
    );
}

// Covers: a workflow agent node on an external agent runtime is recorded
// under a session of its own, which a client observes, once the node ended
// and the daemon restarted, as the node's run showed it, read from the
// attempt's journal in the workflow's run, not the subagent runs'.
// Owner: daemon workflow jobs (external node session).
// Requires the verified-handle workflow command adapter; other platforms fail closed.
// `attach_replays_an_ended_external_subagent_run_after_a_restart` covers the
// replay there.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ended_external_workflow_nodes_session_replays() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity(&sandbox);
    sandbox.set_permission_mode("bypass");
    let workflows = sandbox.workspace.join("wf");
    std::fs::create_dir_all(workflows.join("agents")).unwrap();
    std::fs::write(
        workflows.join("main.star"),
        WORKFLOW.replace(r#"agent = "fixture""#, r#"agent = "antigravity-worker""#),
    )
    .unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/antigravity_acp/antigravity-worker.md"),
        workflows.join("agents/antigravity-worker.md"),
    )
    .unwrap();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = sandbox.new_session(&client).await;
    let call = through_codemode(
        "start",
        "workflow",
        serde_json::json!({"action": "start", "file": "wf/main.star"}),
    );
    sandbox
        .prompt_tool_call_with_environment(&client, &session, &call, environment)
        .await;
    let parent = settled_job(&sandbox, &client, &session).await;
    // A start the tool refused lists no workflow job to wait for.
    let records = sandbox.session_records(&session);
    assert_eq!(
        tool_result_status(&records, "start"),
        Some(serde_json::json!("Succeeded")),
        "the workflow did not start; session records:\n{records:#?}\nlog:\n{}",
        sandbox.isolated.daemon_log()
    );
    let workflow = settled(&sandbox, &client, |job| job.parent() == Some(&parent.id)).await;
    let node = settled(&sandbox, &client, |job| job.parent() == Some(&workflow.id)).await;
    let node_session = node
        .session
        .clone()
        .expect("the node is recorded under a session");
    drop(client);
    let stop = sandbox
        .rho("tool-call")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    sandbox.start_daemon("tool-call").await;

    let (client, mut notifications) = sandbox.connect_following().await;
    client
        .request::<rho_protocol::methods::SessionObserve>(&rho_protocol::SessionObserveParams::new(
            node_session,
        ))
        .await
        .unwrap();
    let mut said = String::new();
    loop {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon replays the node's session")
            .expect("the connection stays open");
        let DaemonNotification::SessionEvent(params) = notification else {
            continue;
        };
        match params.event {
            SessionEvent::AgentMessageChunk { text, .. } => said.push_str(&text),
            SessionEvent::TurnEnded { .. } => break,
            _ => {}
        }
    }
    assert_eq!(
        (node.state, said),
        (JobState::Completed, ANTIGRAVITY_REPLY.to_owned()),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session opened without saving leaves no file of its external
// subagents' sessions either, as it leaves none of its Rho subagents'.
// Owner: daemon subagent runs (external session file).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unsaved_sessions_external_runs_save_no_session() {
    let sandbox = Sandbox::new();
    let unsaved = SessionSetup {
        without: std::collections::BTreeSet::from([rho_protocol::SessionPart::Saving]),
        ..SessionSetup::default()
    };
    let ExternalRun { run, .. } = delegate_to_fake_antigravity_from(&sandbox, unsaved).await;
    let run_session = run
        .session
        .clone()
        .expect("the run is recorded under a session");

    assert_eq!(
        (run.state, sandbox.session_dir(&run_session)),
        (JobState::Completed, None),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a subagent on another runtime is listed as its session's
// delegated child, naming the agent it runs as and the runtime that runs
// it, so a client shows its runtime without opening it.
// Owner: daemon subagent jobs.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_external_run_is_a_child_job_on_its_runtime() {
    let sandbox = Sandbox::new();
    let ExternalRun { run, .. } = delegate_to_fake_antigravity(&sandbox).await;

    assert_eq!(
        shown(&run),
        child_of(
            ChildRole::Delegated,
            "antigravity-worker",
            AgentRuntime::Antigravity,
            "Run the tests."
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: deleting a session deletes its external subagents' sessions with
// it: observing such a run's session then fails, as reading a deleted
// session's does.
// Owner: session delete.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_session_deletes_its_external_runs_sessions() {
    let sandbox = Sandbox::new();
    let ExternalRun {
        client,
        session,
        run,
        ..
    } = delegate_to_fake_antigravity(&sandbox).await;
    let run_session = run
        .session
        .clone()
        .expect("the run is recorded under a session");
    let observe = async || {
        client
            .request::<rho_protocol::methods::SessionObserve>(
                &rho_protocol::SessionObserveParams::new(run_session.clone()),
            )
            .await
            .map(drop)
            .map_err(|error| error.error_code())
    };
    let before = observe().await;

    client
        .request::<rho_protocol::methods::SessionDelete>(&rho_protocol::SessionDeleteParams {
            session: session.clone(),
            unless_attached: false,
            work: rho_protocol::DeleteWork::Refuse,
        })
        .await
        .unwrap();
    assert_eq!(
        (before, observe().await),
        (Ok(()), Err(Some(rho_protocol::ErrorCode::SessionNotFound))),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

fn delegate_write(path: &str) -> serde_json::Value {
    let write = serde_json::json!({
        "id": "edit", "name": "write", "arguments": {"path": path, "content": "approved"},
    });
    serde_json::json!({
        "id": path, "name": "agent",
        "arguments": {"agent_id": "default", "prompt": write.to_string()},
    })
}

// Covers: two children sharing one slot can both ask, outlive their parent's
// turn and receive different decisions in reverse order from another client.
// Owner: daemon subagent inputs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subagent_approvals_wait_independently_after_the_turn() {
    let sandbox = Sandbox::new();
    sandbox.set_config("supervised", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    // As in the TUI, the parent can end its turn before the children finish.
    let session = sandbox
        .new_session_with_setup(
            &client,
            SessionSetup {
                idle_wake: rho_protocol::IdleWake::Turn,
                ..SessionSetup::default()
            },
        )
        .await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let calls = serde_json::json!([delegate_write("first.txt"), delegate_write("second.txt")]);
    sandbox.prompt_tool_call(&client, &session, &calls).await;
    for _ in 0..2 {
        live.read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
            .await;
    }
    let parent = settled_job(&sandbox, &client, &session).await;
    assert_eq!(parent.state, JobState::Completed);
    let (later, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let [deny, allow] = &attached.inputs[..] else {
        panic!("expected two approvals: {:?}", attached.inputs)
    };
    let path = |request: &InputRequest| match &request.ask {
        Ask::Approval(ApprovalAsk {
            operation: Operation::WritePath { path, .. },
            ..
        }) => path.clone(),
        ask => panic!("expected a write approval: {ask:?}"),
    };
    let first = deny.subagent.as_ref().unwrap();
    let second = allow.subagent.as_ref().unwrap();
    assert_ne!(first.run, second.run);
    answer(
        &later.client,
        &session,
        allow.id,
        InputAnswer::AllowForSession,
    )
    .await
    .unwrap();
    answer(
        &later.client,
        &session,
        deny.id,
        InputAnswer::Deny { reason: None },
    )
    .await
    .unwrap();
    for child in [first, second] {
        settled_job(&sandbox, &client, child.session.as_ref().unwrap()).await;
    }
    assert_eq!(
        (
            std::fs::read_to_string(path(allow)).ok(),
            path(deny).exists()
        ),
        (Some("approved".into()), false)
    );
}

// Covers: a stop while the parent waits for a child must invalidate the
// child's pending write, including an answer from a stale client.
// Owner: daemon session cancellation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subagent_approvals_are_withdrawn_on_stop() {
    enum Stop {
        Child,
        Session,
    }
    for stop in [Stop::Child, Stop::Session] {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("supervised");
        let client = sandbox.start_daemon("tool-call").await;
        let session = sandbox
            .new_session_with_setup(
                &client,
                SessionSetup {
                    without: [rho_protocol::SessionPart::Questions].into(),
                    ..SessionSetup::default()
                },
            )
            .await;
        let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        sandbox
            .prompt_tool_call(&client, &session, &delegate_write("note.txt"))
            .await;
        live.read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
            .await;
        let request = first_request(&live.events);
        let child = request.subagent.unwrap();
        match stop {
            Stop::Child => {
                client
                    .request::<rho_protocol::methods::SessionBackgroundStop>(
                        &rho_protocol::SessionBackgroundStopParams {
                            session: session.clone(),
                            work: BackgroundItem::Subagent {
                                run: child.run,
                                session: child.session,
                            },
                        },
                    )
                    .await
                    .unwrap();
            }
            Stop::Session => {
                client
                    .request::<SessionCancel>(&SessionCancelParams::new(session.clone()))
                    .await
                    .unwrap();
            }
        }
        live.read_until(
            |event| matches!(event, SessionEvent::InputResolved { id, .. } if *id == request.id),
        )
        .await;
        assert_eq!(resolutions(&live.events), [Resolution::Withdrawn]);
        assert_eq!(
            answer(&client, &session, request.id, InputAnswer::AllowOnce).await,
            Err(Some(ErrorCode::InputNotOpen))
        );
    }
}

// Covers: a subagent's question names the subagent that asks, by the run
// the session lists as background work and the subagent's own session, and
// the `agent` call that started it names the same subagent in its content,
// with the task it showed as, live and in a later client's replay, so a
// client can show both with the subagent.
// Owner: daemon subagent questions.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagents_question_and_its_agent_call_name_the_subagent() {
    let sandbox = Sandbox::new();
    // The fixture makes the call the prompt spells out as JSON.
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (mut parent, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    // The run's prompt is a call too: it asks its parent and waits.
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
        "arguments": {"agent_id": "default", "prompt": ask.to_string()},
    });
    sandbox.prompt_tool_call(&client, &session, &delegate).await;
    // The question, the call's end and the background list come from
    // separate tasks, in no set order.
    let asked = |events: &[(Seq, SessionEvent)]| {
        events.iter().find_map(|(_, event)| match event {
            SessionEvent::InputRequested { request } => Some(request.clone()),
            _ => None,
        })
    };
    let listed = |events: &[(Seq, SessionEvent)]| {
        events.iter().find_map(|(_, event)| match event {
            SessionEvent::Background { work } => work.iter().find_map(|work| match &work.item {
                BackgroundItem::Subagent { run, session } => {
                    Some(SubagentRef::new(run.clone(), session.clone()))
                }
                _ => None,
            }),
            _ => None,
        })
    };
    while asked(&parent.events).is_none()
        || listed(&parent.events).is_none()
        || delegated(&parent.events).is_none()
    {
        parent.read_until(|_| true).await;
    }
    let request = asked(&parent.events).expect("the subagent asked");
    answer(&client, &session, request.id, blue()).await.unwrap();
    settled_job(&sandbox, &client, &session).await;
    let (mut later, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        later.read_until(|_| true).await;
    }

    let child = listed(&parent.events);
    // The call shows the run as it showed when the call ended: by its task,
    // as the fixture titles no run, cut to a title's 80 characters.
    let task =
        r#"{"id":"ask","name":"questionnaire","arguments":{"questions":[{"id":"color","que…"#;
    let shown = child.clone().map(|child| child.titled(task.to_owned()));
    assert_eq!(
        (
            request.subagent,
            delegated(&parent.events),
            delegated(&later.events),
            child.as_ref().map(|child| child.session.is_some()),
        ),
        (child, shown.clone(), shown, Some(true)),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an `agent` call's replay names the subagent it started, titled
// as the call showed it live, after the daemon restarted, when no live
// state knows the run any more and only the session file can say.
// Owner: daemon session replay of saved calls.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_call_names_its_subagent_after_a_restart() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = sandbox.new_session(&client).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let delegate = serde_json::json!({
        "id": "delegate",
        "name": "agent",
        "arguments": {"agent_id": "default", "prompt": "Look around.\nThen report."},
    });
    sandbox.prompt_tool_call(&client, &session, &delegate).await;
    while delegated(&live.events).is_none() {
        live.read_until(|_| true).await;
    }
    settled_job(&sandbox, &client, &session).await;
    let shown = delegated(&live.events);
    drop(live);
    drop(client);
    let stop = sandbox
        .rho("tool-call")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    let _client = sandbox.start_daemon("tool-call").await;
    let (mut replayed, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        replayed.read_until(|_| true).await;
    }

    assert_eq!(
        (
            shown.as_ref().and_then(|shown| shown.title.as_deref()),
            delegated(&replayed.events),
        ),
        (Some("Look around."), shown.clone()),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a subagent queued behind another on a one-slot budget, both from
// one turn, lists its own task as its child title while it waits, before
// its run can title itself.
// Owner: daemon child jobs.
// Unix: each run waits in a shell loop until `go` exists.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_subagent_shows_as_its_task() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    // Each run's prompt is a call too, and each waits for `go`: the calls
    // run together, so either run may take the only slot while the other
    // queues. Their tasks differ, so a child shown as its sibling's task
    // fails.
    let task = |id: &str| {
        serde_json::json!({
            "id": id,
            "name": "bash",
            "arguments": {"command": "while [ ! -e go ]; do sleep 0.02; done"},
        })
        .to_string()
    };
    let delegate = |id: &str| {
        serde_json::json!({
            "id": id,
            "name": "agent",
            "arguments": {"agent_id": "default", "prompt": task(id)},
        })
    };
    // One turn calls `agent` twice; the fixture makes both calls.
    let calls = serde_json::json!([delegate("first"), delegate("second")]);
    sandbox.prompt_tool_call(&client, &session, &calls).await;
    let (queued, running) = sandbox
        .poll_until("one subagent to run and the other to queue", async || {
            let children: Vec<_> = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap()
                .jobs
                .into_iter()
                .filter(|job| job.kind == JobKind::Subagent)
                .collect();
            let child = |state| children.iter().find(|job| job.state == state).map(shown);
            child(JobState::Queued).zip(child(JobState::Running))
        })
        .await;
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    settled_job(&sandbox, &client, &session).await;

    // Each task's first line, cut at a word to a title's 80 characters.
    let shown_as =
        |title: &str| child_of(ChildRole::Delegated, "default", AgentRuntime::Rho, title);
    let mut both = [queued, running];
    both.sort_by(|a, b| a.title.cmp(&b.title));
    assert_eq!(
        both,
        [
            shown_as(
                r#"{"id":"first","name":"bash","arguments":{"command":"while [ ! -e go ]; do sleep…"#
            ),
            shown_as(
                r#"{"id":"second","name":"bash","arguments":{"command":"while [ ! -e go ]; do…"#
            ),
        ],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// The subagent the `delegate` call's content names, once it finished.
fn delegated(events: &[(Seq, SessionEvent)]) -> Option<SubagentRef> {
    events.iter().rev().find_map(|(_, event)| match event {
        SessionEvent::ToolCall(update) if update.id == ToolCallId::new("delegate") => update
            .content
            .iter()
            .flatten()
            .find_map(|content| match content {
                ToolContent::Subagent(subagent) => Some(subagent.clone()),
                _ => None,
            }),
        _ => None,
    })
}

// Covers: a workflow run a daemon session starts is driven in the daemon in
// the session's workspace, not the daemon's directory, and is listed as a
// child job of the session's job, completed once the run succeeded; each of
// its agent nodes is a subagent job whose parent is the workflow job, a
// workflow node, whose session the session does not own; the run's drive is
// nobody's child.
// Owner: daemon workflow jobs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_run_is_a_child_job_of_its_session() {
    let sandbox = Sandbox::new();
    let workflows = sandbox.workspace.join("wf");
    std::fs::create_dir_all(workflows.join("agents")).unwrap();
    std::fs::write(workflows.join("main.star"), WORKFLOW).unwrap();
    std::fs::write(workflows.join("agents/fixture.md"), WORKFLOW_AGENT).unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let call = through_codemode(
        "start",
        "workflow",
        serde_json::json!({"action": "start", "file": "wf/main.star"}),
    );
    sandbox.prompt_tool_call(&client, &session, &call).await;

    let parent = settled_job(&sandbox, &client, &session).await;
    let workflow = settled(&sandbox, &client, |job| job.parent() == Some(&parent.id)).await;
    let node = settled(&sandbox, &client, |job| job.parent() == Some(&workflow.id)).await;
    let log = sandbox.isolated.daemon_log();
    assert_eq!(
        (
            (parent.state, workflow.kind, workflow.state, workflow.error),
            (
                workflow.role,
                shown(&node),
                owned_sessions(&client, &session).await,
            ),
            (node.kind, node.state, node.error),
            (workflow.workspace, node.workspace),
        ),
        (
            (
                JobState::Completed,
                JobKind::Workflow,
                JobState::Completed,
                None
            ),
            (
                None,
                child_of(
                    ChildRole::WorkflowNode,
                    "fixture",
                    AgentRuntime::Rho,
                    "inspect the workspace"
                ),
                Vec::new(),
            ),
            (JobKind::Subagent, JobState::Completed, None),
            (sandbox.workspace.clone(), sandbox.workspace.clone()),
        ),
        "log:\n{log}"
    );
    // The run the tool started is the only one under the daemon's home.
    let runs: Vec<String> = std::fs::read_dir(sandbox.isolated.rho_home().join("workflows/runs"))
        .unwrap()
        .map(|run| run.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(workflow.workflow_run.map(|run| vec![run]), Some(runs));
}

// Covers: `/workflow:<name>` in a daemon session starts the workspace
// workflow as a child job, with no model turn: clients see the prompt and
// the start notice as the messages a later client replays from the saved
// session, under the same ids, and the turn answers with the notice, which
// names the run, as a command's answer (#1670).
// Owner: daemon session commands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_command_starts_its_run_without_a_model_turn() {
    let sandbox = Sandbox::new();
    let workflow = sandbox.workspace.join(".rho/workflows/daemon-run");
    std::fs::create_dir_all(workflow.join("agents")).unwrap();
    std::fs::write(workflow.join("workflow.star"), WORKFLOW).unwrap();
    std::fs::write(workflow.join("agents/fixture.md"), WORKFLOW_AGENT).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    let (mut watcher, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let started = sandbox
        .prompt_text(&client, &session, "/workflow:daemon-run")
        .await;
    watcher.read_until(is_state(JobState::Completed)).await;
    let parent = settled_job(&sandbox, &client, &session).await;
    let run = settled(&sandbox, &client, |job| job.parent() == Some(&parent.id)).await;
    let (mut latecomer, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    latecomer.read_until(is_state(JobState::Completed)).await;

    let shown = conversation(&watcher.events);
    let (notice, answer) = match shown.as_slice() {
        [SessionEvent::UserMessage { .. }, SessionEvent::AgentMessageChunk { text, .. }, SessionEvent::TurnEnded {
            outcome:
                TurnOutcome::Answered {
                    text: answer,
                    stop: AnswerStop::Command,
                },
            ..
        }] => (text.clone(), answer.clone()),
        _ => panic!(
            "the prompt, then the notice, then a command's answer: {shown:#?}\nlog:\n{}",
            sandbox.isolated.daemon_log()
        ),
    };
    let run_id = run.workflow_run.clone().expect("the job names its run");
    assert!(
        notice.contains(&run_id),
        "the notice names run {run_id}: {notice}"
    );
    assert_eq!(
        (started, answer, run.state),
        (Ok(()), notice.clone(), JobState::Completed),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    assert_eq!(conversation(&latecomer.events), shown);
}

// Covers: the prompts the TUI's workflow hub sends start their runs in the
// daemon too: `/workflow:plan/<plan id>` runs a saved plan as a child job,
// and `/workflow:run/<run id>` drives that same run again under a second
// job rather than starting another.
// Owner: daemon session commands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_plan_and_a_run_start_from_their_prompts() {
    let sandbox = Sandbox::new();
    let workflow = sandbox.workspace.join(".rho/workflows/daemon-run");
    std::fs::create_dir_all(workflow.join("agents")).unwrap();
    std::fs::write(workflow.join("workflow.star"), WORKFLOW).unwrap();
    std::fs::write(workflow.join("agents/fixture.md"), WORKFLOW_AGENT).unwrap();
    let planned = sandbox
        .rho("fixed")
        .args([
            "workflow",
            "plan",
            ".rho/workflows/daemon-run/workflow.star",
            "--output",
            "json",
        ])
        .stdout(Stdio::piped())
        .output()
        .unwrap();
    let planned: serde_json::Value = serde_json::from_slice(&planned.stdout)
        .unwrap_or_else(|error| panic!("{error}: {planned:?}"));
    let plan = planned["manifest"]["plan_id"].as_str().unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    let workflow_runs = async || -> Vec<(Option<String>, JobState)> {
        let jobs = client
            .request::<JobList>(&JobListParams::default())
            .await
            .unwrap();
        jobs.jobs
            .into_iter()
            .filter(|job| job.kind == JobKind::Workflow)
            .map(|job| (job.workflow_run, job.state))
            .collect()
    };

    let from_plan = sandbox
        .prompt_text(&client, &session, &format!("/workflow:plan/{plan}"))
        .await;
    let first = settled(&sandbox, &client, |job| job.kind == JobKind::Workflow).await;
    let run = first.workflow_run.clone().expect("the job names its run");
    settled_job(&sandbox, &client, &session).await;
    let again = sandbox
        .prompt_text(&client, &session, &format!("/workflow:run/{run}"))
        .await;
    sandbox
        .poll_until("both drives to end", async || {
            let runs = workflow_runs().await;
            (runs.len() == 2 && runs.iter().all(|(_, state)| *state == JobState::Completed))
                .then_some(())
        })
        .await;

    assert_eq!(
        (from_plan, again, workflow_runs().await),
        (
            Ok(()),
            Ok(()),
            vec![
                (Some(run.clone()), JobState::Completed),
                (Some(run), JobState::Completed)
            ]
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a turn cancelled through `rho/session/cancel` is recorded
// cancelled; a turn the daemon's stop interrupts is recorded interrupted,
// within `rho daemon stop`'s wait; a turn whose daemon died (`kill -9`) is
// recorded interrupted by the next daemon. Either way the session comes back
// (#1661): an attach reopens it, in its workspace, replaying its saved
// conversation and its job's state, of the turn the prompt was answered
// with, and the next prompt continues it on the same job. The ended turn's
// prompt, sent again with its idempotency key, as a client does that never
// heard the answer, starts no second turn and answers with the same turn,
// by the next daemon too (#1777).
// Owner: daemon session hosting and job records.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_ended_early_is_recorded_and_its_session_continues() {
    let cases = [
        (Ending::Cancel, JobState::Cancelled),
        (Ending::Stop, JobState::Interrupted),
        (Ending::Kill, JobState::Interrupted),
    ];
    for (ending, expected_state) in cases {
        let sandbox = Sandbox::new();
        // The fixture holds each turn until it is cancelled.
        let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("delay"), &[]).await;
        let session = sandbox.new_session(&client).await;
        let turn = sandbox
            .prompt_keyed(&client, &session, "hello", Some("k1"))
            .await
            .unwrap_or_else(|error| panic!("{ending:?}: the prompt was refused: {error:?}"));
        let jobs_of_session = async |client: &Client| -> Vec<JobId> {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            jobs.jobs
                .into_iter()
                .filter(|job| job.session.as_ref() == Some(&session))
                .map(|job| job.id)
                .collect()
        };
        let job = jobs_of_session(&client).await;

        let client = match ending {
            Ending::Cancel => {
                client
                    .request::<SessionCancel>(&SessionCancelParams::new(session.clone()))
                    .await
                    .unwrap();
                client
            }
            Ending::Stop => {
                drop(client);
                let stop = sandbox
                    .rho("delay")
                    .args(["daemon", "stop"])
                    .status()
                    .unwrap();
                assert!(
                    stop.success(),
                    "{ending:?}: log:\n{}",
                    sandbox.isolated.daemon_log()
                );
                daemon.wait().unwrap();
                sandbox.start_daemon("delay").await
            }
            Ending::Kill => {
                drop(client);
                // The kernel releases its lock when it exits, which the
                // wait guarantees happened, so the next daemon can take it.
                daemon.kill().unwrap();
                daemon.wait().unwrap();
                sandbox.start_daemon("delay").await
            }
        };
        let state = settled_job(&sandbox, &client, &session).await.state;
        let sent_again = sandbox
            .prompt_keyed(&client, &session, "hello", Some("k1"))
            .await;
        // A second turn would run until cancelled, as the fixture holds it.
        let state_once_sent_again = client
            .request::<JobList>(&JobListParams::default())
            .await
            .unwrap()
            .jobs
            .into_iter()
            .find(|job| job.session.as_ref() == Some(&session))
            .map(|job| job.state);
        let (mut follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        follower
            .read_until(|event| matches!(event, SessionEvent::UserMessage { .. }))
            .await;
        let next_prompt = sandbox.prompt(&client, &session).await;

        assert_eq!(
            (
                state,
                (sent_again, state_once_sent_again),
                attached.replay,
                attached.workspace,
                (attached.state, attached.turn),
                next_prompt,
                jobs_of_session(&client).await,
            ),
            (
                expected_state,
                (Ok(turn.clone()), Some(expected_state)),
                Replay::Reset,
                sandbox.workspace.clone(),
                (expected_state, Some(turn)),
                Ok(()),
                job,
            ),
            "{ending:?}: log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a prompt's idempotency key names the user message it saved, not
// only the session's latest turn: sent again after another turn, and after
// the daemon restarted, it starts nothing and answers with the first
// prompt's turn and message, the id a replay gives that message. The
// latest turn's key, a `/compact` that saved no message, names its
// message across the restart too.
// Owner: daemon prompt keys (`sessions/prompt_keys.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_key_names_its_saved_message_across_turns_and_restarts() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let session = sandbox.new_session(&client).await;
    let prompts = [("first", "k1"), ("second", "k2"), ("/compact", "k3")];
    let mut first = Vec::new();
    for (text, key) in prompts {
        let answered = sandbox.prompt_answered(&client, &session, text, Some(key));
        first.push(answered.await.unwrap());
        settled_job(&sandbox, &client, &session).await;
    }
    let again = sandbox
        .prompt_answered(&client, &session, "first", Some("k1"))
        .await;

    drop(client);
    let stop = sandbox
        .rho("tool-call")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let mut after_restart = Vec::new();
    for (text, key) in prompts {
        let answered = sandbox.prompt_answered(&client, &session, text, Some(key));
        after_restart.push(answered.await);
    }
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    // The reopened feed ends its replay with how the last turn ended.
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let replayed: Vec<_> = follower
        .events
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::UserMessage { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect();

    let sent_again = |first: &SessionPromptResponse| {
        SessionPromptResponse::retry(first.turn.clone(), first.message.clone())
    };
    assert_eq!(
        (
            first
                .iter()
                .map(|first| first.sent_again)
                .collect::<Vec<_>>(),
            again,
            after_restart,
            replayed,
        ),
        (
            vec![false, false, false],
            Ok(sent_again(&first[0])),
            first.iter().map(|first| Ok(sent_again(first))).collect(),
            first[..2]
                .iter()
                .filter_map(|first| first.message.clone())
                .collect(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session no daemon ran, saved by a foreground `rho run`, is
// refused as in use while that run has it open; once the run is gone, an
// attach reopens it (#1661) in its own workspace, on a new session job that
// has run no turn yet, replaying its saved conversation, and it takes the
// next prompt.
// Owner: daemon session reopening.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_another_process_saved_reopens_once_it_lets_go() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("delay").await;
    // The fixture's model call waits, so the run holds its session open.
    let mut run = tokio::process::Command::from(sandbox.rho("delay"));
    run.args(["run", "--output", "jsonl", "hello"])
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    let mut run = run.spawn().unwrap();
    let mut lines = BufReader::new(run.stdout.take().unwrap()).lines();
    let started = tokio::time::timeout(DEADLINE, lines.next_line())
        .await
        .expect("the run starts")
        .unwrap()
        .expect("the run writes run_started");
    let started: serde_json::Value = serde_json::from_str(&started).unwrap();
    let session = SessionId::new(started["session"].as_str().unwrap());
    sandbox
        .poll_until("the run to save its prompt", async || {
            sandbox.saved_a_user_message(&session).then_some(())
        })
        .await;
    let attach = async |client: &Client| {
        client
            .request::<SessionAttach>(&SessionAttachParams::new(
                session.clone(),
                sandbox.client_environment(),
            ))
            .await
            .map(|_| ())
            .map_err(|error| error.error_code())
    };
    let in_use = attach(&client).await;

    run.kill().await.unwrap();
    let (mut follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::UserMessage { .. }))
        .await;
    let jobs: Vec<_> = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap()
        .jobs
        .into_iter()
        .filter(|job| job.session.as_ref() == Some(&session))
        .map(|job| (job.kind, job.state))
        .collect();
    let next_prompt = sandbox.prompt(&client, &session).await;

    assert_eq!(
        (
            in_use,
            attached.workspace,
            attached.state,
            jobs,
            next_prompt
        ),
        (
            Err(Some(ErrorCode::SessionInUse)),
            sandbox.workspace.clone(),
            JobState::Idle,
            vec![(JobKind::Session, JobState::Idle)],
            Ok(())
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session that sits idle, with no turn under way and no client
// attached, past `--unload-idle-after` is unloaded, letting go of its file
// so another process can take it, here `rho sessions rm`; one a client
// follows, idle as long, stays loaded and held (#1661).
// Owner: daemon idle session unload.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_session_is_unloaded_and_its_file_let_go() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    // Saved, so another process finds it.
    let saved_session = async || {
        let session = sandbox.new_session(&client).await;
        sandbox.prompt(&client, &session).await.unwrap();
        settled_job(&sandbox, &client, &session).await;
        session
    };
    // First, so without its follower it would unload no later than the other.
    let followed = saved_session().await;
    let (_follower, _) = Follower::attach(&sandbox, &followed, Vec::new(), None).await;
    let idle = saved_session().await;
    let delete = |session: &SessionId| {
        sandbox
            .rho("fixed")
            .args(["sessions", "rm", "--yes", session.as_str()])
            .status()
            .unwrap()
            .success()
    };

    sandbox
        .poll_until("the daemon to let the idle session go", async || {
            delete(&idle).then_some(())
        })
        .await;
    let followed_deleted = delete(&followed);

    assert!(!followed_deleted, "log:\n{}", sandbox.isolated.daemon_log());
}

/// A client following one session's events on its own connection, as a
/// frontend does: it keeps the events it has, by seq, and skips any it
/// already has, so a resumed stream continues its view without repeats.
pub(super) struct Follower {
    client: Client,
    notifications: Notifications,
    session: SessionId,
    stream: StreamId,
    pub(super) events: Vec<(Seq, SessionEvent)>,
}

impl Follower {
    /// Connects and attaches to `session`, resuming after `after` when
    /// given; returns the follower and how the daemon answered the attach.
    pub(super) async fn attach(
        sandbox: &Sandbox,
        session: &SessionId,
        events: Vec<(Seq, SessionEvent)>,
        after: Option<Cursor>,
    ) -> (Self, SessionAttachResponse) {
        Self::attach_with_setup(sandbox, session, events, after, SessionSetup::default()).await
    }

    /// [`Self::attach`], as a client whose attach carries `setup`.
    pub(super) async fn attach_with_setup(
        sandbox: &Sandbox,
        session: &SessionId,
        events: Vec<(Seq, SessionEvent)>,
        after: Option<Cursor>,
        setup: SessionSetup,
    ) -> (Self, SessionAttachResponse) {
        let (client, notifications) = sandbox.connect_following().await;
        let attached = client
            .request::<SessionAttach>(
                &SessionAttachParams::new(session.clone(), sandbox.client_environment())
                    .with_after(after)
                    .with_setup(setup),
            )
            .await
            .unwrap();
        let follower = Self {
            client,
            notifications,
            session: session.clone(),
            stream: attached.stream.clone(),
            events,
        };
        (follower, attached)
    }

    pub(super) fn session(&self) -> &SessionId {
        &self.session
    }

    /// Where the follower is: the last event it has.
    fn cursor(&self) -> Cursor {
        let (seq, _) = self.events.last().expect("the follower has an event");
        Cursor {
            stream: self.stream.clone(),
            seq: *seq,
        }
    }

    /// The next notification, or `None` once the daemon closed the
    /// connection.
    async fn next_notification(&mut self) -> Option<DaemonNotification> {
        tokio::time::timeout(DEADLINE, self.notifications.recv())
            .await
            .expect("the daemon sends a notification or closes")
    }

    /// Reads events until one satisfies `done`.
    pub(super) async fn read_until(&mut self, done: impl Fn(&SessionEvent) -> bool) {
        loop {
            let notification = tokio::time::timeout(DEADLINE, self.notifications.recv())
                .await
                .expect("the daemon sends the session's next event")
                .expect("the connection stays open");
            let DaemonNotification::SessionEvent(params) = notification else {
                panic!("expected a session event, got {notification:?}");
            };
            assert_eq!(params.session, self.session);
            let seen = self.events.last().map(|(seq, _)| *seq);
            // A reset's transcript is at seq 0 but its last event, so a cold
            // follower takes equal seqs as they come.
            if seen.is_some_and(|seen| params.seq < seen) {
                continue;
            }
            let finished = done(&params.event);
            self.events.push((params.seq, params.event));
            if finished {
                return;
            }
        }
    }

    /// Detaches from the session, then leaves, as a closing frontend does.
    pub(super) async fn leave(self) -> Vec<(Seq, SessionEvent)> {
        self.client
            .request::<SessionDetach>(&SessionDetachParams {
                session: self.session.clone(),
            })
            .await
            .unwrap();
        self.events
    }
}

pub(super) fn is_state(state: JobState) -> impl Fn(&SessionEvent) -> bool {
    move |event| matches!(event, SessionEvent::State { state: got, .. } if *got == state)
}

/// What a conversation shows: its events without job states, model
/// requests, context usage, titles, options, background work, activity,
/// agent, and pull requests, which describe the session as it was when
/// they were sent.
fn conversation(events: &[(Seq, SessionEvent)]) -> Vec<SessionEvent> {
    events
        .iter()
        .map(|(_, event)| event.clone())
        .filter(|event| {
            !matches!(
                event,
                SessionEvent::State { .. }
                    | SessionEvent::ProviderRequest
                    | SessionEvent::Usage { .. }
                    | SessionEvent::TokenUsage(_)
                    | SessionEvent::TitleChanged { .. }
                    | SessionEvent::OptionsChanged { .. }
                    | SessionEvent::Background { .. }
                    | SessionEvent::Activity { .. }
                    | SessionEvent::Agent { .. }
                    | SessionEvent::StartedSessionDefaults(_)
                    | SessionEvent::Engine { .. }
                    | SessionEvent::PullRequests { .. }
                    | SessionEvent::Browser { .. }
            )
        })
        .collect()
}

// Covers: two clients follow one turn; one detaches and leaves mid-turn,
// the turn goes on, and it comes back with its cursor to the events it
// missed and no repeats, so both hold the same events under the same seqs.
// One that first attaches while the turn runs, its prompt already on file,
// sees the turn as the others do, not as one cut off.
// A client that first attaches after the turn saved resets to the same
// conversation, replayed from the saved session, under the same message
// ids, plus how the saved turn ended. When the daemon stops, an attached
// client is told why it was detached (#1657), then, last, that the daemon
// stops rather than restarts (#1995).
// Owner: daemon session event feed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clients_that_leave_and_come_back_see_the_same_turn() {
    let sandbox = Sandbox::new();
    // The fixture holds the turn until it is cancelled.
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("delay"), &[]).await;
    let session = sandbox.new_session(&client).await;
    let (mut watcher, watched) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let (mut leaver, ..) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    assert_eq!(sandbox.prompt(&client, &session).await, Ok(()));
    let saved_prompt = |event: &SessionEvent| matches!(event, SessionEvent::UserMessage { .. });
    leaver.read_until(saved_prompt).await;
    let cursor = leaver.cursor();
    let kept = leaver.leave().await;
    sandbox
        .poll_until("the turn to save its prompt", async || {
            sandbox.saved_a_user_message(&session).then_some(())
        })
        .await;
    let (mut joiner, joined) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    client
        .request::<SessionCancel>(&SessionCancelParams::new(session.clone()))
        .await
        .unwrap();
    watcher.read_until(is_state(JobState::Cancelled)).await;
    joiner.read_until(is_state(JobState::Cancelled)).await;

    let (mut leaver, resumed) = Follower::attach(&sandbox, &session, kept, Some(cursor)).await;
    leaver.read_until(is_state(JobState::Cancelled)).await;
    let (mut latecomer, late) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    latecomer.read_until(is_state(JobState::Cancelled)).await;

    // The watcher's reset starts with the session's agent, what the
    // sessions it starts open with, and what runs it, which no saved row
    // holds, at seq 0; the stream numbers every event after them.
    let (head, rest) = watcher.events.split_at(3);
    let (engine, head) = head.split_last().unwrap();
    let seqs: Vec<u64> = rest.iter().map(|(seq, _)| seq.0).collect();
    assert!(
        matches!(
            engine,
            (
                Seq(0),
                SessionEvent::Engine {
                    engine: AgentRuntime::Rho,
                    ..
                }
            )
        ),
        "{engine:?}"
    );
    assert_eq!(
        (head.to_vec(), seqs.clone()),
        (
            vec![
                (
                    Seq(0),
                    SessionEvent::Agent {
                        id: "default".into()
                    }
                ),
                (
                    Seq(0),
                    SessionEvent::StartedSessionDefaults(Default::default())
                ),
            ],
            (1..=seqs.len() as u64).collect::<Vec<_>>(),
        ),
        "the stream numbers every event once, in order"
    );
    assert_eq!(
        (
            (watched.replay, watched.state),
            (resumed.replay, resumed.state),
            late.replay
        ),
        (
            (Replay::Reset, JobState::Idle),
            (Replay::Tail, JobState::Cancelled),
            Replay::Reset
        )
    );
    assert_eq!(
        leaver.events,
        watcher.events,
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    assert_eq!(
        (joined.state, conversation(&joiner.events)),
        (JobState::Running, conversation(&watcher.events)),
        "a turn under way has no end yet"
    );
    let (saved_ends, replayed): (Vec<_>, Vec<_>) = conversation(&latecomer.events)
        .into_iter()
        .partition(|event| matches!(event, SessionEvent::PastTurnEnd { .. }));
    assert_eq!(replayed, conversation(&watcher.events));
    assert!(
        matches!(
            saved_ends[..],
            [SessionEvent::PastTurnEnd {
                end: PastEnd::Stopped,
                error: None,
                ..
            }]
        ),
        "the saved turn's end: {saved_ends:?}"
    );
    assert!(
        conversation(&watcher.events)
            .iter()
            .any(|event| matches!(event, SessionEvent::UserMessage { .. })),
        "the turn showed its prompt: {:#?}",
        watcher.events
    );
    assert!(
        matches!(
            conversation(&watcher.events).last(),
            Some(SessionEvent::TurnEnded {
                outcome: TurnOutcome::Cancelled,
                ..
            })
        ),
        "the turn ended cancelled"
    );

    // The cancelled turn left nothing to wake the session for, so it settles.
    assert!(
        matches!(
            watcher.next_notification().await,
            Some(DaemonNotification::SessionEvent(SessionEventParams {
                event: SessionEvent::Activity {
                    state: SessionActivity::Settled
                },
                ..
            }))
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    let stop = sandbox
        .rho("delay")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    assert_eq!(
        [
            watcher.next_notification().await,
            watcher.next_notification().await,
            watcher.next_notification().await,
        ],
        [
            Some(DaemonNotification::SessionDetached(SessionDetachedParams {
                session: session.clone(),
                reason: DetachReason::DaemonStopping,
            })),
            Some(DaemonNotification::DaemonStopping(
                DaemonStoppingParams::new(DaemonEnding::Stop)
            )),
            None,
        ],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    daemon.wait().unwrap();
}

fn test_client() -> ClientInfo {
    ClientInfo {
        name: "daemon-sessions-test".into(),
        version: "0".into(),
    }
}

/// Answers `request` of `session` with `answer` on `client`.
pub(super) async fn answer(
    client: &Client,
    session: &SessionId,
    request: InputRequestId,
    answer: InputAnswer,
) -> Result<(), Option<ErrorCode>> {
    let params = SessionAnswerParams::new(session.clone(), request, answer);
    answer_query(client, &params).await
}

/// Sends `query`, an answer that may echo a push's fingerprint, and returns
/// the error code a refusal carries.
pub(super) async fn answer_query(
    client: &Client,
    query: &rho_protocol::SessionAnswerParams,
) -> Result<(), Option<ErrorCode>> {
    client
        .request::<rho_protocol::methods::SessionAnswer>(query)
        .await
        .map(|_| ())
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => error.error_code(),
            error => panic!("answer failed outside the protocol: {error}"),
        })
}

/// Starts a supervised daemon and prompts a new session's turn to `write`
/// `note.txt`, which waits for approval with nobody attached.
pub(super) async fn prompt_a_supervised_write(sandbox: &Sandbox) -> (Client, SessionId) {
    sandbox.set_permission_mode("supervised");
    // The fixture makes the call the prompt spells out as JSON.
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let call = serde_json::json!({
        "id": "edit",
        "name": "write",
        "arguments": {"path": "note.txt", "content": "approved"},
    });
    sandbox.prompt_tool_call(&client, &session, &call).await;
    (client, session)
}

// Covers: `rho/job/list` tells what the daemon follows of a loaded
// session's job without an attach: the model it runs on, the turn's time
// under way, and the request it waits on, the same one an attach reports,
// which a client that never attached answers by it (#1668).
// Owner: daemon job list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_job_list_tells_what_a_waiting_job_asks() {
    let sandbox = Sandbox::new();
    let (client, session) = prompt_a_supervised_write(&sandbox).await;
    let waiting = sandbox
        .poll_until("the turn to ask", async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            jobs.jobs.into_iter().find(|job| {
                job.session.as_ref() == Some(&session) && job.state == JobState::WaitingForInput
            })
        })
        .await;
    let live = waiting.live.expect("the daemon follows a loaded session");
    let (_follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    assert_eq!(
        (
            live.model,
            live.inputs.clone(),
            live.turn_elapsed_ms.is_some(),
        ),
        (attached.options.model.current, attached.inputs, true),
    );
    let request = live.inputs.first().expect("the request is open").id;
    assert_eq!(
        answer(&client, &session, request, InputAnswer::AllowOnce).await,
        Ok(())
    );
    let job = settled_job(&sandbox, &client, &session).await;
    assert_eq!(
        (job.state, job.live.map(|live| live.inputs)),
        (JobState::Completed, Some(Vec::new())),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session a later daemon reopens lists the context its saved
// conversation fills before it runs another turn, with no cost as none of its
// requests had a price; until it is reopened the daemon follows nothing of its
// job.
// Owner: daemon job list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_session_lists_its_context() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let session = sandbox.new_session(&client).await;
    assert_eq!(sandbox.prompt(&client, &session).await, Ok(()));
    settled_job(&sandbox, &client, &session).await;
    drop(client);
    let stop = sandbox
        .rho("fixed")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();

    let client = sandbox.start_daemon("fixed").await;
    let unloaded = settled_job(&sandbox, &client, &session).await.live;
    let (_follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let usage = settled_job(&sandbox, &client, &session)
        .await
        .live
        .and_then(|live| live.usage);

    assert_eq!(
        (
            unloaded,
            usage.map(|usage| (usage.used_tokens > 0, usage.cost_usd_micros)),
        ),
        (None, Some((true, None))),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a supervised turn's approval, asked while no client is attached,
// waits in the daemon with the job waiting for input; a client that
// attaches later is told the open request in its attach response and
// answers it, every attached client learns it was answered, a second answer
// finds it no longer open, and the turn goes on with the answer (#1660).
// Owner: daemon input requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approval_waits_for_any_client_to_answer() {
    let sandbox = Sandbox::new();
    let (client, session) = prompt_a_supervised_write(&sandbox).await;
    // Nobody is attached while the turn asks.
    sandbox
        .poll_until("the turn to ask", async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            jobs.jobs.into_iter().find(|job| {
                job.session.as_ref() == Some(&session) && job.state == JobState::WaitingForInput
            })
        })
        .await;

    let (mut answerer, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let request = attached
        .inputs
        .first()
        .expect("the request is open")
        .clone();
    let first = answer(
        &answerer.client,
        &session,
        request.id,
        InputAnswer::AllowOnce,
    )
    .await;
    answerer
        .read_until(|event| matches!(event, SessionEvent::InputResolved { .. }))
        .await;
    let second = answer(
        &client,
        &session,
        request.id,
        InputAnswer::Deny { reason: None },
    )
    .await;
    let job = settled_job(&sandbox, &client, &session).await;

    // The policy words its reason; the rest is what the call asked for.
    let reason = match &request.ask {
        Ask::Approval(approval) => approval.reason.clone(),
        ask => panic!("a write asks for approval: {ask:?}"),
    };
    assert_eq!(
        (
            attached.inputs.clone(),
            attached.state,
            first,
            answerer.events.last().map(|(_, event)| event.clone()),
            second,
            job.state,
            std::fs::read_to_string(sandbox.workspace.join("note.txt")).ok(),
        ),
        (
            vec![InputRequest {
                id: request.id,
                ask: Ask::Approval(ApprovalAsk {
                    source: ApprovalSource::BuiltInTool {
                        name: "write".into(),
                    },
                    operation: Operation::WritePath {
                        path: sandbox.resolved_workspace().join("note.txt"),
                        scope: PathScope::Workspace,
                    },
                    reason,
                }),
                tool_call: Some(ToolCallId::new("edit")),
                timeout: None,
                asker: rho_protocol::InputAsker::Turn,
                subagent: None,
                told_starter: false,
                held_by: None,
            }],
            JobState::WaitingForInput,
            Ok(()),
            Some(SessionEvent::InputResolved {
                id: request.id,
                resolution: Resolution::Answered,
            }),
            Err(Some(ErrorCode::InputNotOpen)),
            JobState::Completed,
            Some("approved".to_owned()),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: the daemon refuses an answer and a hold from a connection that
// declared an agent's session control, as `rho mcp serve` and the
// `sessions` tool do, as `CapabilityRequired`; the request
// stays open and nothing is written, and a frontend then answers it (#1780).
// Owner: daemon connection capabilities.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_connection_can_neither_answer_nor_hold_an_approval() {
    let sandbox = Sandbox::new();
    let (client, session) = prompt_a_supervised_write(&sandbox).await;
    let waiting = async || {
        let jobs = client
            .request::<JobList>(&JobListParams::default())
            .await
            .unwrap();
        jobs.jobs.into_iter().find(|job| {
            job.session.as_ref() == Some(&session) && job.state == JobState::WaitingForInput
        })
    };
    sandbox.poll_until("the turn to ask", waiting).await;
    let (_follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let request = attached.inputs.first().expect("the request is open").id;
    let agent = sandbox.connect_as_agent().await;
    let refusal = |refused: ClientError| match refused {
        ClientError::Rpc { error, .. } => error.error_code(),
        error => panic!("refused outside the protocol: {error}"),
    };

    let answered = agent
        .request::<SessionAnswer>(&SessionAnswerParams::new(
            session.clone(),
            request,
            InputAnswer::AllowOnce,
        ))
        .await
        .map(drop)
        .map_err(refusal);
    let held = agent
        .request::<SessionHold>(&SessionHoldParams {
            session: session.clone(),
            request,
        })
        .await
        .map(drop)
        .map_err(refusal);
    let after_the_agent = (
        waiting().await.map(|job| job.state),
        sandbox.workspace.join("note.txt").exists(),
    );
    let by_a_frontend = answer(&client, &session, request, InputAnswer::AllowOnce).await;
    let job = settled_job(&sandbox, &client, &session).await;

    assert_eq!(
        (answered, held, after_the_agent, by_a_frontend, job.state),
        (
            Err(Some(ErrorCode::CapabilityRequired)),
            Err(Some(ErrorCode::CapabilityRequired)),
            (Some(JobState::WaitingForInput), false),
            Ok(()),
            JobState::Completed,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a daemon session's turn that waits for a person with nobody
// attached runs the user's `input_requested` hooks, which name the session
// and what it asks, so a user away from every client can be told (#1660).
// Owner: daemon input requests.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_asks_tells_the_hooks() {
    let sandbox = Sandbox::new();
    let home = sandbox.isolated.rho_home();
    let events = home.join("asked.jsonl");
    let hook = home.join("on-input-requested");
    rho_tui_pty::write_program(
        &hook,
        &format!("#!/bin/sh\ncat >> '{}'\n", events.display()),
    );
    std::fs::write(
        home.join("hooks.toml"),
        format!(
            "version = 1\n\n[[hook]]\nid = \"notify\"\non = \"input_requested\"\ncommand = [\"{}\"]\ntimeout = \"5s\"\n",
            hook.display()
        ),
    )
    .unwrap();
    let (_client, session) = prompt_a_supervised_write(&sandbox).await;

    let event: serde_json::Value = sandbox
        .poll_until("the hook to run", async || {
            let written = std::fs::read_to_string(&events).ok()?;
            serde_json::from_str(written.lines().next()?).ok()
        })
        .await;

    assert_eq!(
        (
            &event["event"],
            &event["identity"]["session_id"],
            &event["payload"]["kind"],
            event["payload"]["summary"]
                .as_str()
                .is_some_and(|summary| !summary.is_empty()),
        ),
        (
            &serde_json::json!("input_requested"),
            &serde_json::json!(session.as_str()),
            &serde_json::json!("approval"),
            true,
        ),
        "event: {event:#}\nlog:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// A sandbox whose config sets `[questionnaire] timeout_seconds`.
fn sandbox_with_question_timeout(seconds: u64) -> Sandbox {
    let sandbox = Sandbox::new();
    sandbox.set_config(
        "bypass",
        &format!("[questionnaire]\ntimeout_seconds = {seconds}\n"),
    );
    sandbox
}

/// Prompts `session` to ask which color, with `Blue` as its fallback
/// answer and `assumption` as the form's, if any, through the `tool-call`
/// fixture; with `size`, also which size, with no fallback.
async fn ask_color_with_fallback(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    size: AskSize,
    assumption: Option<&str>,
) {
    let mut questions = vec![serde_json::json!({
        "id": "color",
        "question": "Which color?",
        "choices": ["Red", "Blue"],
        "if_unanswered": "blue",
    })];
    if size == AskSize::Too {
        questions.push(serde_json::json!({
            "id": "size",
            "question": "Which size?",
            "choices": ["S", "L"],
        }));
    }
    let mut arguments = serde_json::json!({"questions": questions});
    if let Some(assumption) = assumption {
        arguments["assumption"] = assumption.into();
    }
    let call = serde_json::json!({"id": "ask", "name": "questionnaire", "arguments": arguments});
    sandbox.prompt_tool_call(client, session, &call).await;
}

/// Whether [`ask_color_with_fallback`] also asks the size, which has no
/// fallback answer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AskSize {
    Not,
    Too,
}

pub(super) fn blue() -> InputAnswer {
    InputAnswer::Answers {
        answers: [("color".to_owned(), vec!["Blue".to_owned()])].into(),
    }
}

/// Reads until the color question's tool call completes, and returns its
/// result as JSON.
async fn color_result(follower: &mut Follower) -> serde_json::Value {
    let ask = ToolCallId::new("ask");
    follower
        .read_until(|event| {
            matches!(event, SessionEvent::ToolCall(update)
                if update.id == ask && update.status == Some(ToolStatus::Completed))
        })
        .await;
    let text: String = follower
        .events
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::ToolCall(update) if update.id == ask => update.content.clone(),
            _ => None,
        })
        .flatten()
        .filter_map(|content| match content {
            ToolContent::Text { text } => Some(text),
            _ => None,
        })
        .collect();
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{error}: {text}"))
}

/// The first input request `events` open.
pub(super) fn first_request(events: &[(Seq, SessionEvent)]) -> InputRequest {
    events
        .iter()
        .find_map(|(_, event)| match event {
            SessionEvent::InputRequested { request } => Some((**request).clone()),
            _ => None,
        })
        .expect("a request opened")
}

fn resolutions(events: &[(Seq, SessionEvent)]) -> Vec<Resolution> {
    events
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::InputResolved { resolution, .. } => Some(*resolution),
            _ => None,
        })
        .collect()
}

// Covers: a question whose agent offered fallback answers for every
// question tells clients with what it will be answered, and the agent's
// assumption only when the model gave one (the reason line older clients
// show falls back to the answers), and, with nobody answering, the daemon
// answers it with the fallback when the timeout passes: clients see it time
// out, and the turn carries on with a tool result that tells the model the
// user did not answer (#1660).
// Owner: daemon input requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_nobody_answers_times_out_with_its_fallback() {
    for (assumption, reason) in [(Some("either works"), "either works"), (None, "Blue")] {
        // The shortest timeout the config takes.
        let sandbox = sandbox_with_question_timeout(1);
        let client = sandbox.start_daemon("tool-call").await;
        let session = sandbox.new_session(&client).await;
        let (mut watcher, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        ask_color_with_fallback(&sandbox, &client, &session, AskSize::Not, assumption).await;

        let result = color_result(&mut watcher).await;
        let job = settled(&sandbox, &client, |job| {
            job.session.as_ref() == Some(&session)
        })
        .await;
        let timeout = first_request(&watcher.events)
            .timeout
            .map(|timeout| (timeout.answer, timeout.reason, timeout.assumption));

        assert_eq!(
            (timeout, resolutions(&watcher.events), result, job.state),
            (
                Some((blue(), reason.to_owned(), assumption.map(str::to_owned))),
                vec![Resolution::TimedOut],
                serde_json::json!({
                    "answers": [{"id": "color", "answer": "Blue"}],
                    "source": "timeout_fallback",
                    "note": "The user did not answer before the form expired. These are your own if_unanswered answers, not the user's: carry on with your assumption, and say what you assumed so the user can correct it.",
                }),
                JobState::Completed,
            ),
            "assumption {assumption:?}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: `rho/session/hold` stops a question's timeout: attached clients
// see `input_held`, a client that attaches later finds the request without
// a timeout, and the user's answer then reaches the tool as their own
// (#1660).
// Owner: daemon input requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_question_waits_for_the_users_answer() {
    // Far longer than the test, so the hold always comes first.
    let sandbox = sandbox_with_question_timeout(3600);
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (mut watcher, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    ask_color_with_fallback(
        &sandbox,
        &client,
        &session,
        AskSize::Not,
        Some("either works"),
    )
    .await;
    watcher
        .read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
        .await;
    let request = first_request(&watcher.events).id;

    client
        .request::<SessionHold>(&SessionHoldParams {
            session: session.clone(),
            request,
        })
        .await
        .unwrap();
    watcher
        .read_until(|event| matches!(event, SessionEvent::InputHeld { .. }))
        .await;
    let (_late, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let answered = answer(&client, &session, request, blue()).await;
    let result = color_result(&mut watcher).await;

    assert_eq!(
        (
            attached
                .inputs
                .iter()
                .map(|request| (request.id, request.timeout.clone()))
                .collect::<Vec<_>>(),
            answered,
            resolutions(&watcher.events),
            result,
        ),
        (
            vec![(request, None)],
            Ok(()),
            vec![Resolution::Answered],
            serde_json::json!({
                "answers": [{"id": "color", "answer": "Blue"}],
                "source": "user",
            }),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a form whose agent left a required question without a fallback
// answer never times out, even in a session whose questions expire after a
// second: it opens without a timeout and takes the user's answer (#1660).
// Owner: daemon input requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_without_a_fallback_for_every_question_waits() {
    let sandbox = sandbox_with_question_timeout(1);
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (mut watcher, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    ask_color_with_fallback(
        &sandbox,
        &client,
        &session,
        AskSize::Too,
        Some("either works"),
    )
    .await;
    watcher
        .read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
        .await;
    let request = first_request(&watcher.events);
    let both = InputAnswer::Answers {
        answers: [
            ("color".to_owned(), vec!["Red".to_owned()]),
            ("size".to_owned(), vec!["L".to_owned()]),
        ]
        .into(),
    };
    let answered = answer(&client, &session, request.id, both).await;
    let result = color_result(&mut watcher).await;

    assert_eq!(
        (
            request.timeout,
            answered,
            resolutions(&watcher.events),
            result
        ),
        (
            None,
            Ok(()),
            vec![Resolution::Answered],
            serde_json::json!({
                "answers": [
                    {"id": "color", "answer": "Red"},
                    {"id": "size", "answer": "L"},
                ],
                "source": "user",
            }),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// `path` canonicalized, on Windows without the verbatim prefix, as the
/// daemon shows the paths it resolved.
pub(super) fn plain_canonical(path: &Path) -> PathBuf {
    let path = path.canonicalize().unwrap();
    #[cfg(windows)]
    let path = PathBuf::from(
        path.to_str()
            .and_then(|path| path.strip_prefix(r"\\?\"))
            .expect("a canonical path on a drive"),
    );
    path
}

/// Starts `command`, a `rho daemon run`, in a process group of its own, as
/// rho starts a daemon a client needs. A signal to the test's group, as a
/// stopped or timed-out test run sends, then leaves the daemon to its
/// sandbox's owner lock (`RHO_TEST_OWNER_LOCK`): it stops gracefully once
/// the test is gone and ends the tool processes its sessions started, which
/// a kill would orphan.
pub(super) fn own_process_group(command: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(windows)]
    let _ = command;
}
