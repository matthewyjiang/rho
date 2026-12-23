//! Whether Claude Code and Antigravity are signed in, as a client asks the
//! real binary and as a turn that fails for want of a sign-in says, with
//! stand-ins for their programs.

use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{RuntimeSignInStatus, SessionNewQueried},
    AgentRuntime, Client, ClientEnvironment, ClientError, ErrorCode, RuntimeSignInState,
    RuntimeSignInStatusParams, RuntimeSignInStatusResponse, SessionEvent, SessionNewQuery,
    TurnErrorKind, TurnOutcome,
};
use serde_json::{json, Value};

use super::{
    acp_sessions::{on_antigravity, on_claude_code, prompt},
    sessions::{settled_job, Follower, Sandbox},
};

/// The stand-ins one client finds, whose `PATH` holds nothing of the
/// developer's, so no test reaches a real sign-in.
struct StandIns {
    dir: PathBuf,
    environment: ClientEnvironment,
}

impl StandIns {
    /// The folder `name` of the sandbox, holding a `node`, which rho's own
    /// copy of Claude Code's adapter needs beside it.
    fn new(sandbox: &Sandbox, name: &str) -> Self {
        let dir = sandbox.workspace.parent().unwrap().join(name);
        let path = format!("{}:/usr/bin:/bin", dir.display());
        let environment = sandbox
            .client_environment()
            .into_iter()
            .filter(|(name, _)| name != "PATH")
            .chain([("PATH".to_owned(), path)])
            .collect();
        program(&dir.join("node"), "exit 0");
        Self { dir, environment }
    }

    /// Adds the program `name`: `status` answers a question about its
    /// sign-in, and ACP plays `script`.
    fn agent(self, name: &str, status: &str, script: &Value) -> Self {
        let played = self.dir.join(format!("{name}.json"));
        let body = format!(
            "case \"$*\" in *'auth status'|models) {status} ;; esac\nRHO_TUI_TEST_MODE=matrix exec '{}' __acp-fixture-agent --script '{}' --journal '{}'",
            env!("CARGO_BIN_EXE_rho"),
            played.display(),
            self.dir.join("journal.jsonl").display(),
        );
        program(&self.dir.join(name), &body);
        std::fs::write(played, script.to_string()).unwrap();
        self
    }
}

/// An executable shell script at `path` that runs `body`.
fn program(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;

    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Whether the daemon asks Claude Code here. On macOS that depends on the
/// machine's Keychain, which a test leaves alone.
const ASKS_CLAUDE: bool = !cfg!(target_os = "macos");

const CLAUDE_SIGNED_IN: &str = r#"printf '%s' '{"loggedIn":true}'; exit 0"#;
const CLAUDE_SIGNED_OUT: &str = r#"printf '%s' '{"loggedIn":false}'; exit 1"#;
const AGY_SIGNED_OUT: &str = "echo 'Please sign in.' >&2; exit 1";

async fn asked(
    client: &Client,
    runtime: AgentRuntime,
    environment: &ClientEnvironment,
) -> Result<RuntimeSignInStatusResponse, Option<ErrorCode>> {
    client
        .request::<RuntimeSignInStatus>(&RuntimeSignInStatusParams::new(
            runtime,
            environment.clone(),
        ))
        .await
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => error.error_code(),
            error => panic!("the check failed outside the protocol: {error}"),
        })
}

// Covers: a client is told each state either agent's program reports, with
// what to run to sign in, by its path where only rho has a copy; a missing
// program is unknown with nothing to run, and a runtime without a sign-in of
// its own is refused.
// Owner: daemon runtime sign-in status (runtime_sign_in.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_is_told_whether_a_runtime_is_signed_in() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let expired = r#"printf '%s' '{"loggedIn":true,"loginExpiresAt":"2020-01-01T00:00:00.000Z"}'"#;
    let claude = "claude-agent-acp --cli auth login --claudeai";
    let agy = "agy acp --login";
    use RuntimeSignInState::{Expired, SignedIn, SignedOut, Unknown};
    let cases = [
        (AgentRuntime::ClaudeCli, CLAUDE_SIGNED_IN, SignedIn, claude),
        (AgentRuntime::ClaudeCli, expired, Expired, claude),
        (
            AgentRuntime::ClaudeCli,
            CLAUDE_SIGNED_OUT,
            SignedOut,
            claude,
        ),
        (AgentRuntime::ClaudeCli, "exit 3", Unknown, claude),
        (
            AgentRuntime::Antigravity,
            "echo gemini; exit 0",
            SignedIn,
            agy,
        ),
        (AgentRuntime::Antigravity, AGY_SIGNED_OUT, SignedOut, agy),
        (
            AgentRuntime::Antigravity,
            "echo crashed; exit 3",
            Unknown,
            agy,
        ),
    ];
    for (index, (runtime, status, state, command)) in cases.into_iter().enumerate() {
        if runtime == AgentRuntime::ClaudeCli && !ASKS_CLAUDE {
            continue;
        }
        let name = match runtime {
            AgentRuntime::ClaudeCli => "claude-agent-acp",
            _ => "agy",
        };
        let stand_ins = StandIns::new(&sandbox, &format!("case-{index}")).agent(
            name,
            status,
            &json!({ "turns": [] }),
        );
        assert_eq!(
            asked(&client, runtime, &stand_ins.environment).await,
            Ok(RuntimeSignInStatusResponse::new(
                state,
                Some(command.to_owned())
            )),
            "{runtime:?}: {status}"
        );
    }

    let bare = StandIns::new(&sandbox, "bare");
    let missing = Ok(RuntimeSignInStatusResponse::new(Unknown, None));
    let mut answers = Vec::new();
    for runtime in [
        AgentRuntime::ClaudeCli,
        AgentRuntime::Antigravity,
        AgentRuntime::Devin,
    ] {
        answers.push(asked(&client, runtime, &bare.environment).await);
    }
    assert_eq!(
        answers,
        [
            missing.clone(),
            missing,
            Err(Some(ErrorCode::InvalidParams))
        ]
    );

    let own_copy = sandbox
        .isolated
        .rho_home()
        .join("runtimes/claude-agent-acp/bin/claude-agent-acp");
    program(&own_copy, CLAUDE_SIGNED_OUT);
    let answer = asked(&client, AgentRuntime::ClaudeCli, &bare.environment)
        .await
        .unwrap();
    assert_eq!(
        (answer.state, answer.command),
        (
            if ASKS_CLAUDE { SignedOut } else { answer.state },
            Some(format!(
                "{} --cli auth login --claudeai",
                own_copy.display()
            ))
        )
    );
}

/// How the first turn of the session `query` opens ends, prompted from
/// `environment`.
async fn failure(
    sandbox: &Sandbox,
    client: &Client,
    query: &SessionNewQuery,
    environment: &ClientEnvironment,
) -> (TurnErrorKind, String) {
    let session = client
        .request::<SessionNewQueried>(query)
        .await
        .expect("the agent's session opens")
        .session;
    prompt(client, &session, "Say hello.", environment).await;
    settled_job(sandbox, client, &session).await;
    let (mut follower, _) = Follower::attach(sandbox, &session, Vec::new(), None).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    match follower.leave().await.pop() {
        Some((
            _,
            SessionEvent::TurnEnded {
                outcome: TurnOutcome::Failed { error },
                ..
            },
        )) => (error.kind, error.message),
        other => panic!("expected a failed turn, got {other:?}"),
    }
}

// Covers: a turn that fails because nobody is signed in to its agent is an
// authentication failure that says what to run and quotes nothing of the
// agent's: where the agent asked for the sign-in, and where Claude Code gave
// another reason and its own check then says it is signed out. The same
// failure stays what it was with a Claude Code that is signed in, and in a
// project whose settings give Claude Code credentials the check does not see.
// Owner: ACP runs of agents that keep their own sign-in (acp_runtime
// session.rs, daemon acp_turns.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_fails_for_want_of_a_sign_in_is_an_authentication_failure() {
    let sandbox = Sandbox::new();
    // Antigravity runs only in modes whose permissions it can enforce.
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let refuses = json!({ "turns": [], "wants_sign_in_at": "session/new" });
    // What claude-agent-acp ends a turn with while its login cannot be
    // renewed, as recorded with Claude Code 2.1.355.
    let reason = "another process is refreshing it";
    let ends = json!({ "turns": [], "v2": {
        "config_options": [{
            "configId": "mode", "name": "mode", "category": "mode", "type": "select",
            "currentValue": "default",
            "options": [
                { "value": "default", "name": "default" },
                { "value": "bypassPermissions", "name": "bypassPermissions" },
            ],
        }],
        "turns": [[
            { "step": "running" },
            { "step": "idle", "stop_reason": {
                "stopReason": "error",
                "error": { "code": -32603, "message": reason },
            } },
        ]],
    } });

    let agy = StandIns::new(&sandbox, "agy").agent("agy", AGY_SIGNED_OUT, &refuses);
    let query = on_antigravity(&sandbox, agy.environment.clone(), /*parent*/ None);
    let (kind, message) = failure(&sandbox, &client, &query, &agy.environment).await;
    assert_eq!(
        (
            kind,
            message.contains("agy acp --login"),
            message.contains("Authentication required"),
        ),
        (TurnErrorKind::Authentication, true, false),
        "{message}"
    );

    for (name, status, project, authentication) in [
        ("signed-out", CLAUDE_SIGNED_OUT, json!({}), true),
        ("signed-in", CLAUDE_SIGNED_IN, json!({}), false),
        (
            "project-key",
            CLAUDE_SIGNED_OUT,
            json!({ "env": { "ANTHROPIC_API_KEY": "made-up" } }),
            false,
        ),
    ] {
        if authentication && !ASKS_CLAUDE {
            continue;
        }
        let settings = sandbox.workspace.join(".claude/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(settings, project.to_string()).unwrap();
        let claude = StandIns::new(&sandbox, name).agent("claude-agent-acp", status, &ends);
        let query = on_claude_code(&sandbox, claude.environment.clone(), /*parent*/ None);
        let (kind, message) = failure(&sandbox, &client, &query, &claude.environment).await;
        let expected = match authentication {
            true => TurnErrorKind::Authentication,
            false => TurnErrorKind::Other,
        };
        assert_eq!(
            (
                kind,
                message.contains("claude-agent-acp --cli auth login --claudeai"),
                message.contains(reason),
            ),
            (expected, authentication, !authentication),
            "{name}: {message}"
        );
    }
}
