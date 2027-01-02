//! Daemon sessions on Devin Cloud, through the real binary and a scripted
//! `devin acp --cloud`, which plays a session shaped like a live one
//! (`tests/fixtures/devin_acp`): one agent process per turn, each turn after
//! the first resuming the agent's own session.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{RuntimeList, SessionConfigure, SessionNewQueried},
    AgentRuntime, Client, ClientEnvironment, ClientError, ErrorCode, JobState, ModelRef,
    PermissionMode, PermissionModeUnsupported, RuntimeListParams, RuntimeModels, SessionChange,
    SessionConfigureParams, SessionEvent, SessionId, SessionNewParams, SessionNewQuery,
    SessionSetup, TurnOutcome,
};

use super::{
    acp_sessions::{journaled, prompt, Part},
    git_repo::{git, init_repo},
    sessions::{settled_job, Follower, Sandbox},
};

/// The `devin_version` values the scripted session offers, as a live one
/// did (Devin CLI 3000.16.16, 2026-12-08).
const OFFERED: &str = "devin-auto, devin-ultra, devin-fast-ultra, devin-2-5, devin-fast-opus, devin_lite, devin-swe21-low, devin-swe21-medium, devin-swe21-high, devin-swe21-xhigh, devin-swe21-max, devin-swe21-lightning-low, devin-swe21-lightning-medium, devin-swe21-lightning-high, devin-swe21-lightning-xhigh, devin-swe21-lightning-max, devin-gemini-4-neon";

/// The environment of a client whose `devin` plays `session.json` for
/// `devin acp --cloud`, appending what it heard and answered to
/// [`journal`], and answers `devin auth status` as Devin CLI 3000.16.16
/// does, signed in unless [`signed_out`] marks it. Its `devin auth login`
/// signs it in, saving its arguments beside the mark; any other command
/// fails.
pub(super) fn fake_devin(sandbox: &Sandbox) -> ClientEnvironment {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/devin_acp");
    let bin = sandbox.workspace.parent().unwrap().join("fake-devin-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let devin = bin.join("devin");
    let signed_out = signed_out(sandbox);
    rho_tui_pty::write_program(
        &devin,
        &format!(
            "#!/bin/sh\n\
             case \"$*\" in\n\
             'auth login'*) printf '%s' \"$*\" > '{marker}.login'; rm -f '{marker}'; exit 0 ;;\n\
             'auth status')\n\
             if [ -n \"$RHO_TEST_PLAIN_LIST\" ]; then : > '{marker}.plain'; fi\n\
             if [ -e '{marker}' ]; then printf 'Not logged in.\\n  Credentials path: /fake/credentials.toml\\nRun `devin auth login` to authenticate.\\n'; else : > '{marker}.signed-in'; printf 'Logged in (via Devin).\\n'; fi\n\
             exit 0 ;;\n\
             'acp --cloud')\n\
             if [ -e '{marker}' ]; then : > '{marker}.relayed'; echo 'error: not logged in' >&2; exit 1; fi\n\
             RHO_TUI_TEST_MODE=matrix exec '{rho}' __acp-fixture-agent --script '{script}' --journal '{journal}' ;;\n\
             esac\n\
             exit 99\n",
            marker = signed_out.display(),
            rho = env!("CARGO_BIN_EXE_rho"),
            script = fixtures.join("session.json").display(),
            journal = journal(sandbox).display(),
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

/// The file whose presence signs the scripted Devin of [`fake_devin`] out.
/// Its `devin acp --cloud` then fails as a stand-in: what the real relay
/// does signed out is unrecorded.
fn signed_out(sandbox: &Sandbox) -> PathBuf {
    sandbox
        .workspace
        .parent()
        .unwrap()
        .join("fake-devin-bin/signed-out")
}

/// Makes the sandbox's workspace a repository on `main`, fetched from a
/// forge Devin can reach and pushed to a bare repository beside it, with
/// one commit `origin/main` lacks: the workspace Devin refuses until
/// `git push`.
pub(super) fn one_commit_unpushed(sandbox: &Sandbox) {
    let parent = sandbox.workspace.parent().unwrap();
    git(
        parent,
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            "remote.git",
        ],
    );
    let workspace = &sandbox.workspace;
    init_repo(workspace);
    let origin = "https://example.com/owner/name.git";
    git(workspace, &["remote", "add", "origin", origin]);
    let pushed_to = parent.join("remote.git").display().to_string();
    git(
        workspace,
        &["remote", "set-url", "--push", "origin", &pushed_to],
    );
    git(workspace, &["push", "--quiet", "-u", "origin", "main"]);
    std::fs::write(workspace.join("shared.txt"), "b").unwrap();
    git(workspace, &["commit", "--quiet", "-am", "b"]);
}

/// Why a Devin turn fails on the workspace [`one_commit_unpushed`] makes.
pub(super) fn unpushed_main() -> String {
    "devin works on its own cloud VM, which sees only what is pushed: `main` has 1 commit `origin/main` lacks; push `main` first".to_owned()
}

/// Prompts `session` with `text` and follows its turn to the end: why it
/// failed, or `None` when it did not.
pub(super) async fn failed_turn(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    environment: &ClientEnvironment,
    text: &str,
) -> Option<String> {
    let (mut follower, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    prompt(client, session, text, environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    follower
        .leave()
        .await
        .into_iter()
        .rev()
        .find_map(|(_, event)| match event {
            SessionEvent::TurnEnded {
                outcome: TurnOutcome::Failed { error },
                ..
            } => Some(error.message),
            _ => None,
        })
}

/// Where the scripted Devin of [`fake_devin`] appends each ACP request it
/// heard and each reply it gave, as JSON lines.
pub(super) fn journal(sandbox: &Sandbox) -> PathBuf {
    sandbox
        .workspace
        .parent()
        .unwrap()
        .join("fake-devin-bin/journal.jsonl")
}

/// Opens a daemon session on Devin from `environment`, with the runtime
/// `options` set, or how the daemon refused it.
async fn open_on_devin(
    sandbox: &Sandbox,
    client: &Client,
    environment: &ClientEnvironment,
    options: &[(&str, &str)],
) -> Result<SessionId, (Option<ErrorCode>, String)> {
    let query = devin_query(sandbox, environment).runtime_options(runtime_options(options));
    open_queried(client, &query)
        .await
        .map(|(session, _)| session)
        .map_err(|(code, message, _)| (code, message))
}

/// A new session on Devin in the sandbox's workspace, from `environment`.
fn devin_query(sandbox: &Sandbox, environment: &ClientEnvironment) -> SessionNewQuery {
    SessionNewQuery::new(
        SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment: environment.clone(),
            agent: None,
            setup: SessionSetup::default(),
            parent: None,
            grant: None,
            worktree: false,
        },
        Some(AgentRuntime::Devin),
    )
}

/// The session `query` opens, with the mode it opened in, or how the
/// daemon refused it: its code, message and data.
async fn open_queried(
    client: &Client,
    query: &SessionNewQuery,
) -> Result<(SessionId, PermissionMode), (Option<ErrorCode>, String, Option<serde_json::Value>)> {
    client
        .request::<SessionNewQueried>(query)
        .await
        .map(|opened| (opened.session, opened.options.permission_mode.current))
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => (error.error_code(), error.message, error.data),
            error => panic!("the open failed outside the protocol: {error}"),
        })
}

fn runtime_options(options: &[(&str, &str)]) -> BTreeMap<String, String> {
    options
        .iter()
        .map(|(id, value)| (id.to_string(), value.to_string()))
        .collect()
}

/// Sets `session`'s runtime options to `options`, or how the daemon refused.
async fn set_options(
    client: &Client,
    session: &SessionId,
    options: &[(&str, &str)],
) -> Result<(), (Option<ErrorCode>, String)> {
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change: SessionChange::RuntimeOptions {
                options: runtime_options(options),
            },
        })
        .await
        .map(|_| ())
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => (error.error_code(), error.message),
            error => panic!("the change failed outside the protocol: {error}"),
        })
}

fn devin(model: &str) -> ModelRef {
    ModelRef {
        provider: "devin".to_owned(),
        model: model.to_owned(),
    }
}

/// Runs `session`'s next turn on `model`, which a person picks first.
async fn pick_model(client: &Client, session: &SessionId, model: &str) {
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change: SessionChange::Model {
                model: devin(model),
                auth: None,
                setup: false,
            },
        })
        .await
        .expect("the agent takes the model");
}

/// The first text block of each prompt the scripted Devin heard.
pub(super) fn prompt_texts(journal: &Path) -> Vec<String> {
    journaled(journal, "session/prompt", Part::Param("prompt"))
        .into_iter()
        .map(|prompt| prompt[0]["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}

// Covers: a Devin session runs `devin acp --cloud` on ACP v2, one process
// per turn; it sets no `devin_version` until a person picks a model, so
// Devin's own default runs; it records the models Devin offered for the
// runtime list; its first prompt carries rho's instructions, and every
// prompt what Devin can see of the workspace, here no repository; and a model
// Devin does not offer fails the turn before any prompt, naming the value
// and the option.
// Owner: daemon sessions on Devin (devin_runtime policy and session, the
// shared advertised-value check in acp_runtime).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_devin_session_runs_the_model_a_person_picks_and_refuses_one_devin_lacks() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = open_on_devin(&sandbox, &client, &environment, &[])
        .await
        .expect("the session opens");

    prompt(&client, &session, "First.", &environment).await;
    let first = settled_job(&sandbox, &client, &session).await.state;
    let listed = client
        .request::<RuntimeList>(&RuntimeListParams::new(environment.clone()))
        .await
        .unwrap()
        .runtimes
        .into_iter()
        .find(|runtime| runtime.runtime == AgentRuntime::Devin)
        .unwrap();
    let default = match listed.models {
        RuntimeModels::LastSeen {
            models, default, ..
        } => Some((models.len(), default)),
        _ => None,
    };
    pick_model(&client, &session, "devin-swe21-low").await;
    prompt(&client, &session, "Second.", &environment).await;
    let second = settled_job(&sandbox, &client, &session).await.state;

    pick_model(&client, &session, "devin-swe21-gone").await;
    let failed = failed_turn(&sandbox, &client, &session, &environment, "Third.").await;
    let journal = journal(&sandbox);
    let prompts = prompt_texts(&journal);

    assert_eq!(
        (
            first,
            listed.unavailable,
            default,
            second,
            failed,
            journaled(&journal, "initialize", Part::Param("protocolVersion")),
            journaled(&journal, "session/set_config_option", Part::Param("configId")),
            journaled(&journal, "session/set_config_option", Part::Param("value")),
            prompts
                .iter()
                .map(|text| {
                    (
                        text.starts_with("<rho_instructions>\n"),
                        text.contains("<rho_run>\n"),
                    )
                })
                .collect::<Vec<_>>(),
            prompts.last().is_some_and(|text| text.ends_with("\n\nSecond.")),
        ),
        (
            JobState::Completed,
            None,
            Some((17, devin("devin-2-5"))),
            JobState::Completed,
            Some(format!(
                "acp: session/set_config_option `devin_version`: value `devin-swe21-gone` is not advertised (available: {OFFERED})"
            )),
            vec![serde_json::json!(2); 3],
            vec![serde_json::json!("devin_version")],
            vec![serde_json::json!("devin-swe21-low")],
            vec![(true, true), (false, true)],
            true,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session on Devin opens only in Bypass: Devin runs every tool
// on its own VM and asks no permission, so the open refuses another mode,
// the config's or one its new asks for, as `PermissionModeUnsupported`
// naming why and the modes Devin takes, as the runtime list does, before
// any Devin process starts. One its new asks to open in Bypass opens
// there, whatever the config's mode, as a client's draft of a Devin
// session shows it.
// Owner: daemon session open on Devin (devin_runtime fence, open_failed).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_devin_session_opens_only_in_bypass() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    sandbox.set_permission_mode("auto");
    let client = sandbox.start_daemon("tool-call").await;
    let refused = |mode: PermissionMode, label: &str, named: &str| {
        Err((
            Some(ErrorCode::PermissionModeUnsupported),
            format!("could not open session: Devin can't run {label}; it takes Bypass: devin agents run only in Bypass, not {named}: Devin runs every tool on its own cloud VM and asks no permission, so Rho cannot fence or approve its tool calls"),
            Some(
                serde_json::to_value(PermissionModeUnsupported::new(
                    AgentRuntime::Devin,
                    mode,
                    vec![PermissionMode::Bypass],
                ))
                .unwrap(),
            ),
        ))
    };

    let mut opened = Vec::new();
    for asked in [
        None,
        Some(PermissionMode::AllowEdits),
        Some(PermissionMode::Bypass),
    ] {
        let query = devin_query(&sandbox, &environment);
        let query = match asked {
            Some(mode) => query.permission_mode(mode),
            None => query,
        };
        opened.push(open_queried(&client, &query).await.map(|(_, mode)| mode));
    }
    let listed = client
        .request::<RuntimeList>(&RuntimeListParams::new(environment.clone()))
        .await
        .unwrap()
        .runtimes
        .into_iter()
        .find(|runtime| runtime.runtime == AgentRuntime::Devin)
        .unwrap()
        .permission_modes;

    assert_eq!(
        (opened, listed, journal(&sandbox).exists()),
        (
            vec![
                refused(PermissionMode::Auto, "Auto", "auto"),
                refused(PermissionMode::AllowEdits, "Allow edits", "allow_edits"),
                Ok(PermissionMode::Bypass)
            ],
            Some(vec![PermissionMode::Bypass]),
            false,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a Devin session that opened in the Bypass its new asked for,
// under a config in another mode, keeps it: unloaded and reopened, it runs
// in Bypass, rather than fail to reopen in the config's.
// Owner: daemon session open on Devin (kept settings).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_devin_session_reopens_in_the_mode_its_new_asked_for() {
    use rho_protocol::{methods::SessionAttach, SessionAttachParams};

    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    sandbox.set_permission_mode("auto");
    let client = sandbox
        .start_daemon_with("tool-call", &super::sessions::UNLOAD_SOON)
        .await;
    let query = devin_query(&sandbox, &environment).permission_mode(PermissionMode::Bypass);
    let (session, _) = open_queried(&client, &query).await.unwrap();
    sandbox.wait_unloaded(&session, /*times*/ 1).await;

    // Kept attached, so the reopened session stays loaded.
    let (person, _notifications) = sandbox.connect_following().await;
    person
        .request::<SessionAttach>(&SessionAttachParams {
            session: session.clone(),
            after: None,
            environment: environment.clone(),
            setup: SessionSetup::default(),
        })
        .await
        .unwrap();
    let reopened = client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session,
            change: SessionChange::RuntimeOptions {
                options: BTreeMap::new(),
            },
        })
        .await
        .unwrap();

    assert_eq!(
        reopened.options.permission_mode.current,
        PermissionMode::Bypass,
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a person can choose Devin and a model of its for the sessions a
// session starts before any Devin run listed its models, since nothing
// probes Devin for them; the turn that runs it refuses a model Devin lacks.
// A model of another runtime is still refused.
// Owner: started-session defaults (sessions/configure.rs, runtimes.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_can_start_on_a_devin_model_before_devin_listed_any() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let choose = |model: ModelRef| {
        let params = SessionConfigureParams {
            session: parent.clone(),
            change: SessionChange::StartedSessionRuntime {
                runtime: AgentRuntime::Devin,
                model: Some(model),
            },
        };
        let client = &client;
        async move { client.request::<SessionConfigure>(&params).await }
    };

    let unlisted = choose(devin("devin-swe21-low")).await.map(|_| ());
    let foreign = choose(ModelRef {
        provider: "claude-code".to_owned(),
        model: "opus".to_owned(),
    })
    .await
    .map(|_| ())
    .map_err(|error| match error {
        ClientError::Rpc { error, .. } => error.error_code(),
        error => panic!("the change failed outside the protocol: {error}"),
    });

    assert_eq!(
        (unlisted.is_ok(), foreign),
        (true, Err(Some(ErrorCode::InvalidParams))),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a Devin turn starts only once the workspace's branch is pushed:
// Devin's VM sees only what is, so a commit not pushed fails the turn,
// naming the branch to push, before any Devin process starts; once pushed,
// the turn runs, and its prompt names the commit Devin is to check out.
// Owner: Devin runs and the person's workspace (devin_runtime workspace,
// git published).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_devin_turn_waits_for_the_workspace_to_be_pushed() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    sandbox.set_permission_mode("bypass");
    one_commit_unpushed(&sandbox);
    let workspace = &sandbox.workspace;
    let client = sandbox.start_daemon("tool-call").await;
    let session = open_on_devin(&sandbox, &client, &environment, &[])
        .await
        .expect("the session opens");

    let refused = failed_turn(&sandbox, &client, &session, &environment, "Unpushed.").await;
    let devin_started = journal(&sandbox).exists();
    git(workspace, &["push", "--quiet"]);
    let pushed = git(workspace, &["rev-parse", "HEAD"]);
    prompt(&client, &session, "Pushed.", &environment).await;
    let ran = settled_job(&sandbox, &client, &session).await.state;
    let prompts = prompt_texts(&journal(&sandbox));

    assert_eq!(
        (
            refused,
            devin_started,
            ran,
            prompts
                .iter()
                .map(|text| {
                    text.contains("<rho_run>\n")
                        && text.contains("example.com/owner/name")
                        && text.contains(&pushed)
                })
                .collect::<Vec<_>>(),
        ),
        (
            Some(unpushed_main()),
            false,
            JobState::Completed,
            vec![true],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a Devin session opens with the runtime options a person sets and
// takes a change to them until its first turn starts; each turn starts
// Devin on them, also after a daemon restart reopens the session, whose
// clients see them on attach, an option the runtime list leaves out
// included. Once its first turn started a change is refused, typed, naming
// the option. The runtime list shows only the option a person chooses,
// `platform`; an option Devin does not offer is then refused at open,
// naming every one it does.
// Owner: daemon sessions' runtime options (sessions/new.rs, configure.rs,
// acp_turns, the shared advertised-value check in acp_runtime).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_devin_session_keeps_the_options_a_person_sets_before_its_first_turn() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    sandbox.set_permission_mode("bypass");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = open_on_devin(&sandbox, &client, &environment, &[("platform", "windows")])
        .await
        .expect("the session opens");
    let before = set_options(
        &client,
        &session,
        &[("persona_slug", "dana"), ("platform", "macos")],
    )
    .await;
    prompt(&client, &session, "First.", &environment).await;
    let first = settled_job(&sandbox, &client, &session).await.state;
    let after = set_options(&client, &session, &[("platform", "linux")]).await;
    let listed = client
        .request::<RuntimeList>(&RuntimeListParams::new(environment.clone()))
        .await
        .unwrap()
        .runtimes
        .into_iter()
        .find(|runtime| runtime.runtime == AgentRuntime::Devin)
        .and_then(|runtime| runtime.options)
        .map(|seen| {
            seen.options
                .into_iter()
                .map(|option| option.id)
                .collect::<Vec<_>>()
        });
    let refused_id = open_on_devin(&sandbox, &client, &environment, &[("platfrom", "macos")]).await;

    // Killed, as a crash would: the next daemon reopens it from its file.
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    prompt(&client, &session, "Second.", &environment).await;
    let second = settled_job(&sandbox, &client, &session).await.state;
    let (mut follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    let replayed = follower
        .leave()
        .await
        .into_iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::RuntimeOptions { options } => Some(options),
            _ => None,
        })
        .collect::<Vec<_>>();
    let journal = journal(&sandbox);

    assert_eq!(
        (
            before,
            first,
            after,
            listed,
            refused_id,
            second,
            replayed,
            journaled(&journal, "session/set_config_option", Part::Param("configId")),
            journaled(&journal, "session/set_config_option", Part::Param("value")),
        ),
        (
            Ok(()),
            JobState::Completed,
            Err((
                Some(ErrorCode::EngineUnsupported),
                "could not set `platform`: the session has already started, and Devin opened it with its options at its first turn".to_owned(),
            )),
            Some(vec!["platform".to_owned()]),
            Err((
                Some(ErrorCode::InvalidParams),
                "Devin offers no option `platfrom`; it offers `org_id`, `repos`, `persona_slug`, `platform`".to_owned(),
            )),
            JobState::Completed,
            vec![runtime_options(&[("persona_slug", "dana"), ("platform", "macos")])],
            ["persona_slug", "platform", "persona_slug", "platform"].map(serde_json::Value::from).to_vec(),
            ["dana", "macos", "dana", "macos"].map(serde_json::Value::from).to_vec(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a value Devin does not offer fails the session's first turn
// before its prompt, naming the
// values Devin takes, and leaves the options to change, since Devin never
// took the prompt; the next turn runs on the value set then.
// Owner: daemon sessions' runtime options (acp_turns, which marks the
// options taken only once a prompt reached the agent).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_turn_devin_refuses_leaves_the_options_to_change() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = open_on_devin(&sandbox, &client, &environment, &[("platform", "solaris")])
        .await
        .expect("values are the turn's to check");
    let failed = failed_turn(&sandbox, &client, &session, &environment, "First.").await;
    let changed = set_options(&client, &session, &[("platform", "macos")]).await;
    prompt(&client, &session, "Second.", &environment).await;
    let second = settled_job(&sandbox, &client, &session).await.state;
    let journal = journal(&sandbox);

    assert_eq!(
        (
            failed,
            changed,
            second,
            journaled(&journal, "session/set_config_option", Part::Param("value")),
            prompt_texts(&journal)
                .iter()
                .map(|text| text.ends_with("Second."))
                .collect::<Vec<_>>(),
        ),
        (
            Some("acp: session/set_config_option `platform`: value `solaris` is not advertised (available: linux, macos, windows)".to_owned()),
            Ok(()),
            JobState::Completed,
            vec![serde_json::json!("macos")],
            // Only the second turn's prompt reached Devin.
            vec![true],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a value Devin offers now but did not when the daemon last saw
// its options, as a repository added to the org since, passes the open,
// and the first turn, which checks it against what Devin offers then,
// sets it. The list the daemon saw would have refused it.
// Owner: daemon sessions' runtime options (runtime_options::check, which
// leaves values to the turn).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_value_devin_added_since_its_options_were_seen_reaches_the_turn() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    // A first session shows the daemon Devin's options.
    let seen = open_on_devin(&sandbox, &client, &environment, &[])
        .await
        .expect("the session opens");
    prompt(&client, &seen, "First.", &environment).await;
    settled_job(&sandbox, &client, &seen).await;
    // As if Devin had offered no macOS VM then.
    let cache = sandbox
        .isolated
        .rho_home()
        .join("state/cache/devin-options.json");
    let mut offered: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache).expect("the first turn saw the options"))
            .unwrap();
    drop_value(&mut offered, "macos");
    std::fs::write(&cache, serde_json::to_vec(&offered).unwrap()).unwrap();
    let listed_macos = client
        .request::<RuntimeList>(&RuntimeListParams::new(environment.clone()))
        .await
        .unwrap()
        .runtimes
        .into_iter()
        .find(|runtime| runtime.runtime == AgentRuntime::Devin)
        .and_then(|runtime| runtime.options)
        .map(|seen| {
            seen.options
                .iter()
                .filter(|option| option.id == "platform")
                .flat_map(|option| &option.values)
                .any(|value| value.value == "macos")
        });

    let session = open_on_devin(&sandbox, &client, &environment, &[("platform", "macos")]).await;
    let ran = match &session {
        Ok(session) => {
            prompt(&client, session, "Second.", &environment).await;
            Some(settled_job(&sandbox, &client, session).await.state)
        }
        Err(_) => None,
    };

    assert_eq!(
        (
            listed_macos,
            session.map(drop),
            ran,
            journaled(
                &journal(&sandbox),
                "session/set_config_option",
                Part::Param("value")
            ),
        ),
        (
            Some(false),
            Ok(()),
            Some(JobState::Completed),
            vec![serde_json::json!("macos")],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Drops every object that offers `value` from the lists in `json`,
/// whatever the shape: the cache keeps ACP's grouped and ungrouped selects
/// as the agent sent them.
fn drop_value(json: &mut serde_json::Value, value: &str) {
    match json {
        serde_json::Value::Array(items) => {
            items.retain(|item| item.get("value").and_then(|v| v.as_str()) != Some(value));
            items.iter_mut().for_each(|item| drop_value(item, value));
        }
        serde_json::Value::Object(fields) => {
            fields
                .values_mut()
                .for_each(|field| drop_value(field, value));
        }
        _ => {}
    }
}

// Covers: a Devin turn whose CLI nobody is signed in to fails before any
// Devin process starts, telling the person to sign in, and runs once they
// did as it says, with `rho login devin`, whose `--device-auth` asks the
// Devin CLI for its pasted-token flow.
// Owner: Devin runs and the Devin CLI's sign-in (devin_runtime auth and
// session, `rho login devin`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_devin_turn_asks_for_a_sign_in_first() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    std::fs::write(signed_out(&sandbox), "").unwrap();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = open_on_devin(&sandbox, &client, &environment, &[])
        .await
        .expect("the session opens");

    let refused = failed_turn(&sandbox, &client, &session, &environment, "Signed out.").await;
    let relayed = signed_out(&sandbox).with_extension("relayed").exists();
    let logged_in = sandbox
        .rho("fixed")
        .envs(environment.iter())
        // A desktop, where the CLI would open a browser unless asked not to.
        .env("DISPLAY", ":0")
        .args(["login", "devin", "--device-auth"])
        .status()
        .unwrap()
        .success();
    let login = std::fs::read_to_string(signed_out(&sandbox).with_extension("login")).ok();
    prompt(&client, &session, "Signed in.", &environment).await;
    let ran = settled_job(&sandbox, &client, &session).await.state;

    assert_eq!(
        (refused, relayed, logged_in, login, ran),
        (
            Some("devin is not signed in: run /login devin, or `rho login devin` in a shell, then try again".to_owned()),
            false,
            true,
            Some("auth login --force-manual-token-flow".to_owned()),
            JobState::Completed,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a frontend can distinguish a missing CLI from a signed-out one,
// then see a sign-in without starting a cloud session.
// Owner: daemon runtime list over the scripted Devin CLI.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_runtime_list_says_devin_is_signed_out_until_a_sign_in() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    std::fs::write(signed_out(&sandbox), "").unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    let params = RuntimeListParams::new(environment.clone()).with_sign_in_probe();
    let devin = async || {
        let devin = client
            .request::<RuntimeList>(&params)
            .await
            .unwrap()
            .runtimes
            .into_iter()
            .find(|runtime| runtime.runtime == AgentRuntime::Devin)
            .unwrap();
        (devin.unavailable, devin.signed_out.is_some())
    };

    let signed_out_seen = sandbox
        .poll_until("the list to say devin is signed out", async || {
            let (unavailable, signed_out) = devin().await;
            signed_out.then_some((unavailable, signed_out))
        })
        .await;
    let logged_in = sandbox
        .rho("fixed")
        .envs(environment.iter())
        .args(["login", "devin", "--device-auth"])
        .status()
        .unwrap()
        .success();
    let signed_in_marker = signed_out(&sandbox).with_extension("signed-in");
    let signed_in_seen = sandbox
        .poll_until("the list to stop saying devin is signed out", async || {
            let (unavailable, signed_out) = devin().await;
            (!signed_out && signed_in_marker.exists()).then_some((unavailable, signed_out))
        })
        .await;

    assert_eq!(
        (
            signed_out_seen,
            logged_in,
            signed_in_seen,
            signed_out(&sandbox).with_extension("relayed").exists(),
            journal(&sandbox).exists(),
        ),
        ((None, true), true, (None, false), false, false),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a list must not run a client-selected executable without both
// an explicit request and a frontend authorized to run it.
// Owner: daemon protocol dispatch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_runtime_list_probes_only_for_an_opted_in_frontend() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    let params = RuntimeListParams::new(
        environment
            .clone()
            .into_iter()
            .chain([("RHO_TEST_PLAIN_LIST".to_owned(), "1".to_owned())])
            .collect(),
    );
    std::fs::write(signed_out(&sandbox), "").unwrap();
    let frontend = sandbox.start_daemon("tool-call").await;
    let agent = sandbox.connect_as_agent().await;
    agent.request::<RuntimeList>(&params).await.unwrap();
    let probe = RuntimeListParams::new(environment).with_sign_in_probe();
    for request in [probe.clone(), params.clone().with_path_refresh()] {
        let refused = agent.request::<RuntimeList>(&request).await.unwrap_err();
        assert_eq!(refused.error_code(), Some(ErrorCode::CapabilityRequired));
    }
    let list = async |params: &RuntimeListParams| {
        frontend
            .request::<RuntimeList>(params)
            .await
            .unwrap()
            .runtimes
            .into_iter()
            .find(|info| info.runtime == AgentRuntime::Devin)
            .unwrap()
            .signed_out
    };
    assert_eq!(list(&params).await, None);
    sandbox
        .poll_until("signed-out hint", async || list(&probe).await)
        .await;
    assert_eq!(list(&params).await, None);
    assert!(!signed_out(&sandbox).with_extension("plain").exists());
    for variable in ["HOME", "XDG_DATA_HOME"] {
        let mut other = probe.clone();
        other.environment = probe
            .environment
            .iter()
            .filter(|(name, _)| *name != variable)
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .chain([(variable.to_owned(), sandbox.workspace.display().to_string())])
            .collect();
        assert_eq!(list(&other).await, None, "shared a hint across {variable}");
    }
}

// Covers: a new Devin session opens on the workspace's repository, which
// Devin lists only on a later page of its `repos` values, read by cursor;
// one the org doesn't list fails the turn before its prompt, naming the
// org and every repository it lists, until `repos: ""` runs it without
// one; the session's own options are set first, as an `org_id` would
// change what Devin lists; and a `repos` the session names wins, also one
// only a later page lists (rho 3.18 refused that as not advertised).
// Owner: Devin runs (devin_runtime repos) and the ACP v2 setup's paging
// (acp_runtime v2 pages, setup).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_devin_session_opens_on_the_workspace_repository_devin_lists() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    sandbox.set_permission_mode("bypass");
    one_commit_unpushed(&sandbox);
    let workspace = &sandbox.workspace;
    git(workspace, &["push", "--quiet"]);
    let origin = |name: &str| {
        let url = format!("https://example.com/owner/{name}.git");
        git(workspace, &["remote", "set-url", "origin", &url]);
    };
    let client = sandbox.start_daemon("tool-call").await;

    origin("missing");
    let unlisted = open_on_devin(&sandbox, &client, &environment, &[])
        .await
        .expect("the session opens");
    let refused = failed_turn(&sandbox, &client, &unlisted, &environment, "Unlisted.").await;
    let opted_out = set_options(&client, &unlisted, &[("repos", "")]).await;
    prompt(&client, &unlisted, "Without one.", &environment).await;
    let without = settled_job(&sandbox, &client, &unlisted).await.state;

    origin("name");
    let listed = open_on_devin(&sandbox, &client, &environment, &[("persona_slug", "dana")])
        .await
        .expect("the session opens");
    prompt(&client, &listed, "Listed.", &environment).await;
    let on_listed = settled_job(&sandbox, &client, &listed).await.state;

    let named = open_on_devin(
        &sandbox,
        &client,
        &environment,
        &[("repos", "rho-fixture/tools")],
    )
    .await
    .expect("the session opens");
    prompt(&client, &named, "Named.", &environment).await;
    let on_named = settled_job(&sandbox, &client, &named).await.state;
    let journal = journal(&sandbox);
    let next_page = serde_json::json!({"cognition.ai/after": "cursor-after-page-1"});

    assert_eq!(
        (
            refused,
            opted_out,
            [without, on_listed, on_named],
            journaled(&journal, "session/set_config_option", Part::Param("value")),
            journaled(&journal, "session/set_config_option", Part::Param("_meta")),
            prompt_texts(&journal).len(),
        ),
        (
            Some("devin can't reach example.com/owner/missing: organization \"Personal\" doesn't list it (it lists: rho-fixture/repo, rho-fixture/Docs, owner/name, rho-fixture/tools); connect it in Devin, or set the repos option to \"\" to run without one".to_owned()),
            Ok(()),
            [JobState::Completed; 3],
            ["", "dana", "", "owner/name", "", "rho-fixture/tools"]
                .map(serde_json::Value::from)
                .to_vec(),
            vec![
                next_page.clone(),
                serde_json::Value::Null,
                next_page.clone(),
                serde_json::Value::Null,
                next_page,
                serde_json::Value::Null,
            ],
            3,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: opening without a list, then dropping only the vanished field once
// Devin lists its choices. Edits cannot opt into hidden options or touch other rows.
// Owner: daemon session creation and its revisioned runtime defaults table.
#[tokio::test]
async fn runtime_defaults_follow_the_listing_not_the_first_turn() {
    use super::config_tables::{get, put, set};
    use rho_protocol::{ConfigTable, SetupModel, TableChange};
    use serde_json::json;

    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    sandbox.set_config(
        "bypass",
        r#"
[runtime_defaults.devin]
model = { provider = "devin", model = "gone" }
options = { platform = "macos" }
[runtime_defaults.absent]
options = { other = "keep" }
"#,
    );
    let client = sandbox.start_daemon("tool-call").await;
    let table = ConfigTable::RuntimeDefaults;
    let before = get(&client, table).await;
    let query = devin_query(&sandbox, &environment);
    let unseen = client.request::<SessionNewQueried>(&query).await.unwrap();
    assert_eq!(unseen.options.model.current, devin("gone"));
    let mut explicit = query.clone();
    explicit.params.setup.model = Some(SetupModel::new(devin("devin-auto")));
    explicit.runtime_options = runtime_options(&[("platform", "linux")]);
    let first = client
        .request::<SessionNewQueried>(&explicit)
        .await
        .unwrap();
    assert_eq!(first.options.model.current, devin("devin-auto"));
    prompt(&client, &first.session, "First.", &environment).await;
    assert_eq!(
        settled_job(&sandbox, &client, &first.session).await.state,
        JobState::Completed
    );
    let opened = client.request::<SessionNewQueried>(&query).await.unwrap();
    assert_eq!(opened.options.model.current, devin("default"));
    let (mut follower, attached) =
        Follower::attach(&sandbox, &opened.session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    let events = follower.leave().await;
    assert!(events
        .iter()
        .any(|(_, e)| matches!(e, SessionEvent::Notice { .. })));
    let kept = events.iter().find_map(|(_, event)| match event {
        SessionEvent::RuntimeOptions { options } => Some(options),
        _ => None,
    });
    assert_eq!(kept, Some(&runtime_options(&[("platform", "macos")])));
    assert_eq!(get(&client, table).await.entries, before.entries);
    for change in [
        put("rho", json!({})),
        put("absent", json!({})),
        put("devin", json!({"options":{"repos":"x"}})),
        put("devin", json!({"options":{"platform":"gone"}})),
        put("devin", json!({"model":devin("also-gone")})),
        put("devin", json!({"permission_mode":"bypass"})),
    ] {
        assert_eq!(
            set(&client, table, &before.revision, vec![change]).await,
            Err(ErrorCode::InvalidParams)
        );
    }
    let revision = set(
        &client,
        table,
        &before.revision,
        vec![
            put("devin", json!({"model":devin("gone")})),
            put("devin", json!({"model":devin("devin-ultra")})),
        ],
    )
    .await
    .unwrap();
    let changed = client.request::<SessionNewQueried>(&query).await.unwrap();
    assert_eq!(changed.options.model.current, devin("devin-ultra"));
    set(
        &client,
        table,
        &revision,
        vec![TableChange::Remove {
            key: "devin".into(),
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        get(&client, table).await.entries,
        vec![before.entries[0].clone()]
    );
}
