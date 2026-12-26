//! `rho triggers` in a session's shell, through the real binary: what it adds
//! is that session's agent's, with the rights the session's `trigger` tool
//! has, while a person's own is a person's.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        SessionAnswerQuestion, SessionNew, SessionPromptQueried, SessionSteerQueried, TriggersList,
        TriggersRun, TriggersSave,
    },
    Client, ContentBlock, GrantAccess, GrantWorkspaces, IdleWake, QuestionAnswer,
    SessionAnswerQuestionParams, SessionGrant, SessionId, SessionNewParams, SessionPromptParams,
    SessionPromptQuery, SessionSetup, SessionSteerParams, SessionSteerQuery, Trigger,
    TriggerTarget, TriggersListParams, TriggersRunParams, TriggersSaveParams,
};
use serde_json::{json, Value};

use super::{
    acp_sessions::next_input,
    sessions::{settled_job, Follower, Sandbox},
};

const RHO: &str = env!("CARGO_BIN_EXE_rho");

/// Opens a session that takes the daemon's turns, started by `parent` and
/// limited to `grant`.
pub(super) async fn open(
    sandbox: &Sandbox,
    client: &Client,
    parent: Option<&SessionId>,
    grant: Option<SessionGrant>,
) -> SessionId {
    let environment = sandbox.client_environment().into_iter();
    // As a client sends it that an agent's shell started.
    let named = ("RHO_SESSION_ID".to_owned(), "someone".to_owned());
    let environment = environment.chain([named]).collect();
    client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment,
            agent: None,
            setup: SessionSetup {
                idle_wake: IdleWake::Turn,
                ..SessionSetup::default()
            },
            parent: parent.cloned(),
            grant,
            worktree: false,
        })
        .await
        .unwrap()
        .session
}

/// The call that runs `command` and keeps what it prints and whether it
/// succeeded for [`said`].
fn shell(command: &str) -> Value {
    let command = format!(
        "if ( {command} ) > said.txt 2>&1; then echo yes > ok.txt; else echo no > ok.txt; fi"
    );
    json!({"id": "shell", "name": "bash", "arguments": {"command": command}})
}

/// Whether the command `session` ran last succeeded, and what it printed.
async fn said(sandbox: &Sandbox, client: &Client, session: &SessionId) -> (bool, String) {
    settled_job(sandbox, client, session).await;
    let read = |name| std::fs::read_to_string(sandbox.workspace.join(name)).unwrap();
    let said = (read("ok.txt") == "yes\n", read("said.txt"));
    std::fs::remove_file(sandbox.workspace.join("ok.txt")).unwrap();
    said
}

/// Runs `command` in the shell of `session`, which a person asks for.
async fn run(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    command: &str,
) -> (bool, String) {
    let call = shell(command);
    sandbox.prompt_tool_call(client, session, &call).await;
    said(sandbox, client, session).await
}

/// Each trigger's name, whether it is paused, and the session that added it.
async fn triggers(client: &Client) -> Vec<(String, bool, Option<SessionId>)> {
    let params = TriggersListParams::default();
    let list = client.request::<TriggersList>(&params).await.unwrap();
    list.triggers
        .into_iter()
        .map(|listed| {
            let trigger = listed.trigger;
            (trigger.name, trigger.paused, listed.added_by)
        })
        .collect()
}

// Covers: a trigger added from a session's shell counted as a person's, or
// as that of another session a client named, and its check then adding more
// as a person; a person's own, and its check, counted as an agent's; a
// session the daemon doesn't know taken for a person
// Owner: daemon triggers (who added one)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trigger_from_a_sessions_shell_is_its_agents() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = open(&sandbox, &client, /*parent*/ None, /*grant*/ None).await;
    let check = r#"printf 'check of %s.' "${RHO_SESSION_ID-nobody}""#;

    let add = format!("'{RHO}' triggers add agents 'Look.' --check \"$CHECK\"");
    let quoted = check.replace('\'', r"'\''");
    let by_agent = run(
        &sandbox,
        &client,
        &session,
        &format!("CHECK='{quoted}'; {add}"),
    )
    .await;
    let by_person = sandbox
        .rho("tool-call")
        .args(["triggers", "add", "persons", "Look.", "--check", check])
        .stdout(std::process::Stdio::piped())
        .output()
        .unwrap();
    let by_person = String::from_utf8(by_person.stdout).unwrap();
    let target = TriggerTarget::Workspace {
        path: sandbox.workspace.clone(),
    };
    let unknown = TriggersSaveParams::new(Trigger::new("strangers", "Look.", target))
        .asked_by(Some(SessionId::new("someone")));
    let refused = client.request::<TriggersSave>(&unknown).await;

    let of = |id: &str| format!("check of {id}.");
    assert!(by_agent.1.contains(&of(session.as_str())), "{by_agent:?}");
    assert!(by_person.contains(&of("nobody")), "{by_person}");
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(
        triggers(&client).await,
        [
            ("agents".to_owned(), false, Some(session)),
            ("persons".to_owned(), false, None),
        ]
    );
}

// Covers: `rho triggers` in a session's shell setting a daily limit, or a
// person's own dropping the one they gave or making an agent's trigger theirs
// Owner: daemon triggers (who sets a daily limit)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sessions_shell_sets_no_daily_limit() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = open(&sandbox, &client, /*parent*/ None, /*grant*/ None).await;
    let add = format!("'{RHO}' triggers add agents Look. --daily-limit 60");
    let by_agent = run(&sandbox, &client, &session, &add).await;
    let add = format!("'{RHO}' triggers add agents Look.");
    assert!(run(&sandbox, &client, &session, &add).await.0);
    let limit = format!("'{RHO}' triggers limit agents 60");
    let limited_by_agent = run(&sandbox, &client, &session, &limit).await;
    let as_person = |args: &[&str]| {
        let args = ["triggers"].iter().chain(args);
        let ran = sandbox.rho("tool-call").args(args).output().unwrap();
        ran.status.success()
    };
    let by_person = as_person(&["add", "persons", "Look.", "--daily-limit", "60"]);
    let limited_by_person = as_person(&["limit", "agents", "70"]);

    let params = TriggersListParams::default();
    let list = client.request::<TriggersList>(&params).await.unwrap();
    let limits: Vec<_> = list
        .triggers
        .into_iter()
        .map(|listed| {
            let set = listed.trigger;
            (set.name, set.daily_limit, listed.added_by)
        })
        .collect();
    assert_eq!(
        (
            [by_agent.0, limited_by_agent.0],
            [by_person, limited_by_person],
            limits
        ),
        (
            [false; 2],
            [true; 2],
            vec![
                ("agents".to_owned(), Some(70), Some(session)),
                ("persons".to_owned(), Some(60), None),
            ]
        ),
        "{by_agent:#?} {limited_by_agent:#?}"
    );
}

// Covers: a session kept to its folder and to a nesting depth going past
// either, or into another session, through a trigger from its shell, or its
// check losing those limits
// Owner: daemon triggers (an agent's rights)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trigger_from_a_sessions_shell_has_the_sessions_rights() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "max_session_depth = 3\n");
    let client = sandbox.start_daemon("tool-call").await;
    let limited = |depth| SessionGrant {
        depth,
        access: GrantAccess::Write,
        workspaces: GrantWorkspaces::Only(vec![sandbox.workspace.clone()]),
        origin: None,
        max_permission_mode: None,
    };
    let outside = sandbox.workspace.parent().unwrap().join("outside");
    std::fs::create_dir(&outside).unwrap();
    let target = TriggerTarget::Workspace {
        path: outside.clone(),
    };
    let persons = TriggersSaveParams::new(Trigger::new("persons", "Look.", target));
    client.request::<TriggersSave>(&persons).await.unwrap();
    let shallow = open(&sandbox, &client, /*parent*/ None, Some(limited(1))).await;
    let deepest = open(&sandbox, &client, /*parent*/ None, Some(limited(3))).await;

    let elsewhere = format!("cd '{}' && '{RHO}' triggers add x Look.", outside.display());
    let here = format!("'{RHO}' triggers add NAME Look.");
    let other = format!("{here} --session {shallow}");
    let own = format!(
        "{here} --session \"$RHO_SESSION_ID\" --check 'echo depth $RHO_SESSION_DEPTH in $RHO_SESSION_SCOPE'"
    );
    let pause = format!("'{RHO}' triggers pause persons");
    let resume = format!("'{RHO}' triggers resume persons");
    let mut done = Vec::new();
    for (session, command) in [
        (&shallow, elsewhere),
        (&shallow, here.replace("NAME", "shallow-here")),
        (&deepest, here.replace("NAME", "deepest-here")),
        (&deepest, other.replace("NAME", "other")),
        (&deepest, own.replace("NAME", "own")),
        (&shallow, pause),
        (&shallow, resume),
    ] {
        done.push(run(&sandbox, &client, session, &command).await);
    }

    let check = &done[4].1;
    let folder = sandbox.workspace.to_str().unwrap();
    assert!(check.contains("depth 3 in "), "{check}");
    assert!(check.contains(folder), "{check}");
    let allowed: Vec<_> = done.iter().map(|(allowed, _)| *allowed).collect();
    assert_eq!(
        (allowed, triggers(&client).await),
        (
            vec![false, true, false, false, true, false, false],
            vec![
                ("own".to_owned(), false, Some(deepest)),
                ("persons".to_owned(), false, None),
                ("shallow-here".to_owned(), false, Some(shallow)),
            ]
        ),
        "{done:#?}"
    );
}

// Covers: a session that a trigger's run began in having another add
// triggers for it, by a prompt, a steer, an answer or a command in its shell,
// until a person writes there
// Owner: daemon triggers (what a run brought)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_from_a_triggered_session_brings_its_rule_along() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let sender = open(&sandbox, &client, /*parent*/ None, /*grant*/ None).await;
    let receiver = open(&sandbox, &client, Some(&sender), /*grant*/ None).await;
    let target = TriggerTarget::Session {
        session: sender.clone(),
    };
    let wakes = TriggersSaveParams::new(Trigger::new("wakes", "Look.", target));
    client.request::<TriggersSave>(&wakes).await.unwrap();
    let wake = TriggersRunParams::new("wakes", /*text*/ None);
    client.request::<TriggersRun>(&wake).await.unwrap();
    let params = TriggersListParams::default();
    let taken = async || {
        let list = client.request::<TriggersList>(&params).await.unwrap();
        list.triggers[0].last_run.clone()
    };
    sandbox
        .poll_until("the session to take the run", taken)
        .await;
    settled_job(&sandbox, &client, &sender).await;

    let add = format!("'{RHO}' triggers add more Look.");
    let prompt = SessionPromptParams {
        author: rho_protocol::PromptAuthor::Person,
        session: receiver.clone(),
        content: vec![ContentBlock::Text {
            text: shell(&add).to_string(),
        }],
        timeout_ms: None,
        environment: sandbox.client_environment(),
        idempotency_key: None,
        // As session control sends it.
        grant: Some(SessionGrant {
            depth: 1,
            access: GrantAccess::Write,
            workspaces: GrantWorkspaces::Any,
            origin: None,
            max_permission_mode: None,
        }),
    };
    let sent = SessionPromptQuery::from(prompt).sent_by(sender.clone());
    client.request::<SessionPromptQueried>(&sent).await.unwrap();
    let prompted = said(&sandbox, &client, &receiver).await;
    let by_a_person = run(&sandbox, &client, &receiver, &add).await;

    let once_told = format!("touch began; while [ ! -e go ]; do sleep 0.02; done; {add}");
    let call = shell(&once_told);
    sandbox.prompt_tool_call(&client, &receiver, &call).await;
    let began = async || sandbox.workspace.join("began").exists().then_some(());
    sandbox.poll_until("the command to begin", began).await;
    let steer = SessionSteerParams {
        session: receiver.clone(),
        text: "Add it.".to_owned(),
    };
    let steer = SessionSteerQuery::new(steer, /*attachments*/ Vec::new()).sent_by(sender.clone());
    client.request::<SessionSteerQueried>(&steer).await.unwrap();
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    let steered = said(&sandbox, &client, &receiver).await;

    let call = shell(&format!("{add} && '{RHO}' triggers rm more"));
    sandbox.prompt_tool_call(&client, &receiver, &call).await;
    let again_by_a_person = said(&sandbox, &client, &receiver).await;
    // As `rho run --detach` in the sender's shell sends it.
    let named = ("RHO_SESSION_ID".to_owned(), sender.to_string());
    let environment = sandbox.client_environment().into_iter().chain([named]);
    sandbox
        .prompt_tool_call_with_environment(&client, &receiver, &shell(&add), environment.collect())
        .await;
    let from_its_shell = said(&sandbox, &client, &receiver).await;

    let ask = json!({"id": "ask", "name": "questionnaire", "arguments": {
        "questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}],
    }});
    let once_answered = shell(&format!(
        "while [ ! -e answered ]; do sleep 0.02; done; {add}"
    ));
    let (mut follower, _) = Follower::attach(&sandbox, &receiver, Vec::new(), None).await;
    sandbox
        .prompt_tool_call(&client, &receiver, &json!([ask, once_answered]))
        .await;
    let answer = SessionAnswerQuestionParams {
        session: receiver.clone(),
        request: next_input(&mut follower).await.id,
        answer: QuestionAnswer::Decline,
        by: sender,
    };
    client
        .request::<SessionAnswerQuestion>(&answer)
        .await
        .unwrap();
    std::fs::write(sandbox.workspace.join("answered"), "").unwrap();
    let answered = said(&sandbox, &client, &receiver).await;

    let done = [
        prompted,
        by_a_person,
        steered,
        again_by_a_person,
        from_its_shell,
        answered,
    ];
    let allowed = done.each_ref().map(|(allowed, _)| *allowed);
    assert_eq!(
        allowed,
        [false, true, false, true, false, false],
        "{done:#?}"
    );
}
