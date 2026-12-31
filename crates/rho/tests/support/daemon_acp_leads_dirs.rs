//! The directories added to a lead's session on Claude Code: the
//! repositories it works across, beside its own folder.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionList, SessionNewQueried},
    ClientError, ModelRef, SessionChange, SessionId, SessionListParams, SessionSetup,
};
use serde_json::{json, Value};

use super::{configure, end, Stage};
use crate::{
    acp_sessions::{journaled, on_antigravity, on_claude_code, Part},
    sessions::{fake_antigravity_playing, Follower, Sandbox, UNLOAD_SOON},
};

/// The directories turn `turn`'s `method` gave Claude Code, and which of
/// `told` its instructions hold.
pub(super) fn given(stage: &Stage, turn: usize, method: &str, told: &[&str]) -> Value {
    let journal = stage.file(turn, "jsonl");
    let dirs = journaled(&journal, method, Part::Param("additionalDirectories"));
    let meta = journaled(&journal, method, Part::Param("_meta"));
    let instructions = meta
        .first()
        .and_then(|meta| meta["systemPrompt"]["append"].as_str())
        .unwrap_or_default();
    let told: Vec<_> = told
        .iter()
        .filter(|it| instructions.contains(*it))
        .collect();
    json!({"dirs": dirs, "told": told})
}

/// The directories a client that attaches to `session` reads in its options.
async fn shown(sandbox: &Sandbox, session: &SessionId) -> Value {
    let (follower, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    follower.leave().await;
    json!(attached.options.added_dirs)
}

// Covers: a lead opened on Claude Code with two directories gives them to
// Claude Code and names them, with their AGENTS.md files, in its
// instructions from its first turn; and again after the daemon unloaded it
// idle, and after another daemon reopened it from its file. The session's
// options and the session list name them throughout.
// Owner: daemon sessions on an external runtime (new, open, reopen).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_leads_added_directories_come_back_on_every_reopen() {
    let stage = Stage::new();
    for turn in 1..=3 {
        stage.script(turn, vec![end()]);
    }
    let sandbox = &stage.sandbox;
    let dirs = [stage.folder("api"), stage.folder("web")];
    std::fs::write(dirs[1].join("AGENTS.md"), "WEB-REPOSITORY-RULES").unwrap();
    let (mut daemon, client) = sandbox
        .spawn_daemon(sandbox.rho("tool-call"), &UNLOAD_SOON)
        .await;
    let mut opening = on_claude_code(sandbox, stage.environment.clone(), /*parent*/ None);
    opening.params.agent = Some("lead".to_owned());
    opening.params.setup = SessionSetup {
        additional_directories: dirs.to_vec(),
        ..SessionSetup::default()
    };
    let opened = client
        .request::<SessionNewQueried>(&opening)
        .await
        .expect("the lead opens with directories");
    let session = opened.session;
    let mut named = vec![json!(opened.options.added_dirs)];

    stage.turn(&client, &session).await;
    named.push(stage.row(&client, &session).await["added_dirs"].clone());
    sandbox.wait_unloaded(&session, /*times*/ 1).await;
    stage.turn(&client, &session).await;
    named.push(shown(sandbox, &session).await);
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    named.push(stage.row(&client, &session).await["added_dirs"].clone());
    stage.turn(&client, &session).await;
    named.push(shown(sandbox, &session).await);

    let listed = dirs.each_ref().map(|dir| format!("- {}\n", json!(dir)));
    let told = [&listed[0], &listed[1], "WEB-REPOSITORY-RULES"];
    let expected = json!({"dirs": [dirs], "told": told});
    assert_eq!(
        (
            [
                given(&stage, 1, "session/new", &told),
                given(&stage, 2, "session/resume", &told),
                given(&stage, 3, "session/resume", &told),
            ],
            named,
        ),
        (
            [expected.clone(), expected.clone(), expected],
            vec![json!(dirs); 5],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a Rho session with an added directory switches to Claude Code,
// whose first turn gets the directory the session's file names.
// Owner: daemon runtime switch (runtime_switch.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_to_claude_code_keeps_added_directories() {
    let stage = Stage::new();
    stage.script(1, vec![end()]);
    let sandbox = &stage.sandbox;
    let added = stage.folder("api");
    let client = sandbox.start_daemon("fixed").await;
    let setup = SessionSetup {
        additional_directories: vec![added.clone()],
        ..SessionSetup::default()
    };
    let session = sandbox.new_session_with_setup(&client, setup).await;
    stage.turn(&client, &session).await;
    let model = ModelRef {
        provider: "claude-code".to_owned(),
        model: "opus".to_owned(),
    };
    let switched = configure(
        &client,
        &session,
        SessionChange::Model {
            model,
            auth: None,
            setup: false,
        },
    )
    .await
    .expect("the session switches");
    stage.turn(&client, &session).await;

    assert_eq!(
        (
            json!(switched.added_dirs),
            given(&stage, 1, "session/new", &[]),
        ),
        (json!([added]), json!({"dirs": [[added]], "told": []})),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: Antigravity, which takes no added directories, is refused a
// session with some before anything opens.
// Owner: daemon sessions on an external runtime (new).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_is_refused_added_directories() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let environment = fake_antigravity_playing(&sandbox, "success.json");
    let client = sandbox.start_daemon("tool-call").await;
    let mut opening = on_antigravity(&sandbox, environment, /*parent*/ None);
    let extra: &Path = sandbox.workspace.parent().unwrap();
    opening.params.setup.additional_directories = vec![extra.join("extra")];
    std::fs::create_dir_all(extra.join("extra")).unwrap();
    let refused = match client.request::<SessionNewQueried>(&opening).await {
        Err(ClientError::Rpc { error, .. }) => error.message,
        other => panic!("the open is refused, got {other:?}"),
    };
    let listed = client
        .request::<SessionList>(&SessionListParams::default())
        .await
        .unwrap();

    assert_eq!(
        (
            refused.contains("an agent of another runtime takes no added directories"),
            listed.sessions,
        ),
        (true, Vec::new()),
        "{refused}"
    );
}
