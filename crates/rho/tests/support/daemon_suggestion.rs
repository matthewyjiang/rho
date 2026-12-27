//! The person's suggested next message (`behavior.suggest_next_message`),
//! through the real binary, its socket and a scripted model host: when one
//! is asked for, what the model is sent, and what the session's clients
//! are shown.

use std::sync::{mpsc, Mutex};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{ConfigGet, ConfigSet, SessionCancel, SessionConfigure, SessionPromptQueried},
    Client, ConfigGetParams, ConfigLayer, ConfigNamespace, ConfigSetParams, ContentBlock, JobState,
    PromptAuthor, SessionCancelParams, SessionChange, SessionConfigureParams, SessionEvent,
    SessionId, SessionPart, SessionPromptParams, SessionPromptQuery, SessionSetup, SettingChange,
    SettingKey, SettingValue,
};
use rho_sdk::model::MessageTime;
use serde_json::{json, Value};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use super::{
    scripted_host::{Reply, ScriptedHost},
    sessions::{is_state, settled_job, Follower, Sandbox, DEADLINE},
};

/// What the workspace's file holds, which only a tool's output shows.
const FILE_TEXT: &str = "only-in-the-tool-output";

/// A model host that replies to each turn at once and holds each suggestion
/// until the test answers it, one at a time.
struct Host {
    host: ScriptedHost,
    /// The suggestion requests, as each begins to wait for its answer.
    asked: UnboundedReceiver<Value>,
    answers: mpsc::Sender<&'static str>,
}

impl Host {
    fn spawn() -> Self {
        let (ask, asked) = unbounded_channel();
        let (answers, waiting) = mpsc::channel();
        let waiting = Mutex::new(waiting);
        let host = ScriptedHost::spawn(&["mock-model"], move |request| {
            let messages = request["messages"].as_array().unwrap();
            let instruction = text(&messages[0]);
            if instruction.starts_with("You predict") {
                // Locked before it is told, so the test answers this one.
                let waiting = waiting.lock().unwrap();
                ask.send(request.clone()).unwrap();
                return Reply::Text(waiting.recv().unwrap());
            }
            if instruction.starts_with("You name") {
                return Reply::Text("A title");
            }
            let last = text(messages.last().unwrap());
            // A prompt has the time it was sent on a line above it.
            match MessageTime::strip_rendered_prefix(&last).unwrap_or(&last) {
                "read notes.txt" => Reply::ToolCall {
                    name: "read_file",
                    arguments: json!({"path": "notes.txt"}),
                },
                "wait" => loop {
                    std::thread::park();
                },
                _ => Reply::Text("Done. Shall I commit?"),
            }
        });
        Self {
            host,
            asked,
            answers,
        }
    }

    /// Writes a config whose sessions run on this host, with the setting
    /// `on` and the TOML `rest`.
    fn configure(&self, sandbox: &Sandbox, on: bool, rest: &str) {
        std::fs::write(
            &sandbox.isolated.config_path,
            format!(
                "[model]\nprovider = \"mock\"\nmodel = \"mock-model\"\nauth = \"none\"\n\n\
                 [web_search]\nmode = \"off\"\n\n\
                 [behavior]\nsuggest_next_message = {on}\n\n{rest}\n{}",
                self.host.provider_table("mock")
            ),
        )
        .unwrap();
    }

    /// Starts the daemon without the fixture provider, which would stand in
    /// for this host.
    async fn start(&self, sandbox: &Sandbox) -> Client {
        let mut command = sandbox.rho("fixed");
        command.env_remove("RHO_AUTOMATION_TEST_MODE");
        sandbox.spawn_daemon(command, &[]).await.1
    }

    async fn asked(&mut self) -> Value {
        tokio::time::timeout(DEADLINE, self.asked.recv())
            .await
            .expect("a suggestion is asked for")
            .unwrap()
    }
}

/// The text of a Chat Completions message.
fn text(message: &Value) -> String {
    match &message["content"] {
        Value::String(text) => text.clone(),
        content => content
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect(),
    }
}

/// What the suggestion `request` tells the model of the conversation.
fn told(request: &Value) -> String {
    text(&request["messages"][1])
}

fn is_suggestion(text: Option<&str>) -> impl Fn(&SessionEvent) -> bool + '_ {
    move |event| matches!(event, SessionEvent::Suggestion { text: got } if got.as_deref() == text)
}

/// The suggestions `follower` was told, in order.
fn suggestions(follower: &Follower) -> Vec<Option<&str>> {
    follower
        .events
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::Suggestion { text } => Some(text.as_deref()),
            _ => None,
        })
        .collect()
}

async fn switch(client: &Client, on: bool) {
    let namespace = ConfigNamespace::Agent;
    let revision = client
        .request::<ConfigGet>(&ConfigGetParams {
            namespace: namespace.clone(),
        })
        .await
        .unwrap()
        .revision;
    client
        .request::<ConfigSet>(&ConfigSetParams {
            namespace,
            layer: ConfigLayer::Global,
            revision,
            writer: None,
            changes: vec![SettingChange::Set {
                key: SettingKey::new("behavior.suggest_next_message"),
                value: SettingValue::Bool(on),
            }],
        })
        .await
        .unwrap();
}

/// Prompts `session` as session `from`'s agent does with session control.
async fn prompt_from(sandbox: &Sandbox, client: &Client, from: &SessionId, session: &SessionId) {
    let grant = json!({"depth": 1, "access": "write", "workspaces": "any"});
    let mut query = SessionPromptQuery::from(SessionPromptParams {
        author: PromptAuthor::Person,
        session: session.clone(),
        content: vec![ContentBlock::Text {
            text: "from another session".into(),
        }],
        timeout_ms: None,
        environment: sandbox.client_environment(),
        idempotency_key: None,
        grant: Some(serde_json::from_value(grant).unwrap()),
    });
    query.from = Some(from.clone());
    client
        .request::<SessionPromptQueried>(&query)
        .await
        .unwrap();
}

/// The suggestion requests the usage ledger holds, as their session and
/// outcome.
fn recorded(sandbox: &Sandbox) -> Vec<(String, String)> {
    let ledger =
        rusqlite::Connection::open(sandbox.isolated.rho_home().join("usage.sqlite3")).unwrap();
    let mut rows = ledger
        .prepare(
            "SELECT session_id, request_outcome FROM usage_events
             WHERE purpose = 'suggestion' ORDER BY request_outcome",
        )
        .unwrap();
    rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

// Covers: after a person's turn the model is sent the person's message and
// the reply, never a tool's output, and no tools; its answer reaches the
// session's clients, one that attaches later included; a new turn takes it
// back and ends the request still under way, whose answer never shows;
// turning the setting off takes it back at once; and the ledger counts
// every request on the session, as `suggestion`.
// Owner: daemon suggestions (`sessions/suggestion.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_turn_brings_a_suggestion_until_something_starts() {
    let mut host = Host::spawn();
    let sandbox = Sandbox::new();
    std::fs::write(sandbox.workspace.join("notes.txt"), FILE_TEXT).unwrap();
    host.configure(&sandbox, /*on*/ true, "");
    let client = host.start(&sandbox).await;
    let session = sandbox.new_session(&client).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    sandbox
        .prompt_text(&client, &session, "read notes.txt")
        .await
        .unwrap();
    let first = host.asked().await;
    host.answers.send(" Yes, commit it.\n").unwrap();
    let shown = is_suggestion(Some("Yes, commit it."));
    follower.read_until(&shown).await;
    let (mut latecomer, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    latecomer.read_until(&shown).await;

    sandbox
        .prompt_text(&client, &session, "thanks")
        .await
        .unwrap();
    host.asked().await;
    sandbox
        .prompt_text(&client, &session, "go on")
        .await
        .unwrap();
    host.answers.send("Too late").unwrap();
    host.asked().await;
    host.answers.send("Push it").unwrap();
    follower.read_until(is_suggestion(Some("Push it"))).await;
    switch(&client, /*on*/ false).await;
    follower.read_until(is_suggestion(None)).await;

    let usage = sandbox
        .poll_until("the ledger to hold every request", async || {
            Some(recorded(&sandbox)).filter(|rows| rows.len() >= 3)
        })
        .await;
    let of_session = |outcome: &str| (session.to_string(), outcome.to_owned());
    assert_eq!(
        (
            told(&first),
            first.get("tools"),
            first.to_string().contains(FILE_TEXT),
            suggestions(&follower),
            usage,
        ),
        (
            "The person's last messages, oldest first:\n\n\"read notes.txt\"\n\n\
             The agent's last reply:\n\n\"Done. Shall I commit?\""
                .to_owned(),
            None,
            false,
            vec![Some("Yes, commit it."), None, Some("Push it"), None],
            vec![
                of_session("cancelled"),
                of_session("completed"),
                of_session("completed"),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: no request is sent while the setting is off, as it is by default,
// nor after a turn another session prompted, a failed one or a cancelled
// one; the next turn of the person's asks, with none of that session's words
// nor a shell command's output added since. A session that isn't saved, as a
// side chat, asks for none.
// Owner: daemon suggestions (`sessions/suggestion.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_finished_turn_of_the_persons_asks_for_a_suggestion() {
    let mut host = Host::spawn();
    let sandbox = Sandbox::new();
    host.configure(&sandbox, /*on*/ false, "");
    let client = host.start(&sandbox).await;
    let session = sandbox.new_session(&client).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let ended = async |prompted: Result<(), _>, state: JobState| {
        let job = settled_job(&sandbox, &client, &session).await;
        assert_eq!(
            (prompted.is_ok(), job.state),
            (state != JobState::Failed, state)
        );
    };

    let off = sandbox.prompt_text(&client, &session, "hello").await;
    ended(off, JobState::Completed).await;
    // The first of these also ends what the person's turn may still ask,
    // so the setting changes with nothing under way.
    let other = sandbox.new_session(&client).await;
    let agent = sandbox.connect_as_agent().await;
    prompt_from(&sandbox, &agent, &other, &session).await;
    ended(Ok(()), JobState::Completed).await;
    switch(&client, /*on*/ true).await;
    prompt_from(&sandbox, &agent, &other, &session).await;
    ended(Ok(()), JobState::Completed).await;
    let unsaved = SessionSetup {
        without: [SessionPart::Saving].into(),
        ..SessionSetup::default()
    };
    let unsaved = sandbox.new_session_with_setup(&client, unsaved).await;
    sandbox
        .prompt_text(&client, &unsaved, "in a side chat")
        .await
        .unwrap();
    settled_job(&sandbox, &client, &unsaved).await;
    // A command the daemon does not run.
    let failed = sandbox.prompt_text(&client, &session, "/clear").await;
    ended(failed, JobState::Failed).await;
    let cancelled = sandbox.prompt_text(&client, &session, "wait").await;
    client
        .request::<SessionCancel>(&SessionCancelParams {
            session: session.clone(),
        })
        .await
        .unwrap();
    ended(cancelled, JobState::Cancelled).await;
    // What the terminal sends for `!cat .env`.
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change: SessionChange::Context {
                text: "TOKEN=1".into(),
                display: "!cat .env\n\nTOKEN=1".into(),
            },
        })
        .await
        .unwrap();

    sandbox
        .prompt_text(&client, &session, "thanks")
        .await
        .unwrap();
    let first = host.asked().await;
    host.answers.send("Commit it").unwrap();
    follower.read_until(is_suggestion(Some("Commit it"))).await;

    assert_eq!(
        (
            told(&first),
            suggestions(&follower),
            host.asked.try_recv().ok()
        ),
        (
            "The person's last messages, oldest first:\n\n\"hello\"\n\n\"wait\"\n\n\"thanks\"\n\n\
             The agent's last reply:\n\n\"Done. Shall I commit?\""
                .to_owned(),
            vec![Some("Commit it")],
            None,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session another runtime runs, which has no model of Rho's,
// asks for nothing until a model is chosen for the agent, then asks that
// one with what the person, and no other agent, said since it was loaded.
// Owner: daemon suggestions (`sessions/suggestion.rs`).
// Unix: its agent is a shell shim that execs the scripted ACP agent.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_runtimes_session_suggests_once_a_model_is_chosen() {
    use super::acp_sessions::{fake_claude_playing, new_claude_session, prompt};

    let mut host = Host::spawn();
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_replies.json");
    host.configure(&sandbox, /*on*/ true, "");
    let client = host.start(&sandbox).await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    prompt(&client, &session, "first", &environment).await;
    follower.read_until(is_state(JobState::Completed)).await;
    // Ends what the person's turn may still ask before the model is chosen.
    let agent = sandbox.connect_as_agent().await;
    prompt(&agent, &session, "from an agent", &environment).await;
    follower.read_until(is_state(JobState::Completed)).await;
    host.configure(
        &sandbox,
        /*on*/ true,
        "[internal_agents.prompt-suggestion]\nprovider = \"mock\"\nmodel = \"mock-model\"\nauth = \"none\"\n",
    );
    prompt(&client, &session, "second", &environment).await;
    let first = host.asked().await;
    host.answers.send("Commit it").unwrap();
    follower.read_until(is_suggestion(Some("Commit it"))).await;

    assert_eq!(
        (told(&first), suggestions(&follower)),
        (
            "The person's last messages, oldest first:\n\n\"first\"\n\n\"second\"\n\n\
             The agent's last reply:\n\n\"rho-claude-replies-resumed\""
                .to_owned(),
            vec![Some("Commit it")],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: with only an AWS login, a suggestion model on Bedrock whose entry
// names no auth asks for an API key.
// Owner: internal agent auth, for suggestions
// Unix: its `aws` is a shell script.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_suggestion_on_bedrock_signs_in_with_the_aws_login() {
    use super::bedrock::{client_with_aws, prompt};

    let host = Host::spawn();
    let sandbox = Sandbox::new();
    host.configure(
        &sandbox,
        /*on*/ true,
        "[providers.aws-bedrock]\nregion = \"us-west-2\"\n\n\
         [internal_agents.prompt-suggestion]\nprovider = \"aws-bedrock\"\n\
         model = \"us.anthropic.claude-haiku-4-5-20251001-v1:0\"\n",
    );
    let ran = sandbox.workspace.join("ran");
    let environment = client_with_aws(
        &sandbox,
        &format!("echo \"$*\" >> '{}'; exit 1", ran.display()),
    );
    let client = host.start(&sandbox).await;
    let session = sandbox
        .new_session_with_environment(&client, environment.clone())
        .await;
    prompt(&client, &session, environment).await;
    let printed = sandbox
        .poll_until("the suggestion to export credentials", async || {
            let printed = std::fs::read_to_string(&ran).ok()?;
            printed.ends_with('\n').then_some(printed)
        })
        .await;
    assert_eq!(
        printed.lines().next(),
        Some("configure export-credentials --format process")
    );
}
