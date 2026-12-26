//! The slash commands an agent names in a daemon session: the session lists
//! them for its clients, and sends one alone, whatever rho has for the agent.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAttach, SessionPrompt},
    Client, ClientEnvironment, ContentBlock, IdleWake, SessionAttachParams, SessionEvent,
    SessionId, SessionOptions, SessionPromptParams, SessionSetup,
};

use super::{
    fake_claude_journal, fake_claude_playing, journaled, new_claude_session, prompt, settled_job,
    tools::new_woken_claude_session, Follower, Part, Sandbox,
};

fn names(options: &SessionOptions) -> Vec<String> {
    options
        .commands
        .iter()
        .map(|command| match &command.input_hint {
            Some(hint) => format!("{} {hint}", command.name),
            None => command.name.clone(),
        })
        .collect()
}

/// The commands a client that opens `session` now is told.
async fn listed(sandbox: &Sandbox, session: &SessionId) -> Vec<String> {
    let (_, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    names(&attached.options)
}

/// The text blocks of each prompt the agent heard.
fn prompts(sandbox: &Sandbox) -> Vec<Vec<String>> {
    journaled(
        &fake_claude_journal(sandbox),
        "session/prompt",
        Part::Param("prompt"),
    )
    .iter()
    .map(|blocks| {
        let blocks = blocks.as_array().into_iter().flatten();
        blocks
            .filter_map(|block| block["text"].as_str().map(str::to_owned))
            .collect()
    })
    .collect()
}

// Covers: the commands an agent names as its session starts, before any turn
// reads its updates, and those it names in a turn, reach the session's
// clients, less the ones that change rho's own settings and the agent's
// internal ones; a client that opens the session later reads the last list,
// also from another daemon, and after a turn whose agent names none; on ACP
// v1 and v2.
// Owner: daemon sessions on an external runtime (slash commands).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_lists_the_commands_its_agent_names() {
    for script in ["session_commands.json", "session_v2_commands.json"] {
        let sandbox = Sandbox::new();
        let environment = fake_claude_playing(&sandbox, script);
        sandbox.set_permission_mode("bypass");
        let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
        let session = new_claude_session(&sandbox, &client, environment.clone()).await;
        let (mut live, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        let before = names(&attached.options);
        prompt(&client, &session, "First.", &environment).await;
        live.read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
            .await;
        let mut changes: Vec<Vec<String>> = Vec::new();
        for (_, event) in live.leave().await {
            if let SessionEvent::OptionsChanged { options } = event {
                changes.push(names(&options));
            }
        }
        let later = listed(&sandbox, &session).await;
        // Killed, as a crash would: the next daemon reads what it kept.
        drop(client);
        daemon.kill().unwrap();
        daemon.wait().unwrap();
        let client = sandbox.start_daemon("tool-call").await;
        prompt(&client, &session, "Second.", &environment).await;
        settled_job(&sandbox, &client, &session).await;
        let reopened = listed(&sandbox, &session).await;

        let first = vec!["compact <instructions>".to_owned()];
        let last = vec!["compact <instructions>".to_owned(), "context".to_owned()];
        assert_eq!(
            (before, changes, later, reopened),
            (vec![], vec![first, last.clone()], last.clone(), last),
            "{script}; log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

/// A person's prompt `text` to `session`, to which their client adds
/// `context`.
async fn prompt_with_context(
    client: &Client,
    session: &SessionId,
    context: &str,
    text: &str,
    environment: &ClientEnvironment,
) {
    client
        .request::<SessionPrompt>(&SessionPromptParams {
            author: rho_protocol::PromptAuthor::Person,
            session: session.clone(),
            content: vec![
                ContentBlock::Context {
                    text: context.into(),
                },
                ContentBlock::Text { text: text.into() },
            ],
            timeout_ms: None,
            environment: environment.clone(),
            idempotency_key: None,
            grant: None,
        })
        .await
        .expect("the prompt starts a turn");
}

// Covers: a command goes to the agent with nothing ahead of it, listed or
// not, though the instructions changed and the client added context; both go
// with the next message, once, also from another daemon. Ahead of the command
// they would make it text.
// Owner: daemon sessions on an external runtime (slash commands).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_goes_alone_and_the_next_message_carries_what_waited() {
    const RULE: &str = "changed-rule-delta";
    const CONTEXT: &str = "the client's context";
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_commands.json");
    sandbox.set_permission_mode("bypass");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    prompt(&client, &session, "First.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    std::fs::write(sandbox.isolated.home.join(".rho/AGENTS.md"), RULE).unwrap();
    prompt_with_context(&client, &session, CONTEXT, "/compact keep it", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    for text in ["/model opus", "Second.", "Third."] {
        prompt(&client, &session, text, &environment).await;
        settled_job(&sandbox, &client, &session).await;
    }

    let prompts = prompts(&sandbox);
    let carried = prompts[3].concat();
    assert_eq!(
        (
            &prompts[..3],
            carried.matches(RULE).count(),
            carried.matches(CONTEXT).count(),
            prompts[3].last().map(String::as_str),
            &prompts[4..],
        ),
        (
            [
                vec!["First.".to_owned()],
                vec!["/compact keep it".to_owned()],
                vec!["/model opus".to_owned()],
            ]
            .as_slice(),
            1,
            1,
            Some("Second."),
            [vec!["Third.".to_owned()]].as_slice(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a daemon restart that cuts a turn short before its run sent the
// prompt sends that prompt again as it would have gone: a command alone, its
// context with the next message; a message with its context, which the next
// one then goes without.
// Owner: daemon sessions on an external runtime (slash commands).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_resends_a_command_alone_and_no_context_twice() {
    const CONTEXT: &str = "the client's context";
    for (cut, resent, next) in [
        ("/compact", vec!["/compact"], vec![CONTEXT, "Next."]),
        ("Second.", vec![CONTEXT, "Second."], vec!["Next."]),
    ] {
        let sandbox = Sandbox::new();
        let environment = fake_claude_playing(&sandbox, "session_commands_unsent.json");
        sandbox.set_permission_mode("bypass");
        let client = sandbox.start_daemon("tool-call").await;
        let session = new_woken_claude_session(&sandbox, &client, environment.clone()).await;
        prompt(&client, &session, "First.", &environment).await;
        settled_job(&sandbox, &client, &session).await;
        prompt_with_context(&client, &session, CONTEXT, cut, &environment).await;
        sandbox
            .poll_until("the agent to hold the turn", async || {
                let held = sandbox.workspace.join("resume-stalled");
                held.exists().then_some(())
            })
            .await;
        let restarted = sandbox
            .rho("tool-call")
            .args(["daemon", "restart"])
            .status()
            .unwrap();
        assert!(restarted.success());
        // As the terminal reattaches, taking the daemon's turns.
        let client = sandbox.connect().await;
        client
            .request::<SessionAttach>(&SessionAttachParams {
                session: session.clone(),
                after: None,
                environment: environment.clone(),
                setup: SessionSetup {
                    idle_wake: IdleWake::Turn,
                    ..SessionSetup::default()
                },
            })
            .await
            .unwrap();
        settled_job(&sandbox, &client, &session).await;
        prompt(&client, &session, "Next.", &environment).await;
        settled_job(&sandbox, &client, &session).await;

        assert_eq!(
            prompts(&sandbox),
            [vec!["First."], resent, next],
            "{cut}; log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}
