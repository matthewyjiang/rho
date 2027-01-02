//! Agents of rho's, such as `lead`, in sessions on Claude Code, through the
//! real binary and daemon and a scripted `claude-agent-acp` (ACP v2). The
//! adapter's shim plays one script per process, so per turn, named for the
//! session's folder and the turn's number. It waits for a turn's script, so
//! a test can write one from what an earlier turn told it.

use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionAttach, SessionConfigure, SessionListDetailed, SessionNewQueried},
    Client, ClientEnvironment, ClientError, ErrorCode, IdleWake, JobListParams, JobState,
    JobSummary, SessionAttachParams, SessionChange, SessionConfigureParams, SessionId,
    SessionListParams, SessionOptions, SessionSetup,
};
use serde_json::{json, Value};

use super::{
    acp_sessions::{journaled, on_claude_code, prompt, Part},
    git_repo::init_repo,
    sessions::{settled_job, Sandbox},
};

#[path = "daemon_acp_leads_dirs.rs"]
mod dirs;
#[path = "daemon_acp_leads_outage.rs"]
mod outage;
#[cfg(unix)]
#[path = "daemon_acp_leads_processes.rs"]
mod processes;
#[path = "daemon_acp_leads_reports.rs"]
mod reports;
#[path = "daemon_acp_leads_return.rs"]
mod returns;
#[path = "daemon_acp_leads_runtimes.rs"]
mod runtimes;
#[path = "daemon_acp_leads_subagents.rs"]
mod subagents;
#[path = "daemon_acp_leads_switch.rs"]
mod switch;
#[path = "daemon_acp_leads_workers.rs"]
mod workers;

/// A sandbox whose clients find the scripted adapter on their `PATH`.
struct Stage {
    sandbox: Sandbox,
    /// Holds the adapter, and each turn's script and journal.
    root: PathBuf,
    environment: ClientEnvironment,
}

/// The step that sends rho's served tools `method`, as request `id`.
fn mcp(id: &str, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28"});
    json!({"step": "mcp", "envelope": {
        "serverId": "$server", "sessionId": "$session", "toolCallId": format!("toolu_{id}"),
        "requestId": id, "method": method, "params": params,
    }})
}

/// The step that asks rho's served tools to list themselves.
fn list_tools() -> Value {
    mcp("list", "tools/list", json!({}))
}

/// The step that calls rho's served `tool`, as request `id`.
fn call(id: &str, tool: &str, arguments: Value) -> Value {
    mcp(
        id,
        "tools/call",
        json!({"name": tool, "arguments": arguments}),
    )
}

/// The step that says `text`, a message of its own.
fn say(text: &str) -> Value {
    json!({"step": "update", "update": {
        "sessionUpdate": "agent_message_chunk", "messageId": text,
        "content": {"type": "text", "text": text},
    }})
}

fn end() -> Value {
    json!({"step": "idle", "stop_reason": {"stopReason": "end_turn"}})
}

impl Stage {
    fn new() -> Self {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("bypass");
        let root = sandbox.workspace.parent().unwrap().join("fake-claude");
        std::fs::create_dir_all(&root).unwrap();
        let adapter = root.join("claude-agent-acp");
        let shim = r#"#!/bin/sh
if [ "${1-}" = "--cli" ]; then printf '%s\n' '{"loggedIn":true}'; exit 0; fi
turn="$(basename "$PWD")"
n=1
while ! mkdir "ROOT/$turn.turn$n" 2>/dev/null; do n=$((n+1)); done
printf '%s' "${RHO_SESSION_ID-unset}" > "ROOT/$turn.$n.session"
printf '%s' "${ANTHROPIC_MODEL-unset}" > "ROOT/$turn.$n.model"
i=0
while [ ! -e "ROOT/$turn.$n.json" ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done
RHO_TUI_TEST_MODE=matrix exec 'RHO' __acp-fixture-agent --script "ROOT/$turn.$n.json" --journal "ROOT/$turn.$n.jsonl"
"#;
        rho_tui_pty::write_program(
            &adapter,
            &shim
                .replace("ROOT", root.to_str().unwrap())
                .replace("'RHO'", &format!("'{}'", env!("CARGO_BIN_EXE_rho"))),
        );
        let path = format!("{}:{}", root.display(), std::env::var("PATH").unwrap());
        let environment = sandbox
            .client_environment()
            .into_iter()
            .filter(|(name, _)| name != "PATH")
            .chain([("PATH".to_owned(), path)])
            .collect();
        Self {
            sandbox,
            root,
            environment,
        }
    }

    /// The file of turn `turn` of the session in the sandbox's workspace.
    fn file(&self, turn: usize, extension: &str) -> PathBuf {
        self.file_in(&self.sandbox.workspace, turn, extension)
    }

    /// The file of turn `turn` of the session in `folder`.
    fn file_in(&self, folder: &Path, turn: usize, extension: &str) -> PathBuf {
        let folder = folder.file_name().unwrap().to_str().unwrap();
        self.root.join(format!("{folder}.{turn}.{extension}"))
    }

    /// A folder of its own beside the sandbox's workspace, for a session
    /// another one starts.
    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.sandbox.workspace.parent().unwrap().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder.canonicalize().unwrap()
    }

    /// Scripts turn `turn` of the session in the sandbox's workspace.
    fn script(&self, turn: usize, steps: Vec<Value>) {
        self.script_in(&self.sandbox.workspace, turn, steps);
    }

    /// Scripts turn `turn` of the session in `folder`, whole at once for the
    /// shim that waits for it.
    fn script_in(&self, folder: &Path, turn: usize, steps: Vec<Value>) {
        self.script_prompts_in(folder, turn, vec![steps]);
    }

    /// [`Self::script_in`] for a turn whose agent is prompted more than once:
    /// what it does on each prompt.
    fn script_prompts_in(&self, folder: &Path, turn: usize, prompts: Vec<Vec<Value>>) {
        let prompts: Vec<Vec<Value>> = prompts
            .into_iter()
            .map(|steps| {
                [json!({"step": "running"})]
                    .into_iter()
                    .chain(steps)
                    .collect()
            })
            .collect();
        let mode = |value: &str| json!({"value": value, "name": value});
        let script = json!({"turns": [], "v2": {
            "config_options": [{
                "configId": "mode", "name": "mode", "category": "mode", "type": "select",
                "currentValue": "default",
                "options": [mode("default"), mode("plan"), mode("bypassPermissions")],
            }, {
                "configId": "model", "name": "model", "category": "model", "type": "select",
                "currentValue": "haiku",
                "options": [mode("default"), mode("haiku")],
            }, {
                "configId": "effort", "name": "effort", "category": "thought_level", "type": "select",
                "currentValue": "default",
                "options": [mode("default"), mode("high")],
            }],
            "mcp_over_acp": true,
            "added_dirs": true,
            "turns": prompts,
        }});
        let staged = self.file_in(folder, turn, "staged");
        std::fs::write(&staged, script.to_string()).unwrap();
        std::fs::rename(staged, self.file_in(folder, turn, "json")).unwrap();
    }

    /// The text of the prompt of turn `turn` of the session in `folder`,
    /// once its agent got it.
    async fn prompt_of(&self, folder: &Path, turn: usize) -> String {
        let journal = self.file_in(folder, turn, "jsonl");
        let blocks = self
            .sandbox
            .poll_until("the agent's prompt", async || {
                journaled(&journal, "session/prompt", Part::Param("prompt")).pop()
            })
            .await;
        let blocks = blocks.as_array().unwrap();
        let texts = blocks.iter().filter_map(|block| block["text"].as_str());
        texts.collect::<Vec<_>>().join("\n")
    }

    /// How many turns the session in `folder` started: adapter processes.
    fn turns(&self, folder: &Path) -> usize {
        let folder = folder.file_name().unwrap().to_str().unwrap();
        (1..)
            .take_while(|turn| self.root.join(format!("{folder}.turn{turn}")).exists())
            .count()
    }

    /// Opens a `lead` on Claude Code in the sandbox's workspace, which takes
    /// the daemon's turns, as a person's client opens one.
    async fn open_lead(&self, client: &Client) -> SessionId {
        self.open_lead_in(client, &self.sandbox.workspace).await
    }

    /// [`Self::open_lead`] in `folder`.
    async fn open_lead_in(&self, client: &Client, folder: &Path) -> SessionId {
        let mut opening = on_claude_code(
            &self.sandbox,
            self.environment.clone(),
            /*parent*/ None,
        );
        opening.params.cwd = folder.to_path_buf();
        opening.params.agent = Some("lead".to_owned());
        opening.params.setup = taking_turns();
        client
            .request::<SessionNewQueried>(&opening)
            .await
            .expect("the lead opens on Claude Code")
            .session
    }

    async fn job(&self, client: &Client, session: &SessionId) -> JobSummary {
        let listed = client
            .request::<JobList>(&JobListParams::default())
            .await
            .unwrap();
        listed
            .jobs
            .into_iter()
            .find(|job| job.session.as_ref() == Some(session))
            .expect("the session has a job")
    }

    /// The session list's row of `session`.
    async fn row(&self, client: &Client, session: &SessionId) -> Value {
        let listed = client
            .request::<SessionListDetailed>(&SessionListParams::default())
            .await
            .unwrap();
        let row = listed
            .sessions
            .into_iter()
            .find(|row| &row.summary.session == session)
            .expect("the session is listed");
        serde_json::to_value(row).unwrap()
    }

    /// What Claude Code was given as turn `turn` set its session up by
    /// `method`: whether its instructions hold the lead's and the note on
    /// tool names, and name `workflow` for scripts, Claude's tools and those it may not use, its effort, and
    /// which of some of rho's tools rho serves it, each list sorted.
    fn given(&self, turn: usize, method: &str) -> Value {
        let journal = self.file(turn, "jsonl");
        let meta = journaled(&journal, method, Part::Param("_meta"))
            .pop()
            .unwrap_or_default();
        let options = &meta["claudeCode"]["options"];
        let instructions = meta["systemPrompt"]["append"].as_str().unwrap_or_default();
        let listed = journaled(&journal, "mcp/message", Part::Reply);
        let mut served: Vec<&str> = listed
            .iter()
            .flat_map(|reply| reply["result"]["tools"].as_array().into_iter().flatten())
            .filter_map(|tool| tool["name"].as_str())
            .filter(|name| {
                [
                    "sessions",
                    "questionnaire",
                    "process",
                    "agent",
                    "agents",
                    "workflow",
                    "codemode",
                ]
                .contains(name)
            })
            .collect();
        served.sort_unstable();
        let mut tools = options["tools"].clone();
        if let Some(names) = tools.as_array_mut() {
            names.sort_by_key(ToString::to_string);
        }
        json!({
            "lead": instructions.contains("You are a lead. Give each goal to an orchestrator"),
            "names": instructions.contains("- `shell`: `Bash`\n"),
            // Not declared, but named as what a script calls.
            "scripted": instructions.contains("\n- `workflow`: "),
            "tools": tools,
            "refused": options["disallowedTools"],
            "effort": options["effort"],
            "served": served,
        })
    }

    async fn turn(&self, client: &Client, session: &SessionId) -> JobState {
        prompt(client, session, "Run the goal.", &self.environment).await;
        settled_job(&self.sandbox, client, session).await.state
    }

    /// Attaches `client` to `session`, opening it if it isn't loaded, as a
    /// person's client that finds the scripted adapter and takes the daemon's
    /// turns.
    async fn attach(&self, client: &Client, session: &SessionId) {
        client
            .request::<SessionAttach>(&SessionAttachParams {
                session: session.clone(),
                after: None,
                environment: self.environment.clone(),
                setup: taking_turns(),
            })
            .await
            .expect("the client attaches");
    }

    /// The agent and engine the session list reports of `session`.
    async fn listed(&self, client: &Client, session: &SessionId) -> Value {
        let row = self.row(client, session).await;
        json!([row["agent"], row["engine"]])
    }
}

/// What [`Stage::given`] says of a lead: its own instructions, effort and
/// tools.
fn leads() -> Value {
    json!({
        "lead": true,
        "names": true,
        "scripted": true,
        "tools": ["Bash", "Edit", "Glob", "Grep", "Read", "TodoWrite", "WebFetch", "WebSearch", "Write"],
        "refused": ["Task", "Agent"],
        "effort": null,
        "served": ["codemode", "process", "questionnaire", "sessions"],
    })
}

/// How a client that takes the daemon's turns opens or attaches.
fn taking_turns() -> SessionSetup {
    SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    }
}

/// A change to `session`, or the code it is refused with.
async fn configure(
    client: &Client,
    session: &SessionId,
    change: SessionChange,
) -> Result<SessionOptions, Option<ErrorCode>> {
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change,
        })
        .await
        .map(|configured| configured.options)
        .map_err(|error| error.error_code())
}

// Covers: a session opened as `lead` on `claude-cli` runs Claude Code with
// the lead's instructions but no effort override. It gets Claude's tools,
// the listed rho tools alongside them, `workflow` only in scripts, and no
// subagents. It stays a lead on Claude Code in the session list, in its
// file, and when a daemon started after a crash reopens it. Its commands name
// the session each time.
// Owner: daemon sessions on an external runtime (new, open, reopen).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_opens_and_reopens_on_claude_code() {
    let stage = Stage::new();
    stage.script(1, vec![list_tools(), end()]);
    stage.script(2, vec![list_tools(), end()]);
    let sandbox = &stage.sandbox;
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let mut opening = on_claude_code(sandbox, stage.environment.clone(), /*parent*/ None);
    opening.params.agent = Some("lead".to_owned());
    let session = client
        .request::<SessionNewQueried>(&opening)
        .await
        .expect("the lead opens on Claude Code")
        .session;
    let first = stage.turn(&client, &session).await;
    let listed = stage.listed(&client, &session).await;

    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    let relisted = stage.listed(&client, &session).await;
    let second = stage.turn(&client, &session).await;

    let given = [
        stage.given(1, "session/new"),
        stage.given(2, "session/resume"),
    ];
    let named = [1, 2].map(|turn| std::fs::read_to_string(stage.file(turn, "session")).unwrap());
    let header = &sandbox.session_records(&session)[0];
    assert_eq!(
        (
            (first, second),
            named.each_ref().map(String::as_str),
            given,
            [listed, relisted],
            [
                &header["version"],
                &header["engine"]["kind"],
                &header["engine"]["runtime"]
            ],
        ),
        (
            (JobState::Completed, JobState::Completed),
            [session.as_str(); 2],
            [leads(), leads()],
            [json!(["lead", "claude-cli"]), json!(["lead", "claude-cli"])],
            [&json!(8), &json!("agent_session"), &json!("claude-cli")],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an agent Claude Code cannot run is refused by the request, with
// why, before a worktree is added for it.
// Owner: daemon sessions on an external runtime (new).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_claude_code_cannot_run_leaves_no_worktree() {
    let stage = Stage::new();
    let sandbox = &stage.sandbox;
    init_repo(&sandbox.workspace);
    let client = sandbox.start_daemon("tool-call").await;
    let mut opening = on_claude_code(sandbox, stage.environment.clone(), /*parent*/ None);
    opening.params.agent = Some("default".to_owned());
    opening.params.worktree = true;
    let refused = match client.request::<SessionNewQueried>(&opening).await {
        Err(ClientError::Rpc { error, .. }) => (error.error_code(), error.message),
        other => panic!("the open is refused, got {other:?}"),
    };
    let worktrees = std::process::Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(&sandbox.workspace)
        .output()
        .unwrap();
    let worktrees = String::from_utf8(worktrees.stdout).unwrap();

    assert_eq!(
        (refused, worktrees.matches("worktree ").count()),
        (
            (
                Some(ErrorCode::InvalidParams),
                "could not open 'default' on Claude Code: it has no instructions of its own"
                    .to_owned(),
            ),
            1,
        )
    );
}
