//! Rho's setting that trusts projects' hooks, through the real binary: whose
//! sessions it decides for, and what a change reaches.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{HooksTrustSet, SessionNew, SessionPrompt, SessionPullRequestList},
    ChildRole, Client, ClientEnvironment, ContentBlock, HooksTrustSetParams, IdleWake,
    SessionEvent, SessionId, SessionNewParams, SessionPromptParams, SessionPullRequestListParams,
    SessionSetup,
};
use serde_json::json;

use super::{
    pull_requests::{rho_reading_github, FakeGitHub, OPEN_PULL_REQUEST},
    sessions::{settled, settled_job, Follower, Sandbox, UNLOAD_SOON},
};

const HOOKS_VARIABLE: &str = "RHO_TRUST_PROJECT_HOOKS";

/// A sandbox whose project has a hook that writes each tool call's `PROBE`
/// variable to a file outside the project.
struct Hooked(Sandbox);

impl Hooked {
    fn new() -> Self {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("bypass");
        let hooked = Self(sandbox);
        let hook = format!(
            "printf '%s\\n' \"$PROBE\" >> '{}' && printf '{{\"version\": 1, \"decision\": \"continue\"}}'",
            hooked.ran_file().display()
        );
        let file = hooked.0.workspace.join(".rho/hooks.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            file,
            format!(
                "version = 1\n\n[[hook]]\nid = \"probe\"\non = \"before_tool_use\"\ntools = [\"bash\"]\ncommand = [\"/bin/sh\", \"-c\", {hook:?}]\nenv = [\"PROBE\"]\ntimeout = \"10s\"\n"
            ),
        )
        .unwrap();
        hooked
    }

    fn ran_file(&self) -> std::path::PathBuf {
        self.0.workspace.parent().unwrap().join("project-hook.txt")
    }

    /// The probes the hook ran for.
    fn ran(&self) -> Vec<String> {
        std::fs::read_to_string(self.ran_file())
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The client's environment, saying `hooks` of the project's.
    fn environment(&self, probe: &str, hooks: Option<&str>) -> ClientEnvironment {
        let said = hooks.map(|value| (HOOKS_VARIABLE.to_owned(), value.to_owned()));
        self.0
            .client_environment()
            .into_iter()
            .chain([("PROBE".to_owned(), probe.to_owned())])
            .chain(said)
            .collect()
    }

    /// Prompts `session` with the tool call `call` and waits for its turn.
    async fn prompt(
        &self,
        client: &Client,
        session: &SessionId,
        call: &serde_json::Value,
        environment: ClientEnvironment,
    ) {
        client
            .request::<SessionPrompt>(&SessionPromptParams {
                author: rho_protocol::PromptAuthor::Person,
                session: session.clone(),
                content: vec![ContentBlock::Text {
                    text: call.to_string(),
                }],
                timeout_ms: None,
                idempotency_key: None,
                environment,
                grant: None,
            })
            .await
            .unwrap();
        settled_job(&self.0, client, session).await;
    }
}

fn runs_a_command() -> serde_json::Value {
    json!({"id": "bash", "name": "bash", "arguments": {"command": "true"}})
}

async fn set_trust(client: &Client, trusted: bool) {
    client
        .request::<HooksTrustSet>(&HooksTrustSetParams::new(trusted))
        .await
        .unwrap();
}

// Covers: Rho's setting decides for a session whose client knows it and
// sends no variable, as `rho run`'s own process does, a variable that is sent wins either way, and an older
// client's silence trusts nothing whatever the setting says. The person is
// told that hooks are off only in the sessions the setting would decide for
// while nobody chose. A miss runs a project's commands outside the sandbox
// for an app whose own switch is off, or hides why hooks do not run.
// Owner: daemon session open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_setting_decides_only_for_clients_that_know_it_and_say_nothing() {
    let hooked = Hooked::new();
    let old = hooked.0.start_daemon("tool-call").await;
    let knowing = hooked.0.connect_knowing_hooks_setting().await;
    let clients = [
        ("knowing", &knowing, None),
        ("knowing", &knowing, Some("1")),
        ("knowing", &knowing, Some("0")),
        ("old", &old, None),
        ("old", &old, Some("1")),
    ];
    let mut told = Vec::new();
    for setting in [None, Some(true), Some(false)] {
        if let Some(trusted) = setting {
            set_trust(&knowing, trusted).await;
        }
        for (name, client, hooks) in clients {
            let probe = format!("{setting:?} {name} {hooks:?}");
            let environment = hooked.environment(&probe, hooks);
            let session = hooked
                .0
                .new_session_with_environment(client, environment.clone())
                .await;
            let (mut follower, _) = Follower::attach(&hooked.0, &session, Vec::new(), None).await;
            hooked
                .prompt(client, &session, &runs_a_command(), environment)
                .await;
            follower
                .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
                .await;
            let cards = follower
                .events
                .iter()
                .filter(|(_, event)| matches!(event, SessionEvent::Card { .. }));
            if cards.count() > 0 {
                told.push(probe);
            }
        }
        // A run the terminal's own process runs, without the daemon.
        let ran = hooked
            .0
            .rho("tool-call")
            .env("PROBE", format!("{setting:?} rho run"))
            .args(["run", &runs_a_command().to_string()])
            .status()
            .unwrap();
        assert!(ran.success(), "{ran}");
    }

    assert_eq!(
        (hooked.ran(), told),
        (
            [
                "None knowing Some(\"1\")",
                "None old Some(\"1\")",
                "Some(true) knowing None",
                "Some(true) knowing Some(\"1\")",
                "Some(true) old Some(\"1\")",
                "Some(true) rho run",
                "Some(false) knowing Some(\"1\")",
                "Some(false) old Some(\"1\")",
            ]
            .map(str::to_owned)
            .to_vec(),
            vec!["None knowing None".to_owned()],
        ),
        "log:\n{}",
        hooked.0.isolated.daemon_log()
    );
}

// Covers: a session the setting trusted keeps its hooks while it is open
// after the setting is turned off, but a session it starts then runs none:
// the setting's word is never passed on as the client's. While the setting
// is on, a session started by one without the trust gets none either. A
// miss runs hooks in new sessions after the person turned them off.
// Owner: daemon session open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_session_follows_the_setting_but_never_beyond_its_starter() {
    let hooked = Hooked::new();
    let old = hooked.0.start_daemon("tool-call").await;
    let knowing = hooked.0.connect_knowing_hooks_setting().await;
    set_trust(&knowing, true).await;
    let trusted = hooked
        .0
        .new_session_with_environment(&knowing, hooked.environment("open", None))
        .await;
    let untrusted = hooked
        .0
        .new_session_with_environment(&old, hooked.environment("open", None))
        .await;
    let starts = json!({
        "id": "start",
        "name": "sessions",
        "arguments": {
            "action": "new",
            "workspace": hooked.0.workspace,
            "prompt": runs_a_command().to_string(),
        },
    });
    let start_from = async |client: &Client, starter: &SessionId, probe: &str| {
        let environment = hooked.environment(probe, None);
        hooked.prompt(client, starter, &starts, environment).await;
        let parent = settled_job(&hooked.0, client, starter).await.id;
        settled(&hooked.0, client, |job| {
            job.parent.as_ref() == Some(&parent)
                && job.child.as_ref().map(|child| child.role) == Some(ChildRole::Started)
        })
        .await;
    };

    start_from(
        &old,
        &untrusted,
        "setting on, child of an untrusted session",
    )
    .await;
    set_trust(&knowing, false).await;
    let environment = hooked.environment("setting off, session still open", None);
    hooked
        .prompt(&knowing, &trusted, &runs_a_command(), environment)
        .await;
    start_from(
        &knowing,
        &trusted,
        "setting off, child of a trusted session",
    )
    .await;

    assert_eq!(
        hooked.ran(),
        ["setting off, session still open"],
        "log:\n{}",
        hooked.0.isolated.daemon_log()
    );
}

// Covers: an agent's prompt that reopens a session which opened without
// hooks trust does not give it the setting's, which its app's own switch may
// have refused. A miss runs a project's commands in an untrusted session as
// soon as its starter speaks to it again.
// Owner: daemon session prompt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_prompt_gives_a_session_it_reopens_no_hooks_trust() {
    let hooked = Hooked::new();
    let sandbox = &hooked.0;
    let old = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    set_trust(&old, true).await;
    let open = || sandbox.new_session_with_environment(&old, hooked.environment("open", None));
    let (starter, target) = (open().await, open().await);
    // Saves both, so the idle unload loses neither.
    for session in [&starter, &target] {
        let environment = hooked.environment("first", None);
        hooked
            .prompt(&old, session, &runs_a_command(), environment)
            .await;
    }
    sandbox.wait_unloaded(&target, 1).await;

    let marker = sandbox.workspace.join("prompted");
    let command = json!({
        "id": "bash", "name": "bash", "arguments": {"command": "touch prompted"},
    });
    let prompts = json!({
        "id": "prompt",
        "name": "sessions",
        "arguments": {"action": "prompt", "session": target, "prompt": command.to_string()},
    });
    let environment = hooked.environment("reopened by an agent", None);
    hooked.prompt(&old, &starter, &prompts, environment).await;
    sandbox
        .poll_until("the prompted session's command", async || {
            marker.exists().then_some(())
        })
        .await;

    assert_eq!(
        hooked.ran(),
        Vec::<String>::new(),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: news for a session that trusted its project's hooks opens nothing
// while nobody chose whether Rho trusts them, and once someone does, the
// same news opens it, with what the choice leaves of its trust. A miss runs
// hooks whose switch may be off, or loses the news for good.
// Owner: daemon opening of a session with no client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn news_waits_for_the_first_choice_of_hooks_trust() {
    let hooked = Hooked::new();
    let sandbox = &hooked.0;
    let github = FakeGitHub::checks_running(sandbox);
    let daemon = rho_reading_github(sandbox, "tool-call", github.answer());
    let (mut daemon, client) = sandbox.spawn_daemon(daemon, &UNLOAD_SOON).await;
    let environment = hooked.environment("opened", Some("1"));
    let session = client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment: environment.clone(),
            agent: None,
            setup: SessionSetup {
                idle_wake: IdleWake::Turn,
                ..SessionSetup::default()
            },
            parent: None,
            grant: None,
            worktree: false,
        })
        .await
        .unwrap()
        .session;
    let steps = json!({ "script": [
        [{
            "id": "watch",
            "name": "watch_pull_request",
            "arguments": { "pull_request": OPEN_PULL_REQUEST },
        }],
        [{ "id": "fix", "name": "bash", "arguments": { "command": "touch fixed" } }],
    ]});
    hooked.prompt(&client, &session, &steps, environment).await;
    sandbox.wait_unloaded(&session, 1).await;
    // Restarted, it reads the pull request at once, not at its next minute.
    let stopped = sandbox.rho("tool-call").args(["daemon", "stop"]).status();
    assert!(stopped.unwrap().success());
    daemon.wait().unwrap();
    github.fail_a_check();
    let daemon = rho_reading_github(sandbox, "tool-call", github.answer());
    let (_daemon, client) = sandbox.spawn_daemon(daemon, &UNLOAD_SOON).await;
    sandbox
        .poll_until("the daemon to say why it opens nothing", async || {
            // Has the daemon read the pull request before its next minute.
            client
                .request::<SessionPullRequestList>(&SessionPullRequestListParams::new(vec![
                    session.clone(),
                ]))
                .await
                .unwrap();
            let log = sandbox.isolated.daemon_log();
            log.contains("was never set").then_some(())
        })
        .await;
    let fixed = sandbox.workspace.join("fixed");
    let opened_undecided = fixed.exists();

    set_trust(&client, true).await;
    sandbox
        .poll_until("the news to open the session", async || {
            fixed.exists().then_some(())
        })
        .await;

    assert_eq!(
        (opened_undecided, hooked.ran()),
        // One run, without its client's variables.
        (false, vec![String::new()]),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
