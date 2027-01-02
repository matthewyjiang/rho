//! Sessions another session starts (#1714): the daemon records the job
//! writing the starting session as the new session's parent, and the new
//! session's turns wait for capacity in the daemon-wide agent budget, as
//! subagent runs do. A new session opens in the permission mode, on the
//! model and at the reasoning level a person chose for the sessions its
//! parent starts, and keeps that choice for the sessions it starts.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        ConfigGet, ConfigSchemaMethod, ConfigSet, JobList, SessionCancel, SessionConfigure,
        SessionList, SessionNew,
    },
    AgentRuntime, Budget, ChildInfo, ChildRole, Client, ConfigGetParams, ConfigLayer,
    ConfigNamespace, ConfigSchemaParams, ConfigSetParams, IdleWake, JobListParams, JobState,
    JobSummary, MessageOrigin, PermissionMode, QueuePlace, ReasoningLevel, SessionCancelParams,
    SessionChange, SessionConfigureParams, SessionEvent, SessionId, SessionListParams,
    SessionNewParams, SessionNewResponse, SessionOptions, SessionSetup, SettingChange, SettingKey, SettingKind,
    SettingValue, StartedSessionDefaults,
};

use super::{
    message_origins::replayed_user_messages,
    sessions::{answer, blue, settled, settled_job, Follower, Sandbox, UNLOAD_SOON},
};

/// A `tool-call` fixture prompt that runs bash until `go` exists in its
/// workspace.
fn blocked() -> serde_json::Value {
    serde_json::json!({
        "id": "bash",
        "name": "bash",
        "arguments": {"command": "while [ ! -e go ]; do sleep 0.02; done"},
    })
}

/// Opens a session in the workspace that `parent` starts.
async fn start_child(sandbox: &Sandbox, client: &Client, parent: &SessionId) -> SessionId {
    open_child(sandbox, client, parent).await.session
}

/// Opens a session in the workspace that `parent` starts; the daemon's
/// answer.
async fn open_child(sandbox: &Sandbox, client: &Client, parent: &SessionId) -> SessionNewResponse {
    client
        .request::<SessionNew>(&child_request(sandbox, parent))
        .await
        .unwrap()
}

fn child_request(sandbox: &Sandbox, parent: &SessionId) -> SessionNewParams {
    SessionNewParams::new(sandbox.workspace.clone(), sandbox.client_environment())
        .parent(Some(parent.clone()))
}

/// Applies `change` to `session`; its options then.
async fn configure(client: &Client, session: &SessionId, change: SessionChange) -> SessionOptions {
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change,
        })
        .await
        .unwrap()
        .options
}

/// Attaches to `session`: its options, and the event its reset replay
/// sends right after the agent it runs as.
async fn attached(
    sandbox: &Sandbox,
    session: &SessionId,
) -> (SessionOptions, Option<SessionEvent>) {
    let (mut follower, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    follower
        .read_until(|event| !matches!(event, SessionEvent::Agent { .. }))
        .await;
    let after_agent = follower.events.pop().map(|(_, event)| event);
    (attached.options, after_agent)
}

/// The job of `session`'s turns, as `rho/job/list` reports it now.
async fn job_of(client: &Client, session: &SessionId) -> JobSummary {
    client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap()
        .jobs
        .into_iter()
        .find(|job| job.session.as_ref() == Some(session))
        .expect("the daemon lists the session's job")
}

// Covers: the sessions a session starts are child jobs of its job, and
// their turns queue on `behavior.agent_concurrency` in the order they were
// prompted, each prompt answering once its turn queued: one runs, the next
// waits first in line, a queued turn cancelled ends `cancelled` without
// running, and the waiting turn runs once the running one frees its slot.
// Owner: daemon session jobs and the shared agent budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_a_session_starts_are_its_children_and_share_the_agent_budget() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let [running, waiting, cancelled] = [
        start_child(&sandbox, &client, &parent).await,
        start_child(&sandbox, &client, &parent).await,
        start_child(&sandbox, &client, &parent).await,
    ];
    for child in [&running, &waiting, &cancelled] {
        sandbox.prompt_tool_call(&client, child, &blocked()).await;
    }
    let queued = sandbox
        .poll_until("the first turn to run", async || {
            let jobs = [
                job_of(&client, &running).await,
                job_of(&client, &waiting).await,
                job_of(&client, &cancelled).await,
            ];
            (jobs[0].state == JobState::Running).then_some(jobs)
        })
        .await;
    let parent_job = job_of(&client, &parent).await.id;
    let place = |position| {
        Some(QueuePlace {
            budget: Budget::AgentConcurrency,
            limit: 1,
            position,
        })
    };
    // A session opened with no agent named runs as the default agent, and
    // shows as its prompt from the moment it queues, cut at a word to 80
    // characters.
    let started = || {
        Some(
            ChildInfo::new(ChildRole::Started)
                .running_as("default", AgentRuntime::Rho)
                .titled(
                    r#"{"id":"bash","name":"bash","arguments":{"command":"while [ ! -e go ]; do sleep…"#
                        .to_owned(),
                ),
        )
    };
    assert_eq!(
        queued.map(|job| (job.parent, job.child, job.state, job.queue)),
        [
            (Some(parent_job.clone()), started(), JobState::Running, None),
            (
                Some(parent_job.clone()),
                started(),
                JobState::Queued,
                place(1)
            ),
            (
                Some(parent_job.clone()),
                started(),
                JobState::Queued,
                place(2)
            ),
        ],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );

    client
        .request::<SessionCancel>(&SessionCancelParams::new(cancelled.clone()))
        .await
        .unwrap();
    let withdrawn = settled_job(&sandbox, &client, &cancelled).await;
    let still_waiting = job_of(&client, &waiting).await;
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    let ended = [
        settled_job(&sandbox, &client, &running).await,
        settled_job(&sandbox, &client, &waiting).await,
    ];
    assert_eq!(
        (
            (withdrawn.state, withdrawn.queue),
            (still_waiting.state, still_waiting.queue),
            ended.map(|job| (job.state, job.queue)),
        ),
        (
            (JobState::Cancelled, None),
            (JobState::Queued, place(1)),
            [(JobState::Completed, None), (JobState::Completed, None)],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Sets `behavior.agent_concurrency` to `value`, as a client's settings
/// screen does.
async fn set_agent_concurrency(client: &Client, value: SettingValue) {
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
                key: SettingKey::new("behavior.agent_concurrency"),
                value,
            }],
        })
        .await
        .unwrap();
}

// Covers: the schema says the agent cap can be turned off; turning it off
// starts the turn waiting on it at once, and a number set again leaves both
// running while the next one queues.
// Owner: daemon settings and the shared agent budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_the_agent_cap_off_and_on_applies_at_once() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let schema = client
        .request::<ConfigSchemaMethod>(&ConfigSchemaParams {})
        .await
        .unwrap();
    let uncapped: Vec<_> = (schema.settings.iter())
        .filter(|spec| {
            matches!(
                spec.kind,
                SettingKind::Integer {
                    unlimited: true,
                    ..
                }
            )
        })
        .map(|spec| spec.key.as_str())
        .collect();
    assert_eq!(uncapped, ["behavior.agent_concurrency"]);
    let parent = sandbox.new_session(&client).await;
    let [first, second, third] = [
        start_child(&sandbox, &client, &parent).await,
        start_child(&sandbox, &client, &parent).await,
        start_child(&sandbox, &client, &parent).await,
    ];
    let reaches = async |session: &SessionId, state: JobState| {
        sandbox
            .poll_until("the turn to get there", async || {
                (job_of(&client, session).await.state == state).then_some(())
            })
            .await;
    };
    sandbox.prompt_tool_call(&client, &first, &blocked()).await;
    reaches(&first, JobState::Running).await;
    sandbox.prompt_tool_call(&client, &second, &blocked()).await;
    reaches(&second, JobState::Queued).await;

    let unlimited = SettingValue::Text(SettingValue::UNLIMITED.into());
    set_agent_concurrency(&client, unlimited).await;
    reaches(&second, JobState::Running).await;

    set_agent_concurrency(&client, SettingValue::Integer(1)).await;
    sandbox.prompt_tool_call(&client, &third, &blocked()).await;
    reaches(&third, JobState::Queued).await;
    assert_eq!(
        [
            job_of(&client, &first).await.state,
            job_of(&client, &second).await.state
        ],
        [JobState::Running, JobState::Running],
    );
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    for session in [&first, &second, &third] {
        settled_job(&sandbox, &client, session).await;
    }
}

// Covers: a session a `sessions new` call starts shows in the job list as
// the first line of its prompt, as plain text, until it is titled, and
// keeps it when no title lands; the session list labels it with its first
// message as plain text too. A miss lists the child untitled, so clients
// fall back to the raw prompt, Markdown and all.
// Owner: daemon session jobs, session catalog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_session_shows_its_prompts_plain_first_line_until_titled() {
    let sandbox = Sandbox::new();
    // Its title model titles no first message holding
    // `fixture-untitled-session`.
    let client = sandbox.start_titling_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let prompt = "# Fix the **parser** in `lexer.rs`\n\nSee [the issue](https://example.com/1). \
                  fixture-untitled-session";
    let start = serde_json::json!({
        "id": "start",
        "name": "sessions",
        "arguments": {"action": "new", "workspace": sandbox.workspace, "prompt": prompt},
    });
    sandbox.prompt_tool_call(&client, &parent, &start).await;
    let parent_job = settled_job(&sandbox, &client, &parent).await.id;
    let started = settled(&sandbox, &client, |job| {
        job.parent.as_ref() == Some(&parent_job)
            && job.child.as_ref().map(|child| child.role) == Some(ChildRole::Started)
    })
    .await;
    let session = started.session.clone().expect("a session job");
    let listed = client
        .request::<SessionList>(&SessionListParams::default())
        .await
        .unwrap()
        .sessions
        .into_iter()
        .find(|summary| summary.session == session)
        .and_then(|summary| summary.first_user_message);

    assert_eq!(
        (started.child.and_then(|child| child.title), listed),
        (
            Some("Fix the parser in lexer.rs".to_owned()),
            Some("Fix the parser in lexer.rs See the issue. fixture-untitled-session".to_owned()),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a started session's turn lends its slot while subagents it started
// are under way, so with a one-slot budget its subagent runs and the turn,
// which waits for that subagent's result, completes instead of holding the
// only slot its child needs (#1714).
// Owner: daemon shared agent budget, started-session turns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_session_lends_its_slot_to_the_subagents_it_waits_on() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let child = start_child(&sandbox, &client, &parent).await;
    let delegate = serde_json::json!({
        "id": "delegate",
        "name": "agent",
        "arguments": {"agent_id": "explorer", "prompt": "Look around."},
    });

    sandbox.prompt_tool_call(&client, &child, &delegate).await;
    let ended = settled_job(&sandbox, &client, &child).await;
    let subagent = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap()
        .jobs
        .into_iter()
        .find(|job| job.parent.as_ref() == Some(&ended.id))
        .map(|job| job.state);

    assert_eq!(
        (ended.state, subagent),
        (JobState::Completed, Some(JobState::Completed)),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a started session's turn that lent its slot to a subagent it
// started takes a slot again before its next model request: with a one-slot
// budget, while the subagent runs, the turn's job is `queued` again, first
// in line, and the turn ends once the subagent frees the slot.
// Owner: daemon shared agent budget, started-session model requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_sessions_model_request_waits_for_a_slot() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let child = start_child(&sandbox, &client, &parent).await;
    let delegate = serde_json::json!({
        "id": "delegate",
        "name": "agent",
        "arguments": {"agent_id": "default", "prompt": blocked().to_string()},
    });

    sandbox.prompt_tool_call(&client, &child, &delegate).await;
    let waiting = sandbox
        .poll_until(
            "the turn to wait for a slot while its subagent runs",
            async || {
                let jobs = client
                    .request::<JobList>(&JobListParams::default())
                    .await
                    .unwrap()
                    .jobs;
                let turn = jobs
                    .iter()
                    .find(|job| job.session.as_ref() == Some(&child))?;
                let subagent = jobs
                    .iter()
                    .find(|job| job.parent.as_ref() == Some(&turn.id))?;
                (subagent.state == JobState::Running && turn.state == JobState::Queued)
                    .then_some(turn.queue)
            },
        )
        .await;
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    let ended = settled_job(&sandbox, &client, &child).await;

    assert_eq!(
        (waiting, ended.state),
        (
            Some(QueuePlace {
                budget: Budget::AgentConcurrency,
                limit: 1,
                position: 1,
            }),
            JobState::Completed,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a subagent waiting for an answer to its question gives its slot
// back, so with a one-slot budget another started session runs meanwhile;
// once answered, the subagent waits first in line for the slot that session
// holds, its job queued with its place, and both sessions complete.
// Owner: daemon shared agent budget, subagent questions.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_waiting_for_an_answer_gives_its_slot_back() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let [asking, other] = [
        start_child(&sandbox, &client, &parent).await,
        start_child(&sandbox, &client, &parent).await,
    ];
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

    sandbox.prompt_tool_call(&client, &asking, &delegate).await;
    let request = sandbox
        .poll_until("the subagent to ask", async || {
            job_of(&client, &asking)
                .await
                .live?
                .inputs
                .first()
                .map(|input| input.id)
        })
        .await;
    sandbox.prompt_tool_call(&client, &other, &blocked()).await;
    sandbox
        .poll_until("the other session to take the slot", async || {
            (job_of(&client, &other).await.state == JobState::Running).then_some(())
        })
        .await;
    answer(&client, &asking, request, blue()).await.unwrap();
    let requeued = sandbox
        .poll_until("the answered subagent to wait for the slot", async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap()
                .jobs;
            let turn = jobs
                .iter()
                .find(|job| job.session.as_ref() == Some(&asking))?;
            let subagent = jobs
                .iter()
                .find(|job| job.parent.as_ref() == Some(&turn.id))?;
            (subagent.state == JobState::Queued).then_some(subagent.queue)
        })
        .await;
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    let ended = [
        settled_job(&sandbox, &client, &other).await.state,
        settled_job(&sandbox, &client, &asking).await.state,
    ];

    assert_eq!(
        (requeued, ended),
        (
            Some(QueuePlace {
                budget: Budget::AgentConcurrency,
                limit: 1,
                position: 1,
            }),
            [JobState::Completed, JobState::Completed],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a started session's turn waiting for a person lends its slot, so
// with a one-slot budget another started session runs meanwhile, while the
// first still waits for its answer (#1714).
// Owner: daemon shared agent budget, started-session turns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_session_waiting_for_a_person_lends_its_slot() {
    let sandbox = Sandbox::new();
    sandbox.set_config("supervised", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let [asking, other] = [
        start_child(&sandbox, &client, &parent).await,
        start_child(&sandbox, &client, &parent).await,
    ];
    let write = serde_json::json!({
        "id": "edit",
        "name": "write",
        "arguments": {"path": "note.txt", "content": "approved"},
    });

    sandbox.prompt_tool_call(&client, &asking, &write).await;
    sandbox
        .poll_until("the write to ask for approval", async || {
            (job_of(&client, &asking).await.state == JobState::WaitingForInput).then_some(())
        })
        .await;
    sandbox.prompt(&client, &other).await.unwrap();
    let ran = settled_job(&sandbox, &client, &other).await;

    assert_eq!(
        (ran.state, job_of(&client, &asking).await.state),
        (JobState::Completed, JobState::WaitingForInput),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a starter's choices must yield to a plugin agent's own model
// and reasoning independently, whether set in its file or in config.
// Owner: daemon setup of started sessions.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_session_keeps_the_agents_model_and_reasoning() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.isolated.home.join(".agents/plugins/kit");
    let agents = plugin.join("io.github.matthewyjiang.rho/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        plugin.join("plugin.json"),
        r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"kit","version":"1.0.0"}"#,
    )
    .unwrap();
    let cases = [
        ("inheriting", "", "grok-4.7", ReasoningLevel::Low),
        (
            "declared",
            "model: grok-4.6\nreasoning: high\n",
            "grok-4.6",
            ReasoningLevel::High,
        ),
        ("configured", "", "grok-4.6", ReasoningLevel::High),
        ("model-only", "", "grok-4.6", ReasoningLevel::Low),
    ];
    for (id, fields, ..) in cases {
        std::fs::write(
            agents.join(format!("{id}.md")),
            format!("---\ndescription: Fixture agent\n{fields}---\n\nDo the task.\n"),
        )
        .unwrap();
    }
    sandbox.set_config(
        "supervised",
        r#"[internal_agents.configured]
provider = "xai"
model = "grok-4.6"
reasoning = "high"

[internal_agents.model-only]
provider = "xai"
model = "grok-4.6"
"#,
    );
    let client = sandbox.start_daemon("fixed").await;
    let mut environment = sandbox.isolated.command_env();
    environment.push(("XAI_API_KEY".into(), "fixture-only".into()));
    let parent = sandbox.new_session(&client).await;
    let chosen = rho_protocol::ModelRef {
        provider: "xai".into(),
        model: "grok-4.7".into(),
    };
    configure(
        &client,
        &parent,
        SessionChange::StartedSessionModel {
            model: Some(chosen),
        },
    )
    .await;
    configure(
        &client,
        &parent,
        SessionChange::StartedSessionReasoning {
            level: Some(ReasoningLevel::Low),
        },
    )
    .await;
    for (agent, _, model, level) in cases {
        let options = client
            .request::<SessionNew>(&{
                let mut request = child_request(&sandbox, &parent).agent(Some(agent.to_owned()));
                request.environment = environment.iter().cloned().collect();
                request
            })
            .await
            .unwrap()
            .options;
        assert_eq!(
            (
                options.model.current.model.as_str(),
                options.reasoning.unwrap().current
            ),
            (model, level),
            "{agent}"
        );
    }
}

// Covers: the permission mode, model and reasoning level a person chose for
// the sessions a session starts outlast a daemon restart, and a reset
// replay of that session reports them; a session it starts then opens in
// that mode on that model at that level, and keeps them as its own choice,
// so a session that one starts does too. The choosing session itself, and
// a session it started before it chose, keep no settings of their own:
// after the restart both follow the config's new mode.
// Owner: daemon sessions other sessions start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_session_opens_with_what_a_person_chose_for_its_parent() {
    let sandbox = Sandbox::new();
    // Auto needs a classifier model, as a person's config gives it.
    let classifier = r#"[internal_agents.permission-classifier]
provider = "xai"
model = "grok-fixture"
auth = "xai-oauth"
"#;
    sandbox.set_config("bypass", classifier);
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let parent = sandbox.new_session(&client).await;
    let unchosen = start_child(&sandbox, &client, &parent).await;
    // Both saved, so the next daemon has their files to reopen.
    for session in [&parent, &unchosen] {
        sandbox.prompt(&client, session).await.unwrap();
        settled_job(&sandbox, &client, session).await;
    }
    // The one model the fixture surely runs: the config's.
    let configured = open_child(&sandbox, &client, &parent)
        .await
        .options
        .model
        .current;
    configure(
        &client,
        &parent,
        SessionChange::StartedSessionPermissionMode {
            mode: Some(PermissionMode::Auto),
        },
    )
    .await;
    configure(
        &client,
        &parent,
        SessionChange::StartedSessionModel {
            model: Some(configured.clone()),
        },
    )
    .await;
    configure(
        &client,
        &parent,
        SessionChange::StartedSessionReasoning {
            level: Some(ReasoningLevel::High),
        },
    )
    .await;
    drop(client);
    let stop = sandbox
        .rho("fixed")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();

    sandbox.set_config("supervised", classifier);
    let client = sandbox.start_daemon("fixed").await;
    // The attach loads the parent again, as its turn that starts a session
    // keeps it loaded.
    let (parent_options, reported) = attached(&sandbox, &parent).await;
    let (unchosen_options, _) = attached(&sandbox, &unchosen).await;
    let started = open_child(&sandbox, &client, &parent).await;
    let started_by_started = open_child(&sandbox, &client, &started.session).await;

    let settings = |options: &SessionOptions| {
        (
            options.permission_mode.current,
            options.model.current.clone(),
            options
                .reasoning
                .as_ref()
                .map(|reasoning| reasoning.current),
        )
    };
    let chosen = (
        PermissionMode::Auto,
        configured.clone(),
        Some(ReasoningLevel::High),
    );
    assert_eq!(
        (
            parent_options.permission_mode.current,
            unchosen_options.permission_mode.current,
            reported,
            settings(&started.options),
            settings(&started_by_started.options),
        ),
        (
            PermissionMode::Supervised,
            PermissionMode::Supervised,
            Some(SessionEvent::StartedSessionDefaults(
                StartedSessionDefaults {
                    permission_mode: Some(PermissionMode::Auto),
                    runtime: None,
                    model: Some(configured),
                    reasoning: Some(ReasoningLevel::High),
                }
            )),
            chosen.clone(),
            chosen,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a choice for the sessions a session starts that a person clears
// after the session reopened stays cleared once it reopens again, though
// the reopened session's conversation carried the saved choice: a reset
// replay reports none, and a session it starts opens in the config's mode.
// Owner: daemon sessions other sessions start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cleared_choice_stays_cleared_once_the_session_reopens() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "");
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let parent = sandbox.new_session(&client).await;
    let mode = |mode| SessionChange::StartedSessionPermissionMode { mode };
    // Kept attached, so the session stays loaded until the change applied.
    let (follower, _) = Follower::attach(&sandbox, &parent, Vec::new(), None).await;
    // Saved, so the unload has a file to reopen.
    sandbox.prompt(&client, &parent).await.unwrap();
    settled_job(&sandbox, &client, &parent).await;
    configure(&client, &parent, mode(Some(PermissionMode::Plan))).await;
    drop(follower);
    sandbox.wait_unloaded(&parent, /*times*/ 1).await;
    let (follower, _) = Follower::attach(&sandbox, &parent, Vec::new(), None).await;
    configure(&client, &parent, mode(None)).await;
    drop(follower);
    sandbox.wait_unloaded(&parent, /*times*/ 2).await;

    let (_, reported) = attached(&sandbox, &parent).await;
    let started = open_child(&sandbox, &client, &parent).await;

    assert_eq!(
        (reported, started.options.permission_mode.current),
        (
            Some(SessionEvent::StartedSessionDefaults(
                StartedSessionDefaults::default()
            )),
            PermissionMode::Bypass,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a started session a person rebinds with `/agent:` lists as a
// child running as the agent it was rebound to, still once the daemon
// unloaded it, rather than as the agent it opened as.
// Owner: daemon session jobs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rebound_child_lists_its_new_agent_once_it_unloads() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let parent = sandbox.new_session(&client).await;
    let child = start_child(&sandbox, &client, &parent).await;
    sandbox
        .prompt_text(&client, &child, "/agent:explorer summarize the notes")
        .await
        .unwrap();
    settled_job(&sandbox, &client, &child).await;
    sandbox.wait_unloaded(&child, /*times*/ 1).await;

    assert_eq!(
        job_of(&client, &child).await.child,
        Some(ChildInfo::new(ChildRole::Started).running_as("explorer", AgentRuntime::Rho)),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session a subagent starts after the daemon stopped tracking the
// subagent's run, here one that ended, opens with the choice of the session
// that owns the subagent, found through the subagent's file, rather than on
// the config's, which may be looser.
// Owner: daemon sessions other sessions start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_an_ended_subagent_starts_takes_its_owners_choice() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "");
    // The fixture makes the call the prompt spells out as JSON.
    let client = sandbox.start_daemon("tool-call").await;
    let lead = sandbox.new_session(&client).await;
    configure(
        &client,
        &lead,
        SessionChange::StartedSessionPermissionMode {
            mode: Some(PermissionMode::Plan),
        },
    )
    .await;
    let call = serde_json::json!({
        "id": "delegate",
        "name": "agent",
        "arguments": {"agent_id": "explorer", "prompt": "Look around."},
    });
    sandbox.prompt_tool_call(&client, &lead, &call).await;
    let lead_job = settled_job(&sandbox, &client, &lead).await.id;
    let subagent = sandbox
        .poll_until("the subagent's run to end", async || {
            client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap()
                .jobs
                .into_iter()
                .find(|job| {
                    job.parent.as_ref() == Some(&lead_job) && job.state == JobState::Completed
                })
                .and_then(|job| job.session)
        })
        .await;

    let started = open_child(&sandbox, &client, &subagent).await;

    assert_eq!(
        started.options.permission_mode.current,
        PermissionMode::Plan,
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a message one session sends another, which the daemon accepted
// while its turn waits for a slot, outlives the daemon, though nothing of
// the session was saved before. A restart runs it. After a stop it is held,
// with nothing of it in the conversation, until a person's next message,
// which runs first.
// Owner: daemon session turns and the shared agent budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_accepted_while_waiting_for_a_slot_outlives_the_daemon() {
    const MESSAGE: &str = "look at the parser next";
    const NEXT: &str = "go on";
    let taking_turns = || SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    for (ending, state) in [
        ("stop", JobState::Interrupted),
        ("restart", JobState::Completed),
    ] {
        let sandbox = Sandbox::new();
        sandbox.set_config("bypass", "agent_concurrency = 1\n");
        let client = sandbox.start_daemon("tool-call").await;
        let sender = sandbox.new_session(&client).await;
        let running = start_child(&sandbox, &client, &sender).await;
        let receiver = client
            .request::<SessionNew>(&child_request(&sandbox, &sender).setup(taking_turns()))
            .await
            .unwrap()
            .session;
        let reaches = async |session: &SessionId, state: JobState| {
            sandbox
                .poll_until("the turn to get there", async || {
                    (job_of(&client, session).await.state == state).then_some(())
                })
                .await;
        };
        sandbox
            .prompt_tool_call(&client, &running, &blocked())
            .await;
        reaches(&running, JobState::Running).await;
        let send = serde_json::json!({
            "id": "send",
            "name": "sessions",
            "arguments": {"action": "prompt", "session": receiver, "prompt": MESSAGE},
        });
        sandbox.prompt_tool_call(&client, &sender, &send).await;
        reaches(&receiver, JobState::Queued).await;
        reaches(&sender, JobState::Completed).await;

        let ended = sandbox
            .rho("tool-call")
            .args(["daemon", ending])
            .status()
            .unwrap();
        assert!(ended.success(), "log:\n{}", sandbox.isolated.daemon_log());
        if ending == "stop" {
            sandbox.start_daemon("tool-call").await;
        }

        let client = sandbox.connect().await;
        // Its client comes back, which a restart need not wait for.
        let _attached = Follower::attach_with_setup(
            &sandbox,
            &receiver,
            Vec::new(),
            /*after*/ None,
            taking_turns(),
        )
        .await;
        let ended_as = settled_job(&sandbox, &client, &receiver).await.state;
        let received = async || {
            let (_client, _notifications, shown) =
                replayed_user_messages(&sandbox, &receiver).await;
            shown
        };
        if ending == "stop" {
            assert_eq!(
                received().await,
                vec![],
                "nothing of a held message is saved"
            );
            sandbox.prompt_text(&client, &receiver, NEXT).await.unwrap();
        }
        let shown = sandbox
            .poll_until("the message to run", async || {
                let shown = received().await;
                shown
                    .iter()
                    .any(|(text, _)| text == MESSAGE)
                    .then_some(shown)
            })
            .await;
        let shown: Vec<_> = shown
            .into_iter()
            .map(|(text, origin)| match origin {
                Some(MessageOrigin::Session { id, .. }) => (text, Some(id)),
                _ => (text, None),
            })
            .collect();
        let mut expected = vec![(MESSAGE.to_owned(), Some(sender))];
        if ending == "stop" {
            expected.insert(0, (NEXT.to_owned(), None));
        }
        assert_eq!(
            (ended_as, shown),
            (state, expected),
            "{ending}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}
