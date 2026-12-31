//! Which runtime the sessions a lead starts open on, by who the lead runs
//! on, what a person chose for them, and the agent they run as; and the
//! choice itself on a lead on Claude Code.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::SessionNewQueried, AgentRuntime, Client, ClientError, ErrorCode, ModelRef,
    PermissionMode, ReasoningLevel, SessionChange, SessionEvent, SessionId, SessionNewParams,
    SessionNewQuery, SessionSetup, StartedSessionDefaults,
};

use super::{configure, end, switch, Stage};
use crate::{
    acp_sessions::on_claude_code,
    git_repo::init_repo,
    sessions::{Follower, Sandbox},
};

/// What runs a lead, which a person opened.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lead {
    Rho,
    Claude,
}

/// What a person chose for the sessions the lead starts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Chosen {
    /// Nothing: a lead opened on Claude Code chose it as it opened.
    Nothing,
    Rho,
    /// Claude Code, on its `opus`.
    Opus,
}

/// What a `new` names.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Names {
    Nothing,
    Agent(&'static str),
    AgentOnRho(&'static str),
    /// Claude Code, and no agent.
    Claude,
}

/// What became of a `new`.
#[derive(Clone, Debug, PartialEq)]
enum Opened {
    /// On rho's loop, whatever the model.
    Rho,
    /// On Claude Code, on this model.
    Claude(String),
    Refused {
        code: Option<ErrorCode>,
        /// Whether it names the lead that decided it, and what can't run
        /// there ([`why`]).
        names: bool,
    },
}

fn opus() -> ModelRef {
    ModelRef {
        provider: "claude-code".to_owned(),
        model: "opus".to_owned(),
    }
}

/// A user agent file named `id`, with `front_matter` added to its own.
fn write_agent(sandbox: &Sandbox, id: &str, front_matter: &str) {
    let agents = sandbox.isolated.home.join(".agents/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join(format!("{id}.md")),
        format!("---\ndescription: {id}\n{front_matter}---\nWork on your own.\n"),
    )
    .unwrap();
}

/// The agent the refusal of a `new` that names `names` must name.
fn why(names: Names) -> &'static str {
    match names {
        Names::Agent(agent) | Names::AgentOnRho(agent) => agent,
        Names::Nothing | Names::Claude => "",
    }
}

/// Opens a `lead` with `chosen` for the sessions it starts.
async fn lead(stage: &Stage, client: &Client, runs: Lead, chosen: Chosen) -> SessionId {
    let session = match runs {
        Lead::Claude => stage.open_lead(client).await,
        Lead::Rho => {
            start(stage, client, /*parent*/ None, Names::Agent("lead"))
                .await
                .expect("the lead opens on rho's loop")
                .0
        }
    };
    let choice = match chosen {
        Chosen::Nothing => return session,
        Chosen::Rho => (AgentRuntime::Rho, None),
        Chosen::Opus => (AgentRuntime::ClaudeCli, Some(opus())),
    };
    let (runtime, model) = choice;
    configure(
        client,
        &session,
        SessionChange::StartedSessionRuntime { runtime, model },
    )
    .await
    .expect("the lead takes the choice");
    session
}

/// A `new` that names `names`, under `parent`: the session and its model.
async fn start(
    stage: &Stage,
    client: &Client,
    parent: Option<&SessionId>,
    names: Names,
) -> Result<(SessionId, ModelRef), (Option<ErrorCode>, String)> {
    let (agent, runtime) = match names {
        Names::Nothing => (None, None),
        Names::Agent(agent) => (Some(agent), None),
        Names::AgentOnRho(agent) => (Some(agent), Some(AgentRuntime::Rho)),
        Names::Claude => (None, Some(AgentRuntime::ClaudeCli)),
    };
    let query = SessionNewQuery::new(
        SessionNewParams {
            cwd: stage.sandbox.workspace.clone(),
            environment: stage.environment.clone(),
            agent: agent.map(str::to_owned),
            setup: SessionSetup::default(),
            parent: parent.cloned(),
            grant: None,
            worktree: false,
        },
        runtime,
    );
    client
        .request::<SessionNewQueried>(&query)
        .await
        .map(|opened| (opened.session, opened.options.model.current))
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => (error.error_code(), error.message),
            error => panic!("the open failed outside the protocol: {error}"),
        })
}

// Covers: the runtime of a session a lead starts. A `new` naming no agent
// follows the person's choice, and so does one naming an agent that reports
// to its starter; an agent on its starter's model runs where the starter
// does, whatever that choice says; any other agent runs on rho's loop; a
// runtime the `new` names wins over all of them. An agent the runtime so
// decided can't run is refused, naming who decided it and why, rather than
// run on rho's loop, which nobody chose.
// Owner: daemon sessions other sessions start (sessions/started_agent.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_lead_starts_opens_where_its_agent_and_the_choice_say() {
    let stage = Stage::new();
    let sandbox = &stage.sandbox;
    write_agent(sandbox, "plain", "");
    write_agent(
        sandbox,
        "pinned",
        "starter_hears: reports\nmodel: openai/gpt-5.5\n",
    );
    write_agent(
        sandbox,
        "follower",
        "session_model: starter\nprompt: replace\n",
    );
    let client = sandbox.start_daemon("tool-call").await;
    let default = || Opened::Claude("default".to_owned());
    let on_opus = || Opened::Claude("opus".to_owned());
    let refused = || Opened::Refused {
        code: Some(ErrorCode::SessionOpenFailed),
        names: true,
    };
    // Rho's agent for a session that names none, which Claude Code's own is
    // not.
    write_agent(sandbox, "default", "session_model: starter\n");
    use Names::{Agent, AgentOnRho, Nothing};
    let cases = [
        (Lead::Rho, Chosen::Nothing, Nothing, Opened::Rho),
        (Lead::Rho, Chosen::Nothing, Agent("pr-worker"), Opened::Rho),
        (Lead::Rho, Chosen::Opus, Nothing, on_opus()),
        (Lead::Rho, Chosen::Opus, Agent("pr-worker"), on_opus()),
        (Lead::Rho, Chosen::Opus, Agent("orchestrator"), Opened::Rho),
        (Lead::Rho, Chosen::Opus, Agent("plain"), Opened::Rho),
        (
            Lead::Rho,
            Chosen::Opus,
            AgentOnRho("pr-worker"),
            Opened::Rho,
        ),
        (Lead::Rho, Chosen::Opus, Agent("pinned"), refused()),
        (Lead::Claude, Chosen::Nothing, Nothing, default()),
        (Lead::Claude, Chosen::Nothing, Agent("pr-worker"), default()),
        (Lead::Claude, Chosen::Rho, Nothing, Opened::Rho),
        (Lead::Claude, Chosen::Rho, Agent("pr-worker"), Opened::Rho),
        (Lead::Claude, Chosen::Rho, Agent("orchestrator"), default()),
        // Its starter's model, not the chosen one.
        (Lead::Claude, Chosen::Opus, Agent("orchestrator"), default()),
        (Lead::Claude, Chosen::Opus, Agent("plain"), Opened::Rho),
        (Lead::Claude, Chosen::Opus, Names::Claude, on_opus()),
        (Lead::Claude, Chosen::Rho, Agent("follower"), refused()),
    ];
    let mut seen = Vec::new();
    for (runs, chosen, names, _) in &cases {
        let lead = lead(&stage, &client, *runs, *chosen).await;
        let opened = match start(&stage, &client, Some(&lead), *names).await {
            Ok((_, model)) if model.provider == "claude-code" => Opened::Claude(model.model),
            Ok(_) => Opened::Rho,
            Err((code, message)) => Opened::Refused {
                code,
                names: message.contains(lead.as_str()) && message.contains(why(*names)),
            },
        };
        seen.push((*runs, *chosen, *names, opened));
    }

    assert_eq!(seen, cases, "log:\n{}", sandbox.isolated.daemon_log());
}

// Covers: the sessions a lead starts once it switched to Claude Code open
// there too, an orchestrator on the model the lead switched to, unless a
// person chose a model for them; a mode chosen for them stays.
// Owner: daemon runtime switch (runtime_switch.rs, choices.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_switched_lead_starts_follows_it_unless_a_person_chose() {
    let stage = Stage::new();
    let sandbox = &stage.sandbox;
    let client = sandbox.start_daemon("fixed").await;
    let in_plan = SessionChange::StartedSessionPermissionMode {
        mode: Some(PermissionMode::Plan),
    };
    let on_a_model = SessionChange::StartedSessionRuntime {
        runtime: AgentRuntime::Rho,
        model: Some(ModelRef {
            provider: "xai".to_owned(),
            model: "grok-fixture".to_owned(),
        }),
    };
    let cases = [
        (None, "claude-code/default", None),
        (
            Some(in_plan),
            "claude-code/default",
            Some(PermissionMode::Plan),
        ),
        (Some(on_a_model), "xai/grok-fixture", None),
    ];
    for (chosen, worker, mode) in cases {
        let name = format!("{chosen:?}");
        let lead = switch::on_rho(&stage, &client, "lead").await;
        if let Some(change) = chosen {
            configure(&client, &lead, change).await.unwrap();
        }
        switch::switch(&client, &lead)
            .await
            .expect("the lead switches");
        let mut opened = Vec::new();
        for agent in ["pr-worker", "orchestrator"] {
            let (_, model) = start(&stage, &client, Some(&lead), Names::Agent(agent))
                .await
                .expect("what it starts opens");
            opened.push(format!("{}/{}", model.provider, model.model));
        }
        let kept = choice_of(sandbox, &lead).await.pop().unwrap_or_default();
        assert_eq!(
            (opened, kept.permission_mode),
            (
                vec![worker.to_owned(), "claude-code/haiku".to_owned()],
                mode
            ),
            "{name}; log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

/// Each choice for the sessions a session starts `events` report, in order.
fn choices(events: &[SessionEvent]) -> Vec<StartedSessionDefaults> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::StartedSessionDefaults(chosen) => Some(chosen.clone()),
            _ => None,
        })
        .collect()
}

/// The choice a client that attaches to `session` reads.
async fn choice_of(sandbox: &Sandbox, session: &SessionId) -> Vec<StartedSessionDefaults> {
    let (mut follower, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    let shown: Vec<SessionEvent> = follower.leave().await.into_iter().map(|(_, e)| e).collect();
    choices(&shown)
}

// Covers: a lead a person opens on Claude Code keeps Claude Code for the
// sessions it starts, and a person changes that choice there as on rho's
// loop: a mode, a runtime with its model, and a level are taken, and a mode
// and a model such sessions could not open with are refused and change
// nothing. Attached clients hear each change; a daemon started after a
// crash still has it, and a choice then cleared stays cleared after
// another.
// Owner: daemon sessions on an external runtime (configure_agent,
// acp_turns/started).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_changes_what_a_claude_leads_sessions_open_with() {
    let stage = Stage::new();
    let sandbox = &stage.sandbox;
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let lead = stage.open_lead(&client).await;
    // Saved, so a later daemon has a file to reopen.
    stage.script(1, vec![end()]);
    stage.turn(&client, &lead).await;
    let (mut follower, attached) = Follower::attach(sandbox, &lead, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }

    let mode = |mode| SessionChange::StartedSessionPermissionMode { mode };
    let claude = |model: &str| SessionChange::StartedSessionRuntime {
        runtime: AgentRuntime::ClaudeCli,
        model: Some(ModelRef {
            model: model.to_owned(),
            ..opus()
        }),
    };
    let level = |level| SessionChange::StartedSessionReasoning { level };
    let mut answered = Vec::new();
    for change in [
        mode(Some(PermissionMode::Auto)),
        claude("not-listed"),
        mode(Some(PermissionMode::Plan)),
        claude("opus"),
        level(Some(ReasoningLevel::High)),
    ] {
        answered.push(configure(&client, &lead, change).await.map(drop));
    }
    let own = StartedSessionDefaults {
        runtime: Some(AgentRuntime::ClaudeCli),
        ..StartedSessionDefaults::default()
    };
    let in_plan = StartedSessionDefaults {
        permission_mode: Some(PermissionMode::Plan),
        ..own.clone()
    };
    let on_opus = StartedSessionDefaults {
        model: Some(opus()),
        ..in_plan.clone()
    };
    let at_high = StartedSessionDefaults {
        reasoning: Some(ReasoningLevel::High),
        ..on_opus.clone()
    };
    let last = at_high.clone();
    follower
        .read_until(move |event| {
            matches!(event, SessionEvent::StartedSessionDefaults(chosen) if *chosen == last)
        })
        .await;
    let heard: Vec<SessionEvent> = follower.leave().await.into_iter().map(|(_, e)| e).collect();

    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let kept = choice_of(sandbox, &lead).await;
    let rhos_default = SessionChange::StartedSessionModel { model: None };
    for change in [mode(None), rhos_default, level(None)] {
        configure(&client, &lead, change).await.unwrap();
    }
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let _client = sandbox.start_daemon("tool-call").await;
    let cleared = choice_of(sandbox, &lead).await;

    let invalid = Err(Some(ErrorCode::InvalidParams));
    assert_eq!(
        (answered, choices(&heard), kept, cleared),
        (
            vec![invalid, invalid, Ok(()), Ok(()), Ok(())],
            vec![own, in_plan, on_opus, at_high.clone()],
            vec![at_high],
            vec![StartedSessionDefaults::default()],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session a lead on Claude Code starts opens in the mode a person
// chose for those sessions, in the lead's checkout or a worktree of its
// own, though Claude Code cannot run it in the config's mode; with no mode
// chosen, that mode refuses it, naming the modes it takes.
// Owner: daemon sessions other sessions start (sessions/new.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chosen_mode_opens_what_the_configs_mode_would_refuse() {
    let stage = Stage::new();
    let sandbox = &stage.sandbox;
    sandbox.set_permission_mode("allow_edits");
    init_repo(&sandbox.workspace);
    let client = sandbox.start_daemon("tool-call").await;
    let mut opening = on_claude_code(sandbox, stage.environment.clone(), /*parent*/ None)
        .permission_mode(PermissionMode::Bypass);
    opening.params.agent = Some("lead".to_owned());
    let lead = client
        .request::<SessionNewQueried>(&opening)
        .await
        .expect("the lead opens in Bypass")
        .session;

    let mut opened = Vec::new();
    for chosen in [None, Some(PermissionMode::Bypass)] {
        let mode = SessionChange::StartedSessionPermissionMode { mode: chosen };
        configure(&client, &lead, mode).await.unwrap();
        for worktree in [false, true] {
            let mut worker = on_claude_code(sandbox, stage.environment.clone(), Some(lead.clone()));
            worker.params.agent = Some("pr-worker".to_owned());
            worker.params.worktree = worktree;
            let worker = client.request::<SessionNewQueried>(&worker).await;
            opened.push(
                worker
                    .map(|opened| opened.options.permission_mode.current)
                    .map_err(|error| error.error_code()),
            );
        }
    }

    let refused = Err(Some(ErrorCode::PermissionModeUnsupported));
    assert_eq!(
        opened,
        vec![
            refused,
            refused,
            Ok(PermissionMode::Bypass),
            Ok(PermissionMode::Bypass),
        ],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
