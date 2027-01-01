//! A session on rho's loop that switches to Claude Code in place and keeps
//! its agent there: its instructions, its tools and its rights.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionConfigure, SessionNewQueried},
    Client, ClientError, ErrorCode, ModelRef, PermissionMode, SessionChange,
    SessionConfigureParams, SessionId, SessionNewParams, SessionNewQuery,
};
use serde_json::json;

use super::{end, leads, list_tools, taking_turns, Stage};

/// Switches `session` to Claude Code's `haiku` ([`switch_to`]).
pub(super) async fn switch(
    client: &Client,
    session: &SessionId,
) -> Result<PermissionMode, (Option<ErrorCode>, String)> {
    switch_to(client, session, "claude-code", "haiku").await
}

/// Switches `session` to `provider`'s `model`: the mode it then runs in, or
/// the code and words it is refused with.
pub(super) async fn switch_to(
    client: &Client,
    session: &SessionId,
    provider: &str,
    model: &str,
) -> Result<PermissionMode, (Option<ErrorCode>, String)> {
    let change = SessionChange::Model {
        model: ModelRef {
            provider: provider.to_owned(),
            model: model.to_owned(),
        },
        auth: None,
        setup: false,
    };
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change,
        })
        .await
        .map(|switched| switched.options.permission_mode.current)
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => (error.error_code(), error.message),
            error => panic!("the switch failed outside the protocol: {error}"),
        })
}

/// Opens `agent` on rho's loop, taking the daemon's turns, and runs its
/// first turn there, which leaves it a reply to hand off.
pub(super) async fn on_rho(stage: &Stage, client: &Client, agent: &str) -> SessionId {
    let session = opened_on_rho(stage, client, agent, &stage.sandbox.workspace).await;
    stage.turn(client, &session).await;
    session
}

/// Opens `agent` on rho's loop in `folder`, taking the daemon's turns.
pub(super) async fn opened_on_rho(
    stage: &Stage,
    client: &Client,
    agent: &str,
    folder: &Path,
) -> SessionId {
    let query = SessionNewQuery::new(
        SessionNewParams {
            cwd: folder.to_path_buf(),
            environment: stage.environment.clone(),
            agent: Some(agent.to_owned()),
            setup: taking_turns(),
            parent: None,
            grant: None,
            worktree: false,
        },
        /*runtime*/ None,
    );
    client
        .request::<SessionNewQueried>(&query)
        .await
        .expect("the agent opens on rho's loop")
        .session
}

// Covers: a lead switched from rho's loop stays a lead on Claude Code: it
// is given what one opened there is given, lists as one before its first
// turn there, and does so again once a daemon started after a crash reopened
// it. Its file refuses the releases that would run Claude Code's own agent.
// Kills: a reopen as the runtime's own agent, with no lead's instructions.
// Owner: daemon runtime switch (runtime_switch.rs, open_agent.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_switched_to_claude_code_stays_a_lead() {
    let stage = Stage::new();
    stage.script(1, vec![list_tools(), end()]);
    stage.script(2, vec![list_tools(), end()]);
    let sandbox = &stage.sandbox;
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let session = on_rho(&stage, &client, "lead").await;

    let mode = switch(&client, &session).await.expect("the lead switches");
    let listed = stage.listed(&client, &session).await;
    stage.turn(&client, &session).await;
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let relisted = stage.listed(&client, &session).await;
    stage.turn(&client, &session).await;

    let lead = json!(["lead", "claude-cli"]);
    assert_eq!(
        (
            mode,
            [listed, relisted],
            [
                stage.given(1, "session/new"),
                stage.given(2, "session/resume")
            ],
            &sandbox.session_records(&session)[0]["version"],
        ),
        (
            PermissionMode::Bypass,
            [lead.clone(), lead],
            [leads(), leads()],
            &json!(7),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: what an agent may do doesn't grow as its session switches, and a
// model its file names for rho isn't Claude Code's: it gets Claude's tools
// for those it lists, rho's that it lists and scripts of them, and the model
// the switch names. One without instructions that lists tools, though its id is
// `default`, is refused, and its session goes on on rho's loop.
// Kills: Claude Code's own agent, which has every tool, in place of either.
// Owner: daemon runtime switch (runtime_switch.rs, open_agent.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switched_agent_gets_no_more_than_it_lists() {
    let stage = Stage::new();
    stage.script(1, vec![list_tools(), end()]);
    let sandbox = &stage.sandbox;
    let agents = sandbox.isolated.home.join(".agents/agents");
    std::fs::create_dir_all(&agents).unwrap();
    for (id, file) in [
        (
            "reader",
            "description: Reads\ntools: [read_file, sessions]\nprovider: xai\nmodel: grok-fixture\nauth: xai-oauth\n---\nRead.\n",
        ),
        ("default", "description: Reads\ntools: [read_file]\n---\n"),
    ] {
        std::fs::write(agents.join(format!("{id}.md")), format!("---\n{file}")).unwrap();
    }
    let client = sandbox.start_daemon("fixed").await;

    let limited = on_rho(&stage, &client, "default").await;
    let refused = switch(&client, &limited).await;
    stage.turn(&client, &limited).await;
    let stayed = (
        stage.row(&client, &limited).await["engine"].clone(),
        stage.turns(&sandbox.workspace),
    );
    let reader = on_rho(&stage, &client, "reader").await;
    switch(&client, &reader).await.expect("the reader switches");
    stage.turn(&client, &reader).await;

    let (code, why) = refused.expect_err("the agent without instructions is refused");
    let given = stage.given(1, "session/new");
    assert_eq!(
        (
            (code, why.contains("'default'")),
            stayed,
            [&given["tools"], &given["served"]],
            std::fs::read_to_string(stage.file(1, "model")).unwrap(),
        ),
        (
            (Some(ErrorCode::InvalidParams), true),
            (json!("rho"), 0),
            [&json!(["Read"]), &json!(["codemode", "sessions"])],
            "haiku".to_owned(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
