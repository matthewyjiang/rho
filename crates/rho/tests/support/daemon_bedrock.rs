//! Bedrock through a daemon, with a stand-in `aws` on the client's `PATH`:
//! what the AWS CLI prints as an error reaches nobody, a first API key that
//! no request could use is refused, and a session's title signs in with it.

use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{AuthKey, AuthLogin, JobList, SessionPrompt},
    AuthKeyParams, AuthLoginParams, Client, ClientEnvironment, ClientError, ContentBlock,
    DaemonNotification, ErrorCode, JobListParams, JobState, LoginOutcome, SessionEvent, SessionId,
    SessionPromptParams, TurnError, TurnErrorKind, TurnOutcome,
};

use super::{
    acp_sessions::{fake_claude_playing, new_claude_session},
    sessions::{Follower, Sandbox},
};

/// What the stand-in prints as an error, as a `credential_process` might.
const PRINTED: &str = "hunter2-session-token";

/// Installs an `aws` with `body` and gives the environment of a client that
/// finds it.
pub(super) fn client_with_aws(sandbox: &Sandbox, body: &str) -> ClientEnvironment {
    let bin = sandbox.workspace.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let aws = bin.join("aws");
    rho_tui_pty::write_program(&aws, &format!("#!/bin/sh\n{body}\n"));
    let path = format!("{}:/usr/bin:/bin", bin.display());
    sandbox
        .client_environment()
        .into_iter()
        .filter(|(name, _)| !name.starts_with("AWS_"))
        .chain([("PATH".to_owned(), path)])
        .collect()
}

/// Starts a daemon whose sessions are on Bedrock with the AWS login.
pub(super) async fn start_bedrock_daemon(sandbox: &Sandbox) {
    std::fs::write(
        &sandbox.isolated.config_path,
        r#"[model]
provider = "aws-bedrock"
model = "us.anthropic.claude-haiku-4-5-20251001-v1:0"

[providers.aws-bedrock]
region = "us-west-2"
profile = "work"

[behavior]
credential_store = "file"
permission_mode = "bypass"

[web_search]
mode = "off"
"#,
    )
    .unwrap();
    let mut command = sandbox.rho("fixed");
    // A session must reach Bedrock's provider, not the fixture one.
    command.env_remove("RHO_AUTOMATION_TEST_MODE");
    sandbox.spawn_daemon(command, &[]).await;
}

pub(super) async fn prompt(client: &Client, session: &SessionId, environment: ClientEnvironment) {
    client
        .request::<SessionPrompt>(&SessionPromptParams {
            author: rho_protocol::PromptAuthor::Person,
            session: session.clone(),
            content: vec![ContentBlock::Text {
                text: "hello".into(),
            }],
            timeout_ms: None,
            environment,
            idempotency_key: None,
            grant: None,
        })
        .await
        .unwrap();
}

/// The files under `folder` that hold `text`.
fn files_holding(folder: &Path, text: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_holding(&path, text));
        } else if std::fs::read(&path).is_ok_and(|bytes| {
            bytes
                .windows(text.len())
                .any(|window| window == text.as_bytes())
        }) {
            found.push(path);
        }
    }
    found
}

// Covers: a token the AWS CLI prints as an error is in neither a failed
// login's message nor a failed turn's, nor in any file rho keeps, the
// daemon's log, the job's record and the session among them.
// Owner: AWS CLI errors, end to end
#[tokio::test]
async fn what_the_aws_cli_prints_as_an_error_reaches_nobody() {
    let sandbox = Sandbox::new();
    let environment = client_with_aws(&sandbox, &format!("echo 'refused {PRINTED}' >&2; exit 255"));
    start_bedrock_daemon(&sandbox).await;
    let (client, mut notifications) = sandbox.connect_following().await;

    client
        .request::<AuthLogin>(&AuthLoginParams {
            auth: "aws-login".into(),
            flow: None,
            environment: environment.clone(),
        })
        .await
        .unwrap();
    let outcome = loop {
        if let DaemonNotification::LoginFinished(ended) = notifications.recv().await.unwrap() {
            break ended.outcome;
        }
    };
    let expected = "the AWS login failed: `aws configure export-credentials --profile work` exited with status 255. Run `aws sts get-caller-identity --profile work` in a terminal to see why, or pick another profile";
    assert_eq!(
        outcome,
        LoginOutcome::Failed {
            message: expected.into()
        }
    );

    let session = sandbox
        .new_session_with_environment(&client, environment.clone())
        .await;
    prompt(&client, &session, environment).await;
    let job = sandbox
        .poll_until("the turn to end", async || {
            let jobs = client.request::<JobList>(&JobListParams {}).await.unwrap();
            jobs.jobs.into_iter().find(|job| {
                job.session.as_ref() == Some(&session)
                    && !matches!(
                        job.state,
                        JobState::Queued | JobState::Running | JobState::WaitingForInput
                    )
            })
        })
        .await;
    assert_eq!(job.state, JobState::Failed);
    let rho_home = sandbox.isolated.rho_home();
    assert!(
        !files_holding(&rho_home, "exited with status 255").is_empty(),
        "the failure is kept in no file, so this test sees none"
    );
    assert_eq!(files_holding(&rho_home, PRINTED), Vec::<PathBuf>::new());
    assert!(!sandbox.isolated.daemon_log().contains(PRINTED));
    assert!(!format!("{job:?}").contains(PRINTED));
}

// Covers: a turn whose AWS login expired tells its clients so, as an
// authentication failure, in words that name no terminal command.
// Owner: AWS CLI errors, end to end
#[tokio::test]
async fn an_expired_aws_login_asks_any_client_to_sign_in_again() {
    let sandbox = Sandbox::new();
    let environment = client_with_aws(
        &sandbox,
        "echo 'Error when retrieving token from sso: Token has expired and refresh failed' >&2; exit 255",
    );
    start_bedrock_daemon(&sandbox).await;
    let client = sandbox.connect().await;
    let session = sandbox
        .new_session_with_environment(&client, environment.clone())
        .await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    prompt(&client, &session, environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let ended = follower
        .events
        .into_iter()
        .find_map(|(_, event)| match event {
            SessionEvent::TurnEnded { outcome, .. } => Some(outcome),
            _ => None,
        });
    assert_eq!(
        ended,
        Some(TurnOutcome::Failed {
            error: TurnError {
                kind: TurnErrorKind::Authentication,
                message: "aws-bedrock could not sign the request: the AWS login of profile `work` expired. Sign in to AWS Bedrock again".into(),
            },
        })
    );
}

// Covers: a Bedrock key saved before any region is chosen is refused,
// saying what to set, and leaves neither the key nor a table behind.
// Owner: `rho/auth/key` for Bedrock
#[tokio::test]
async fn a_first_bedrock_key_without_a_region_saves_nothing() {
    let sandbox = Sandbox::new();
    let environment = client_with_aws(&sandbox, "exit 1");
    let client = sandbox.start_daemon("fixed").await;
    let config = std::fs::read_to_string(&sandbox.isolated.config_path).unwrap();
    let refused = client
        .request::<AuthKey>(&AuthKeyParams {
            auth: "aws-bedrock-api-key".into(),
            key: "stand-in-bedrock-key".into(),
            environment,
        })
        .await;
    let error = match refused {
        Err(ClientError::Rpc { error, .. }) => error,
        other => panic!("{other:?}"),
    };
    assert_eq!(error.error_code(), Some(ErrorCode::InvalidParams));
    assert!(error.message.contains("AWS_REGION"), "{}", error.message);
    assert_eq!(
        std::fs::read_to_string(&sandbox.isolated.config_path).unwrap(),
        config
    );
    assert_eq!(
        files_holding(&sandbox.isolated.rho_home(), "stand-in-bedrock-key"),
        Vec::<PathBuf>::new()
    );
}

// Covers: with only an AWS login, a title model on Bedrock whose entry
// names no auth signs in with it rather than ask for an API key.
// Owner: internal agent auth, end to end
#[tokio::test]
async fn a_title_on_bedrock_signs_in_with_the_aws_login() {
    let sandbox = Sandbox::new();
    // The conversation's host answers nothing, so only the title runs `aws`.
    std::fs::write(
        &sandbox.isolated.config_path,
        r#"[model]
provider = "lab"
model = "local"

[providers.custom.lab]
base_url = "http://127.0.0.1:9/v1"

[providers.aws-bedrock]
region = "us-west-2"

[internal_agents.session-title]
provider = "aws-bedrock"
model = "us.anthropic.claude-haiku-4-5-20251001-v1:0"

[behavior]
credential_store = "file"
permission_mode = "bypass"

[web_search]
mode = "off"
"#,
    )
    .unwrap();
    let ran = sandbox.workspace.join("ran");
    let environment = client_with_aws(
        &sandbox,
        &format!("echo \"$*\" >> '{}'; exit 1", ran.display()),
    );
    let mut command = sandbox.rho("fixed");
    command.env_remove("RHO_AUTOMATION_TEST_MODE");
    sandbox.spawn_daemon(command, &[]).await;
    let client = sandbox.connect().await;
    let session = sandbox
        .new_session_with_environment(&client, environment.clone())
        .await;
    prompt(&client, &session, environment).await;
    let printed = sandbox
        .poll_until("the title to export credentials", async || {
            let printed = std::fs::read_to_string(&ran).ok()?;
            printed.ends_with('\n').then_some(printed)
        })
        .await;
    assert_eq!(
        printed.lines().next(),
        Some("configure export-credentials --format process")
    );
}

// Covers: with only an AWS login, the title of a session on another runtime,
// which no entry names a model for, asks for a Bedrock key.
// Owner: titles of external sessions, end to end
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_sessions_title_signs_in_with_the_aws_login() {
    let sandbox = Sandbox::new();
    let ran = sandbox.workspace.join("ran");
    // Installs `aws`; Claude's client finds it before any other.
    client_with_aws(
        &sandbox,
        &format!("echo \"$*\" >> '{}'; exit 1", ran.display()),
    );
    let bin = sandbox.workspace.join("bin");
    let environment: ClientEnvironment = fake_claude_playing(&sandbox, "session_replies.json")
        .into_iter()
        .filter(|(name, _)| !name.starts_with("AWS_"))
        .map(|(name, value)| match name.as_str() {
            "PATH" => (name, format!("{}:{value}", bin.display())),
            _ => (name, value),
        })
        .collect();
    start_bedrock_daemon(&sandbox).await;
    let client = sandbox.connect().await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    prompt(&client, &session, environment).await;
    let printed = sandbox
        .poll_until("the title to export credentials", async || {
            let printed = std::fs::read_to_string(&ran).ok()?;
            printed.ends_with('\n').then_some(printed)
        })
        .await;
    assert_eq!(
        printed.lines().next(),
        Some("configure export-credentials --format process --profile work")
    );
}
