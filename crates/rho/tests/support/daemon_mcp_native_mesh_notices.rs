//! How a session on a linked machine tells the session here whose call
//! started or prompted its turn how that turn ended (`docs/mesh.md`),
//! through two real daemons in sandboxed homes linked over loopback, as in
//! [`super`]. `a`'s sessions take the daemon's turns, as a person's client
//! opens them, so each notice wakes them.
//!
//! A session on `a` that owes a turn on `b` a notice stays at work until
//! it hears it, as one does for a turn here, so each step reads what
//! happened from the daemons rather than from the calling turn's answer.
//! Each turn on `b` blocks until the test lets it end. Each test waits
//! until `b` owes `a` nothing and `a` keeps nothing it has yet to tell
//! before it counts what a session heard, so a notice told twice would
//! show.

use std::time::Duration;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, MeshLink, MeshList, MeshUnlink, SessionListDetailed},
    BridgeUrl, Client, ClientError, CodePairing, DaemonId, ErrorCode, JobListParams, JobState,
    MeshLinkParams, MeshListParams, MeshUnlinkParams, PairingCode, SessionId, SessionListParams,
};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{
    super::{
        attach_taking_turns, job_of, joins::turn_answer, native, restart, session_notifications,
        taking_turns,
    },
    cut, on_b, restore, Linked,
};
use crate::{
    mcp::{bash, Sandbox},
    sessions::settled_job,
};

/// A new session on `a` that takes the daemon's turns.
async fn session_on_a(linked: &Linked) -> SessionId {
    linked
        .a
        .new_session_with_setup(&linked.a_client, taking_turns())
        .await
}

/// Prompts `session`, on `a`, with one turn that makes the native
/// `sessions` call `arguments`.
async fn call_as(linked: &Linked, session: &SessionId, arguments: Value) {
    linked
        .a
        .prompt_tool_call(&linked.a_client, session, &native(arguments))
        .await;
}

/// A bash call that blocks until the file `go` exists in its workspace on
/// `b`, which [`release`] writes.
fn blocked(go: &str) -> Value {
    serde_json::from_str(&bash(&format!("while [ ! -e {go} ]; do sleep 0.02; done"))).unwrap()
}

/// A `tool-call` fixture prompt that answers its session's nth input with
/// the calls of `steps`' nth step.
fn script(steps: &[Vec<Value>]) -> String {
    json!({ "script": steps }).to_string()
}

/// Lets each turn on `b` [`blocked`] on `go` end.
fn release(linked: &Linked, go: &str) {
    std::fs::write(linked.b.workspace.join(go), "").unwrap();
}

/// `starter`'s new session on `b`, as `agent` if one is named, in `b`'s
/// workspace, its first turn prompted with `prompt`: as `b:<id>`, once
/// that turn is at work there.
async fn start_on_b(
    linked: &Linked,
    starter: &SessionId,
    agent: Option<&str>,
    prompt: String,
) -> SessionId {
    let before = sessions_on_b(linked).await;
    let mut arguments =
        json!({"action": "new", "machine": "b", "workspace": linked.b.workspace, "prompt": prompt});
    if let Some(agent) = agent {
        arguments["agent"] = json!(agent);
    }
    call_as(linked, starter, arguments).await;
    let session = linked
        .b
        .poll_until("the new session on b", async || {
            let after = sessions_on_b(linked).await;
            after.into_iter().find(|session| !before.contains(session))
        })
        .await;
    let session = SessionId::new(format!("b:{session}"));
    let at_work = [JobState::Running, JobState::WaitingForInput];
    on_b_in(linked, &session, &at_work).await;
    session
}

/// The sessions whose jobs `b` lists.
async fn sessions_on_b(linked: &Linked) -> Vec<SessionId> {
    let jobs = linked
        .b_client
        .request::<JobList>(&JobListParams {})
        .await
        .unwrap()
        .jobs;
    jobs.into_iter().filter_map(|job| job.session).collect()
}

/// Waits until `b`'s session `qualified` names is in one of `states`.
async fn on_b_in(linked: &Linked, qualified: &SessionId, states: &[JobState]) {
    let session = on_b(qualified);
    let wanted = format!("the session on b in one of {states:?}");
    linked
        .b
        .poll_until(&wanted, async || {
            states
                .contains(&job_of(&linked.b_client, &session).await.state)
                .then_some(())
        })
        .await;
}

/// Waits until `b`'s session `qualified` names runs a turn.
async fn running_on_b(linked: &Linked, qualified: &SessionId) {
    on_b_in(linked, qualified, &[JobState::Running]).await;
}

/// Waits until the turn `lead`'s call prompted on `b`'s session `qualified`
/// began, saving its prompt, and runs on: `lead`'s turn ended, as it does
/// once `b` answers the prompt, which `b` does once that turn began. `b`'s
/// job reads `running` from the moment the prompt starts the turn, before
/// it saved anything, which a restart then would leave nothing to continue.
async fn began_on_b(linked: &Linked, lead: &SessionId, qualified: &SessionId) {
    let worker = on_b(qualified);
    linked
        .a
        .poll_until("the lead's turn to end while b's turn runs", async || {
            let lead_ended = job_of(&linked.a_client, lead).await.state == JobState::Completed;
            let worker_runs = job_of(&linked.b_client, &worker).await.state == JobState::Running;
            (lead_ended && worker_runs).then_some(())
        })
        .await;
}

/// The JSON file `name` in `sandbox`'s daemon state directory, or `null`.
fn state_file(sandbox: &Sandbox, name: &str) -> Value {
    std::fs::read(sandbox.isolated.rho_home().join("daemon").join(name))
        .map_or(Value::Null, |bytes| serde_json::from_slice(&bytes).unwrap())
}

/// How many notices `b` owes `a`.
fn owed(linked: &Linked) -> usize {
    let outbox = state_file(&linked.b, "mesh-outbox.json");
    if outbox.is_null() {
        return 0;
    }
    let machines = outbox.as_object().expect("the outbox keeps machines");
    machines.get(linked.a_id.id.as_str()).map_or(0, |owed| {
        owed["pending"].as_array().expect("the notices owed").len()
    })
}

/// Waits until `b` owes `a` no notice and `a` keeps none it has yet to
/// tell.
async fn drained(linked: &Linked) {
    linked
        .a
        .poll_until("every notice told", async || {
            let received = state_file(&linked.a, "mesh-received.json");
            let kept = match received.is_null() {
                true => 0,
                false => received["kept"].as_array().expect("the notices kept").len(),
            };
            (owed(linked) == 0 && kept == 0).then_some(())
        })
        .await;
}

/// Each session a session notification in `notices` tells of, with what
/// it says of that session's state, cut to the state's name for a
/// question, whose wording names the request.
fn told(notices: &[String]) -> Vec<(String, String)> {
    notices
        .iter()
        .flat_map(|text| text.lines())
        .filter_map(|line| {
            let (session, state) = line.strip_prefix("session ")?.split_once(": ")?;
            // Past the session's id, its name.
            let session = session.split_once(' ').map_or(session, |(id, _)| id);
            let state = state
                .split_once(", for an answer")
                .map_or(state, |(state, _)| state);
            Some((session.to_owned(), state.to_owned()))
        })
        .collect()
}

/// `session`'s notifications on `a`, once it took `count`, nothing more is
/// owed or kept, and its turns settled.
async fn heard(linked: &Linked, session: &SessionId, count: usize) -> Vec<(String, String)> {
    linked
        .a
        .poll_until("the session on a to hear its notices", async || {
            (session_notifications(&linked.a, session).len() >= count).then_some(())
        })
        .await;
    drained(linked).await;
    settled_job(&linked.a, &linked.a_client, session).await;
    told(&session_notifications(&linked.a, session))
}

/// Both daemons' logs, for a failed assertion.
fn logs(linked: &Linked) -> String {
    format!(
        "a's log:\n{}\nb's log:\n{}",
        linked.a.isolated.daemon_log(),
        linked.b.isolated.daemon_log()
    )
}

/// Writes a user agent `reporter` on `b` that reports to its starter.
fn write_reporter(linked: &Linked) {
    let agents = linked.b.isolated.home.join(".agents/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("reporter.md"),
        "---\ndescription: reporter\nstarter_hears: reports\n---\nWork on your own.\n",
    )
    .unwrap();
}

// Covers: a session `a`'s lead started on `b` as an agent that reports to
// its starter reports `done`, which the lead hears once, naming it as
// `b:<id>`. A plain session the lead started there tells the lead its
// first turn's end; another session of `a`'s prompts it, and only that
// session hears how the turn it caused ended. A follow-up read by that
// turn must not leave the sender waiting for a second notice.
// Owner: daemon notices across linked machines (outbox and receipts),
// through the native tool and two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_starter_and_a_prompter_on_another_machine_each_hear_their_turns_end_once() {
    let linked = Linked::start(rho_protocol::LinkGrant::default()).await;
    write_reporter(&linked);
    let (lead, other) = (session_on_a(&linked).await, session_on_a(&linked).await);

    let report =
        json!({"id": "report", "name": "report_to_starter", "arguments": {"kind": "done"}});
    let reporter = start_on_b(
        &linked,
        &lead,
        Some("reporter"),
        script(&[vec![blocked("reported"), report]]),
    )
    .await;
    release(&linked, "reported");
    heard(&linked, &lead, 1).await;
    let worker = start_on_b(
        &linked,
        &lead,
        None,
        script(&[vec![blocked("first")], vec![blocked("second")]]),
    )
    .await;
    let started = turn_answer(&linked.a, &linked.a_client, &linked.host, &lead).await;
    release(&linked, "first");
    heard(&linked, &lead, 2).await;
    call_as(
        &linked,
        &other,
        json!({"action": "prompt", "session": worker, "prompt": "go on"}),
    )
    .await;
    running_on_b(&linked, &worker).await;
    let prompted = turn_answer(&linked.a, &linked.a_client, &linked.host, &other).await;
    let follow_up = "use tabs";
    call_as(
        &linked,
        &other,
        json!({"action": "prompt", "session": worker, "prompt": follow_up}),
    )
    .await;
    settled_job(&linked.a, &linked.a_client, &other).await;
    release(&linked, "second");
    let other_heard = heard(&linked, &other, 1).await;
    assert_eq!(
        super::super::joins::times(&linked.b, &on_b(&worker), follow_up),
        1
    );
    let now = json!({"session": other, "timeout_secs": 0});
    let waited = crate::mcp::call(&linked.host, "wait", now).await.unwrap();
    assert_eq!(waited["done"], json!(true), "{waited}");
    let lead_heard = told(&session_notifications(&linked.a, &lead));
    assert!(
        started.lines().nth(1).is_some(),
        "missing notice: {started}"
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&prompted).unwrap()["turn"],
        json!("queued")
    );

    let at = |session: &SessionId, state: &str| (session.to_string(), state.to_owned());
    assert_eq!(
        (lead_heard, other_heard),
        (
            vec![
                at(&reporter, "completed, reporting done"),
                at(&worker, "completed")
            ],
            vec![at(&worker, "completed")],
        ),
        "{}",
        logs(&linked)
    );
}

/// The input request the question `session`'s first notification tells of
/// names.
fn asked_request(linked: &Linked, session: &SessionId) -> u64 {
    let notices = session_notifications(&linked.a, session);
    let (_, request) = notices[0]
        .split_once("(input request ")
        .expect("a question's notice");
    let digits: String = request.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().expect("its request's number")
}

// Covers: a session on `b` asks a question; the session on `a` that
// started it hears so, answers it with `sessions answer b:<id>`, and the
// session on `b` goes on, its turn's end heard once more.
// Owner: daemon notices across linked machines (questions), through the
// native tool and two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_on_another_machine_reaches_its_starter_which_answers_it() {
    let linked = Linked::start(rho_protocol::LinkGrant::default()).await;
    let lead = session_on_a(&linked).await;
    let question = json!({
        "id": "ask",
        "name": "questionnaire",
        "arguments": {
            "questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}],
        },
    });
    let worker = start_on_b(
        &linked,
        &lead,
        None,
        script(&[vec![question, blocked("go")]]),
    )
    .await;
    let asked = heard(&linked, &lead, 1).await;
    call_as(
        &linked,
        &lead,
        json!({"action": "answer", "session": worker, "request": asked_request(&linked, &lead), "answers": {"color": ["Blue"]}}),
    )
    .await;
    running_on_b(&linked, &worker).await;
    release(&linked, "go");
    let ended = heard(&linked, &lead, 2).await;

    let worker_id = worker.to_string();
    assert_eq!(
        (asked, ended),
        (
            vec![(worker_id.clone(), "waiting_for_input".to_owned())],
            vec![
                (worker_id.clone(), "waiting_for_input".to_owned()),
                (worker_id, "completed".to_owned()),
            ],
        ),
        "{}",
        logs(&linked)
    );
}

// Covers: the link drops while a session on `b` runs, and its turn ends
// while the two are apart, so `b` keeps the notice. `a`'s daemon restarts
// meanwhile, which unloads the session that started it. Once the link is
// back and that session loads again, it hears the end once.
// Owner: daemon notices across linked machines (outbox across a dropped
// link and a restart), through the native tool and two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_ends_while_the_link_is_down_is_told_once_after_a_restart() {
    let mut linked = Linked::start(rho_protocol::LinkGrant::default()).await;
    let lead = session_on_a(&linked).await;
    let worker = start_on_b(&linked, &lead, None, script(&[vec![blocked("go")]])).await;

    cut(&mut linked).await;
    release(&linked, "go");
    // The job records the end before `b` hands its notice over.
    let owed_while_apart = linked
        .b
        .poll_until("b to keep the notice while apart", async || {
            Some(owed(&linked)).filter(|owed| *owed > 0)
        })
        .await;
    linked.a_client = restart(&linked.a).await;
    restore(&mut linked).await;
    attach_taking_turns(&linked.a, &linked.a_client, &lead).await;
    let notices = heard(&linked, &lead, 1).await;

    assert_eq!(
        (owed_while_apart, notices),
        (1, vec![(worker.to_string(), "completed".to_owned())]),
        "{}",
        logs(&linked)
    );
}

// Covers: `b`'s daemon restarts while the turn `a`'s session started
// there runs, which ends that turn interrupted, as a restart ends any turn
// no client continues; the session on `a` hears so once the link is back.
// Owner: daemon notices across linked machines (a restart there), through
// the native tool and two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_of_the_other_machine_tells_the_starter_its_turn_was_interrupted() {
    let mut linked = Linked::start(rho_protocol::LinkGrant::default()).await;
    let lead = session_on_a(&linked).await;
    let worker = start_on_b(&linked, &lead, None, script(&[vec![blocked("go")]])).await;
    began_on_b(&linked, &lead, &worker).await;

    linked.b_client = restart(&linked.b).await;
    let notices = heard(&linked, &lead, 1).await;

    assert_eq!(
        (
            notices,
            job_of(&linked.b_client, &on_b(&worker)).await.state
        ),
        (
            vec![(
                worker.to_string(),
                "interrupted, as the daemon stopped".to_owned()
            )],
            JobState::Interrupted
        ),
        "{}",
        logs(&linked)
    );
}

// Covers: a session on `a` prompts a session of `b`'s whose client takes
// the daemon's turns, and `b`'s daemon restarts in place mid-turn: the
// turn continues once that client attaches again, and the session on `a`
// hears once how the continued turn ended, never that it was interrupted.
// Owner: daemon notices across linked machines (a restart in place there),
// through the native tool and two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_continued_after_the_other_machines_restart_tells_its_real_end_once() {
    let mut linked = Linked::start(rho_protocol::LinkGrant::default()).await;
    let lead = session_on_a(&linked).await;
    let worker = linked
        .b
        .new_session_with_setup(&linked.b_client, taking_turns())
        .await;
    let qualified = SessionId::new(format!("b:{worker}"));
    // Its continuing turn, the session's second input, answers at once.
    let prompt = script(&[vec![blocked("go")]]);
    call_as(
        &linked,
        &lead,
        json!({"action": "prompt", "session": qualified, "prompt": prompt}),
    )
    .await;
    began_on_b(&linked, &lead, &qualified).await;

    linked.b_client = restart(&linked.b).await;
    attach_taking_turns(&linked.b, &linked.b_client, &worker).await;
    let notices = heard(&linked, &lead, 1).await;

    assert_eq!(
        (
            notices,
            settled_job(&linked.b, &linked.b_client, &worker)
                .await
                .state
        ),
        (
            vec![(qualified.to_string(), "completed".to_owned())],
            JobState::Completed
        ),
        "{}",
        logs(&linked)
    );
}

// Covers: `b` unlinks `a` while a session `a`'s lead started there runs:
// the lead hears once that nothing more will be heard of it, and `a`'s
// session list shows that session detached.
// Owner: daemon notices across linked machines (revoke), through the
// native tool and two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unlinking_tells_the_starter_once_and_detaches_its_remote_child() {
    let linked = Linked::start(rho_protocol::LinkGrant::default()).await;
    let lead = session_on_a(&linked).await;
    let worker = start_on_b(&linked, &lead, None, script(&[vec![blocked("go")]])).await;

    linked
        .b_client
        .request::<MeshUnlink>(&MeshUnlinkParams::new("a"))
        .await
        .unwrap();
    let notices = heard(&linked, &lead, 1).await;
    let remote = linked
        .a_client
        .request::<SessionListDetailed>(&SessionListParams {
            cwd: None,
            cursor: None,
            limit: None,
        })
        .await
        .unwrap()
        .remote;

    assert_eq!(
        (
            notices,
            remote
                .iter()
                .map(|row| (row.address.session.clone(), row.detached_since.is_some()))
                .collect::<Vec<_>>(),
        ),
        (
            vec![(
                worker.to_string(),
                "detached, as b unlinked this machine: nothing more is heard of it here".to_owned()
            )],
            vec![(on_b(&worker), true)],
        ),
        "{}",
        logs(&linked)
    );
}

/// What a stand-in for an older rho's bridge answers each request with.
#[derive(Clone, Copy, Debug, PartialEq)]
enum OldBridge {
    /// A rho from before linking: there is no `/link`.
    BeforeLinks,
    /// A rho that links but names no feature, as before linked machines
    /// told each other how their sessions' turns end.
    LinksWithoutFeatures,
}

/// Serves `answer` to each request on a loopback port, as an older rho's
/// bridge of the daemon `id` would: where it listens.
async fn serve_old_bridge(answer: OldBridge, id: &DaemonId) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let response = match answer {
        OldBridge::BeforeLinks => {
            "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_owned()
        }
        OldBridge::LinksWithoutFeatures => {
            let body = json!({
                "machine": {"id": id, "name": "old"},
                "token": format!("rho_daemon_{}", "0".repeat(64)),
                "grant": {},
            })
            .to_string();
            format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
        }
    };
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let response = response.clone();
            tokio::spawn(async move {
                read_request(&mut stream).await;
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    address
}

/// Reads one HTTP request from `stream`: its head, then as much body as it
/// says it has.
async fn read_request(stream: &mut tokio::net::TcpStream) {
    let mut read = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(count) => read.extend_from_slice(&buffer[..count]),
        }
        let text = String::from_utf8_lossy(&read);
        let Some(head_end) = text.find("\r\n\r\n") else {
            continue;
        };
        let length = text[..head_end]
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);
        if read.len() >= head_end + 4 + length {
            return;
        }
    }
}

// Covers: a link string of a machine whose rho can't tell this one how
// its sessions' turns end, one from before linking or one that links but
// names no feature, is refused as needing an update there, and links
// nothing.
// Owner: mesh linking (the features each side links with), through a real
// daemon redeeming a link string at a stand-in for the older bridge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_machine_whose_rho_cannot_tell_its_turns_is_refused_as_needing_an_update() {
    let sandbox = Sandbox::new();
    let client: Client = sandbox.start_daemon("tool-call").await;
    let id = DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap();
    let mut refused = Vec::new();
    for answer in [OldBridge::BeforeLinks, OldBridge::LinksWithoutFeatures] {
        let address = serve_old_bridge(answer, &id).await;
        let pairing = CodePairing::new(
            format!("ws://{address}/ws").parse::<BridgeUrl>().unwrap(),
            format!("rho_code_{}", "0".repeat(32))
                .parse::<PairingCode>()
                .unwrap(),
            "old",
        )
        .for_link(id.clone());
        let linked = tokio::time::timeout(
            Duration::from_secs(30),
            client.request::<MeshLink>(&MeshLinkParams::new(pairing.to_string())),
        )
        .await
        .expect("the link answers");
        refused.push(match linked {
            Err(ClientError::Rpc { error, .. }) => (answer, error.error_code()),
            other => panic!("{answer:?}: a refusal, not {other:?}"),
        });
    }
    let machines = client
        .request::<MeshList>(&MeshListParams::default())
        .await
        .unwrap()
        .machines;

    assert_eq!(
        (refused, machines.len()),
        (
            vec![
                (OldBridge::BeforeLinks, Some(ErrorCode::MachineNeedsUpdate)),
                (
                    OldBridge::LinksWithoutFeatures,
                    Some(ErrorCode::MachineNeedsUpdate)
                ),
            ],
            0
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
