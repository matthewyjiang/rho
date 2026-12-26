//! The permission mode of the new sessions a trigger opens, through the real
//! binary: no more permissive than the session whose agent added it.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAttach, SessionCancel, TriggersList, TriggersRun, TriggersSave},
    Client, IdleWake, JobState, PermissionMode, SessionAttachParams, SessionAttachResponse,
    SessionCancelParams, SessionChange, SessionId, SessionSetup, Trigger, TriggerRun,
    TriggerTarget, TriggersListParams, TriggersRunParams, TriggersSaveParams,
};
use serde_json::{json, Value};

use super::{
    configure::configure,
    sessions::{settled_job, Sandbox},
    trigger_shell::open,
};

const FIXTURE: &str = "tool-call";

/// Adds or changes the trigger `name`, whose runs go to `target`, for
/// `session`'s agent or for a person.
async fn save_to(client: &Client, name: &str, target: TriggerTarget, session: Option<&SessionId>) {
    save_as(client, Trigger::new(name, "Look.", target), session).await;
}

/// Adds or changes `trigger`, for `session`'s agent or for a person.
async fn save_as(client: &Client, trigger: Trigger, session: Option<&SessionId>) {
    let params = TriggersSaveParams::new(trigger).asked_by(session.cloned());
    client.request::<TriggersSave>(&params).await.unwrap();
}

/// [`save_to`] new sessions.
async fn save(sandbox: &Sandbox, client: &Client, name: &str, session: Option<&SessionId>) {
    let target = TriggerTarget::Workspace {
        path: sandbox.workspace.clone(),
    };
    save_to(client, name, target, session).await;
}

/// The last run of the trigger `name`, as the list has it.
async fn last_run(client: &Client, name: &str) -> Option<TriggerRun> {
    let params = TriggersListParams::default();
    let list = client.request::<TriggersList>(&params).await.unwrap();
    let mut listed = list.triggers.into_iter();
    let listed = listed.find(|listed| listed.trigger.name == name);
    listed.unwrap().last_run
}

/// Runs the trigger `name`; the session that took the run, once its turn
/// ended.
async fn ran(sandbox: &Sandbox, client: &Client, name: &str) -> SessionId {
    let before = last_run(client, name).await.map(|run| run.session);
    let params = TriggersRunParams::new(name, /*text*/ None);
    client.request::<TriggersRun>(&params).await.unwrap();
    let took = async || {
        let run = last_run(client, name).await;
        run.map(|run| run.session)
            .filter(|now| Some(now) != before.as_ref())
    };
    let session = sandbox.poll_until("a session to take the run", took).await;
    settled_job(sandbox, client, &session).await;
    session
}

/// Attaches to `session` as a client that takes the daemon's turns.
async fn attach(sandbox: &Sandbox, client: &Client, session: SessionId) -> SessionAttachResponse {
    let params = SessionAttachParams {
        session,
        after: None,
        environment: sandbox.client_environment(),
        setup: SessionSetup {
            idle_wake: IdleWake::Turn,
            ..SessionSetup::default()
        },
    };
    client.request::<SessionAttach>(&params).await.unwrap()
}

async fn mode_of(sandbox: &Sandbox, client: &Client, session: SessionId) -> PermissionMode {
    let attached = attach(sandbox, client, session).await;
    attached.options.permission_mode.current
}

/// The mode of the new session that a run of the trigger `name` opens.
async fn run(sandbox: &Sandbox, client: &Client, name: &str) -> PermissionMode {
    let session = ran(sandbox, client, name).await;
    mode_of(sandbox, client, session).await
}

/// The last run of `name`, once its `session` waits for a person over `call`.
async fn waiting(
    sandbox: &Sandbox,
    client: &Client,
    name: &str,
    session: &SessionId,
    call: &Value,
) -> TriggerRun {
    sandbox.prompt_tool_call(client, session, call).await;
    let waits = async || {
        let run = last_run(client, name).await;
        run.filter(|run| run.state == JobState::WaitingForInput)
    };
    sandbox.poll_until("the session to wait", waits).await
}

/// What the list gives as the mode limit of the last run of `name`, while
/// its `session` waits for a person over `call`.
async fn limit_while(
    sandbox: &Sandbox,
    client: &Client,
    name: &str,
    session: &SessionId,
    call: &Value,
) -> Option<PermissionMode> {
    let run = waiting(sandbox, client, name, session, call).await;
    let params = SessionCancelParams {
        session: session.clone(),
    };
    client.request::<SessionCancel>(&params).await.unwrap();
    settled_job(sandbox, client, session).await;
    run.mode_limit
}

async fn put_in(client: &Client, session: &SessionId, mode: PermissionMode) {
    let change = SessionChange::PermissionMode { mode };
    configure(client, session, change).await.unwrap();
}

// Covers: an agent's trigger opening sessions more permissive than its own was
// as it added or replaced it, also one saved before Rho kept that mode, or
// once a session that could not be opened is tried again; a person's, or one a person edited, held to an agent's mode
// Owner: daemon triggers (the mode of new sessions)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_trigger_opens_no_more_permissive_session_than_its_own() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon(FIXTURE).await;
    let session = open(&sandbox, &client, /*parent*/ None, /*grant*/ None).await;
    // Saves it, so it is there after a restart.
    sandbox.prompt(&client, &session).await.unwrap();
    settled_job(&sandbox, &client, &session).await;

    put_in(&client, &session, PermissionMode::Supervised).await;
    for (name, by) in [
        ("agents", Some(&session)),
        ("edited", Some(&session)),
        ("edited", None),
        ("persons", None),
    ] {
        save(&sandbox, &client, name, by).await;
    }
    put_in(&client, &session, PermissionMode::Bypass).await;
    let mut modes = Vec::new();
    for name in ["agents", "edited", "persons"] {
        modes.push(run(&sandbox, &client, name).await);
    }

    put_in(&client, &session, PermissionMode::AllowEdits).await;
    save(&sandbox, &client, "agents", Some(&session)).await;
    let folder = sandbox.workspace.join("gone");
    std::fs::create_dir(&folder).unwrap();
    let there = TriggerTarget::Workspace {
        path: folder.clone(),
    };
    save_to(&client, "retried", there, Some(&session)).await;
    std::fs::remove_dir(&folder).unwrap();
    let params = TriggersRunParams::new("retried", /*text*/ None);
    let refused = client.request::<TriggersRun>(&params).await;
    assert!(refused.is_err(), "{refused:?}");
    put_in(&client, &session, PermissionMode::Plan).await;
    modes.push(run(&sandbox, &client, "agents").await);

    drop(client);
    let stop = sandbox.rho(FIXTURE).args(["daemon", "stop"]).status();
    assert!(stop.unwrap().success());
    let state = sandbox.isolated.rho_home().join("daemon/triggers.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    let agents = saved["triggers"][0].as_object_mut().unwrap();
    assert_eq!(agents.remove("max_mode"), Some("allow_edits".into()));
    std::fs::write(&state, saved.to_string()).unwrap();
    std::fs::create_dir(&folder).unwrap();
    let client = sandbox.start_daemon(FIXTURE).await;
    let opened = async || last_run(&client, "retried").await;
    let retried = sandbox.poll_until("the run to be tried again", opened);
    let retried = retried.await.session;
    settled_job(&sandbox, &client, &retried).await;
    modes.push(mode_of(&sandbox, &client, retried).await);
    modes.push(run(&sandbox, &client, "agents").await);

    assert_eq!(
        modes,
        [
            PermissionMode::Supervised,
            PermissionMode::Bypass,
            PermissionMode::Bypass,
            PermissionMode::AllowEdits,
            PermissionMode::AllowEdits,
            PermissionMode::Plan,
        ]
    );
}

// Covers: a trigger's sessions not opening as the agent or in the mode it
// names; an agent's one that way going past the mode a person chose for the
// sessions its session starts, or a person's own held to that; and a run
// opened as another agent once its own is gone
// Owner: daemon triggers (the mode of new sessions)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trigger_opens_its_sessions_as_it_says_within_what_a_person_chose() {
    let sandbox = Sandbox::new();
    let agents = sandbox.isolated.rho_home().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    // Not the id of a built-in one, which would take its place once gone.
    let critic = agents.join("critic.md");
    std::fs::write(&critic, "---\ndescription: Reviews.\n---\nReview.\n").unwrap();
    let client = sandbox.start_daemon(FIXTURE).await;
    let session = open(&sandbox, &client, /*parent*/ None, /*grant*/ None).await;
    put_in(&client, &session, PermissionMode::Supervised).await;
    let choice = SessionChange::StartedSessionPermissionMode {
        mode: Some(PermissionMode::Plan),
    };
    configure(&client, &session, choice).await.unwrap();

    let trigger = |name, mode, agent: Option<&str>| {
        let target = TriggerTarget::Workspace {
            path: sandbox.workspace.clone(),
        };
        let mut trigger = Trigger::new(name, "Look.", target);
        trigger.permission_mode = Some(mode);
        trigger.agent = agent.map(str::to_owned);
        trigger
    };
    let supervised = PermissionMode::Supervised;
    save_as(&client, trigger("agents", supervised, None), Some(&session)).await;
    save_as(&client, trigger("persons", supervised, None), None).await;
    let reviews = trigger("reviews", PermissionMode::Plan, Some("critic"));
    save_as(&client, reviews, None).await;
    let mut modes = Vec::new();
    for name in ["agents", "persons"] {
        modes.push(run(&sandbox, &client, name).await);
    }
    let reviewed = ran(&sandbox, &client, "reviews").await;
    let job = settled_job(&sandbox, &client, &reviewed).await;
    assert_eq!(job.agent.as_deref(), Some("critic"));
    modes.push(mode_of(&sandbox, &client, reviewed).await);
    assert_eq!(
        modes,
        [PermissionMode::Plan, supervised, PermissionMode::Plan]
    );

    std::fs::remove_file(&critic).unwrap();
    let params = TriggersRunParams::new("reviews", /*text*/ None);
    let refused = client.request::<TriggersRun>(&params).await;
    assert!(refused.is_err(), "{refused:?}");
}

// Covers: the list giving the trigger's limit as why a run waits for a person
// when it isn't: for a question, in a session a person raised, or in the
// session that added it; or not giving it for an approval or a plan. A run
// that goes on after a restart in a more permissive mode
// Owner: daemon triggers (the mode of new sessions)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_says_when_a_run_waits_for_its_triggers_mode() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon(FIXTURE).await;
    let session = open(&sandbox, &client, /*parent*/ None, /*grant*/ None).await;
    put_in(&client, &session, PermissionMode::Plan).await;
    save(&sandbox, &client, "in-plan", Some(&session)).await;
    put_in(&client, &session, PermissionMode::Supervised).await;
    save(&sandbox, &client, "new", Some(&session)).await;
    let own = TriggerTarget::Session {
        session: session.clone(),
    };
    save_to(&client, "own", own, Some(&session)).await;

    let command = json!({"id": "run", "name": "bash", "arguments": {"command": "touch made"}});
    let question = json!({"id": "ask", "name": "questionnaire", "arguments": {
        "questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}],
    }});
    let plan = json!({"id": "plan", "name": "exit_plan_mode", "arguments": {"plan": "Look."}});
    let limit = async |name, session: &SessionId, call: &Value| {
        limit_while(&sandbox, &client, name, session, call).await
    };
    let in_plan = ran(&sandbox, &client, "in-plan").await;
    let new = ran(&sandbox, &client, "new").await;
    ran(&sandbox, &client, "own").await;
    let of_plan = limit("in-plan", &in_plan, &plan).await;
    let of_command = limit("new", &new, &command).await;
    let of_question = limit("new", &new, &question).await;
    put_in(&client, &new, PermissionMode::AllowEdits).await;
    let raised = limit("new", &new, &command).await;
    let of_own = limit("own", &session, &command).await;

    waiting(&sandbox, &client, "in-plan", &in_plan, &plan).await;
    let restart = sandbox.rho(FIXTURE).args(["daemon", "restart"]).status();
    assert!(restart.unwrap().success());
    let client = sandbox.connect().await;
    attach(&sandbox, &client, in_plan.clone()).await;
    let continued = settled_job(&sandbox, &client, &in_plan).await;
    assert_eq!(continued.state, JobState::Completed);
    let after = limit_while(&sandbox, &client, "in-plan", &in_plan, &plan).await;

    assert_eq!(
        [of_plan, after, of_command, of_question, raised, of_own],
        [
            Some(PermissionMode::Plan),
            Some(PermissionMode::Plan),
            Some(PermissionMode::Supervised),
            None,
            None,
            None,
        ]
    );
}
