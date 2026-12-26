//! An outside agent with no session, an MCP client of `a`'s `rho mcp serve
//! --http` holding a token that reaches `b` (`rho mcp token rotate
//! --machine`), drives sessions on the linked machine `b` (`docs/mesh.md`):
//! `b` takes `a` itself, via the token, as each session's starter, held to
//! the grant it gives `a` and the folders the token reaches there; the
//! server watches them as it does its own machine's, and tells a webhook
//! when it no longer can.

use std::collections::BTreeSet;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, MeshGrantSet, MeshList, MeshUnlink, SessionListDetailed, SessionObserve},
    JobListParams, JobState, LinkGrant, MachineStarter, MeshGrantSetParams, MeshListParams,
    MeshUnlinkParams, SessionId, SessionListDetailedResponse, SessionListParams,
    SessionObserveParams, TurnId,
};
use rmcp::{
    model::{
        CallToolRequest, CallToolRequestParams, ClientRequest, RequestMetaObject, ServerResult,
    },
    service::PeerRequestOptions,
};
use serde_json::{json, Map, Value};

use super::{
    super::{
        job_of,
        joins::{blocked, blocks, times},
        native, started,
    },
    cut, on_b, outcome, restore,
    switch::followed,
    Caller, Linked,
};
use crate::mcp::{
    bash, call, http_client, rotate, stdio_server,
    webhooks::{add_webhook, receiver},
    McpClient, Sandbox, BLOCKED, DEADLINE,
};
use crate::mesh::online;

/// The token `a`'s outside agent holds.
pub(super) const TOKEN: &str = "grok";

/// The first page of the sessions `client`'s daemon lists, every
/// workspace's.
async fn listed(client: &rho_protocol::Client) -> SessionListDetailedResponse {
    client
        .request::<SessionListDetailed>(&SessionListParams {
            cwd: None,
            cursor: None,
            limit: None,
        })
        .await
        .unwrap()
}

// Covers: an outside agent on `a`, with no session, starts a session on `b`
// by its machine's name; `b` records `a`, via the agent's token, as its
// starter, with no parent there, and lists it so; the agent waits on it,
// answers its question as the machine that started it, prompts and cancels
// it; the session may not reach back to `a`; and `a`'s session list keeps
// it under the token, not under a session.
// Owner: session-control router (machine starter), through the native tool
// and two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outside_agent_drives_a_session_on_a_linked_machine() {
    let linked = Linked::start_with(
        LinkGrant::default(),
        Caller::Token(TOKEN),
        /*b_config*/ "",
    )
    .await;
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let question = json!({
        "id": "ask",
        "name": "questionnaire",
        "arguments": {
            "questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}],
        },
    })
    .to_string();

    let (viewer, mut notifications) = linked.a.connect_following().await;
    viewer
        .request::<rho_protocol::methods::JobListQueried>(&rho_protocol::JobListQuery::following(
            rho_protocol::FinishedJobs::Include,
        ))
        .await
        .unwrap();
    let worker = started(
        &linked
            .ask(json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": question}))
            .await,
    );
    // Before a wait or a list of b can refresh a's record.
    tokio::time::timeout(DEADLINE, async {
        while let Some(change) = notifications.recv().await {
            if matches!(
                change,
                rho_protocol::DaemonNotification::RemoteSessionsChanged(_)
            ) && listed(&viewer).await.remote_by_holder.iter().any(|row| {
                row.address.session == on_b(&worker)
                    && row.holder == TOKEN
                    && row.job.as_ref().is_some_and(|job| {
                        job.state == JobState::WaitingForInput
                            && job
                                .live
                                .as_ref()
                                .is_some_and(|live| !live.inputs.is_empty())
                    })
            }) {
                return;
            }
        }
        panic!("the viewer disconnected before hearing the question");
    })
    .await
    .expect("the starter's machine hears the question without asking b");
    let asked = linked.done(&worker).await;
    let request = asked["inputs"][0]["id"].clone();
    let answered = linked
        .ask(json!({"action": "answer", "session": worker, "request": request, "answers": {"color": ["Blue"]}}))
        .await;
    let replied = linked.done(&worker).await;
    let job = job_of(&linked.b_client, &on_b(&worker)).await;
    let on_b_listed = listed(&linked.b_client)
        .await
        .sessions
        .into_iter()
        .find(|row| row.summary.session == on_b(&worker))
        .map(|row| (row.parent, row.parent_address, row.started_by_machine));
    let on_a = listed(&linked.a_client).await;
    let every = linked
        .ask(json!({"action": "list", "machine": "*"}))
        .await
        .unwrap();

    let reach_back = native(json!({
        "action": "new",
        "machine": "a",
        "workspace": linked.a.workspace.canonicalize().unwrap(),
        "prompt": "hello",
    }));
    linked
        .ask(json!({"action": "prompt", "session": worker, "prompt": reach_back.to_string()}))
        .await
        .unwrap();
    let refused = outcome(&linked.done(&worker).await);
    let prompted = linked
        .ask(json!({"action": "prompt", "session": worker, "prompt": bash(BLOCKED)}))
        .await;
    let cancelled = linked
        .ask(json!({"action": "cancel", "session": worker}))
        .await;
    let ended = linked.done(&worker).await;

    let starter = MachineStarter::new(linked.a_id.id.clone(), Some(TOKEN.to_owned()));
    assert_eq!(
        (
            asked["inputs"][0]["ask"]["kind"].clone(),
            answered.map(|answered| answered["session"].clone()),
            outcome(&replied)["answers"].clone(),
            (job.parent, job.parent_address, job.started_by_machine),
            on_b_listed,
            on_a.remote.len(),
            (
                every["sessions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|entry| entry["session"].clone())
                    .collect::<Vec<_>>()
                    .contains(&json!(worker)),
                every.get("unreachable").cloned()
            ),
            on_a.remote_by_holder
                .iter()
                .map(|row| (
                    row.address.session.clone(),
                    row.machine.clone(),
                    row.holder.clone()
                ))
                .collect::<Vec<_>>(),
        ),
        (
            json!("question"),
            Ok(json!(worker)),
            json!([{"id": "color", "answer": "Blue"}]),
            (None, None, Some(starter.clone())),
            Some((None, None, Some(starter))),
            0,
            (true, None),
            vec![(on_b(&worker), "b".to_owned(), TOKEN.to_owned())],
        ),
        "a's log:\n{}\nb's log:\n{}",
        linked.a.isolated.daemon_log(),
        linked.b.isolated.daemon_log()
    );
    assert_eq!(
        (
            refused,
            prompted.map(|prompted| prompted["session"].clone()),
            cancelled.map(|cancelled| cancelled["session"].clone()),
            ended["state"].clone(),
        ),
        (
            json!("this session's work was started from a, so it uses sessions on this machine only, never on a"),
            Ok(json!(worker)),
            Ok(json!(worker)),
            json!("cancelled"),
        )
    );
}

// Covers: `b` refuses the outside agent's start where its grant to `a`
// does: in a folder outside the folders it lets `a` work in, and anywhere
// once it lets `a` only list and read sessions; neither leaves a session
// on `b` or a remote child on `a`.
// Owner: the linked machine's grant (`daemon_host::mesh::linked`), through
// two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_linked_machines_grant_holds_an_outside_agents_start() {
    let allowed = tempfile::tempdir().unwrap();
    let grant = LinkGrant::default().in_folders(vec![allowed.path().to_path_buf()]);
    let linked = Linked::start_with(grant.clone(), Caller::Token(TOKEN), /*b_config*/ "").await;
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let start =
        || json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": "hello"});

    let outside_folders = linked.ask(start()).await;
    linked
        .b_client
        .request::<MeshGrantSet>(&MeshGrantSetParams::new("a", grant.without_sessions()))
        .await
        .unwrap();
    let sessions_off = linked.ask(start()).await;
    let on_b: Vec<SessionId> = linked
        .b_client
        .request::<JobList>(&JobListParams {})
        .await
        .unwrap()
        .jobs
        .into_iter()
        .filter_map(|job| job.session)
        .collect();
    let on_a = listed(&linked.a_client).await;

    let refusal = |asked: Result<Value, String>| match asked {
        Err(text) => text,
        Ok(value) => panic!("a refusal, not {value}"),
    };
    assert_eq!(
        (
            refusal(outside_folders),
            refusal(sessions_off),
            on_b,
            on_a.remote_by_holder.len(),
        ),
        (
            format!(
                "rho daemon rejected rho/session/new: a may not call rho/session/new here: {} is outside the folders this machine lets it work in (code -32049)",
                workspace.display()
            ),
            "rho daemon rejected rho/session/new: a may not call rho/session/new here: this machine lets it list and read sessions, not start or drive them (code -32049)".to_owned(),
            Vec::new(),
            0,
        ),
        "b's log:\n{}",
        linked.b.isolated.daemon_log()
    );
}

// Covers: the sessions an outside agent on `a` starts on `b` wait for
// `b`'s agent budget: at 1, a second start while the first's turn runs is
// queued first in line, and runs to its end once the first frees its slot.
// Owner: the linked machine's admission of a machine-started session
// (`daemon_host::sessions::new`), through two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outside_agents_sessions_wait_for_the_linked_machines_budget() {
    let linked = Linked::start_with(
        LinkGrant::default(),
        Caller::Token(TOKEN),
        "agent_concurrency = 1\n",
    )
    .await;
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let start =
        json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": bash(BLOCKED)});

    let first = started(&linked.ask(start.clone()).await);
    linked
        .b
        .poll_until("the first session's turn to run", async || {
            (job_of(&linked.b_client, &on_b(&first)).await.state == JobState::Running).then_some(())
        })
        .await;
    let second = started(&linked.ask(start).await);
    let waited = linked
        .ask(json!({"action": "wait", "session": second, "timeout_secs": 0}))
        .await
        .expect("the wait answers");
    std::fs::write(workspace.join("go"), "").unwrap();
    let ended = linked.done(&second).await;

    assert_eq!(
        (&waited["state"], &waited["queue"], &ended["state"]),
        (
            &json!("queued"),
            &json!({"budget": "agent_concurrency", "limit": 1, "position": 1}),
            &json!("completed"),
        ),
        "b's log:\n{}",
        linked.b.isolated.daemon_log()
    );
}

// Covers: a daemon asked to stop answers a `wait` on a linked machine's
// session, which goes on there, with where the session is, instead of
// staying up for as long as the call may wait.
// Owner: session control's wait over a link, through two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_on_a_linked_machine_does_not_hold_up_a_stop() {
    let linked = Linked::start_with(
        LinkGrant::default(),
        Caller::Token(TOKEN),
        /*b_config*/ "",
    )
    .await;
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let running = started(
        &linked
            .ask(json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": bash(BLOCKED)}))
            .await,
    );

    let (waited, ()) = tokio::join!(
        linked.ask(json!({"action": "wait", "session": running, "timeout_secs": 50})),
        async {
            linked
                .b
                .poll_until("the wait to follow the session", async || {
                    followed(&linked.b_client, &on_b(&running))
                        .await
                        .then_some(())
                })
                .await;
            let stopped = tokio::process::Command::from(linked.a.rho("tool-call"))
                .args(["daemon", "stop"])
                .status()
                .await
                .unwrap();
            // It fails once the daemon outlives it by 5 s, the call waits 50.
            assert!(stopped.success(), "rho daemon stop");
        }
    );

    let waited = waited.expect("the wait answers");
    assert_eq!(
        (&waited["state"], &waited["done"]),
        (&json!("running"), &json!(false)),
        "a's log:\n{}",
        linked.a.isolated.daemon_log()
    );
}

// Covers: a daemon asked to stop does not wait for a linked machine that went
// quiet, as a suspended laptop, to answer a call that only reads: the call
// says the daemon stops, not that the machine did not answer. So does a
// prompt whose session it was still looking up. Neither that prompt nor a
// `new` whose session cap it was still checking reaches the machine once it
// is back, so trying again sends each once.
// Owner: session control's reads over a link, through two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_of_a_silent_machine_does_not_hold_up_a_stop() {
    let linked = Linked::start_with(
        LinkGrant::default(),
        Caller::Token(TOKEN),
        /*b_config*/ "",
    )
    .await;
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let running = started(
        &linked
            .ask(json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": bash(BLOCKED)}))
            .await,
    );
    let ended = started(
        &linked
            .ask(
                json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": "hello"}),
            )
            .await,
    );
    linked.done(&ended).await;
    let turn = last_turn(&linked.b, &on_b(&ended)).await;
    let sessions = job_sessions(&linked.b_client).await;
    let bridge = libc::pid_t::try_from(linked.bridge.id().unwrap()).unwrap();
    // SAFETY: signals this test's own child, which is not reaped yet.
    assert_eq!(unsafe { libc::kill(bridge, libc::SIGSTOP) }, 0);

    let (waited, read, listed, prompted, opened, ()) = tokio::join!(
        linked.ask(json!({"action": "wait", "session": running, "timeout_secs": 50})),
        linked.ask(json!({"action": "read", "session": running})),
        linked.ask(json!({"action": "list", "machine": "b"})),
        linked.ask(json!({"action": "prompt", "session": ended, "prompt": "again"})),
        linked.ask(
            json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": "hello"})
        ),
        async {
            linked
                .a
                .poll_until("the daemon to take the calls", async || {
                    let log = linked.a.isolated.daemon_log();
                    // The two sessions above were `new`s too.
                    [
                        ("wait", 1),
                        ("read", 1),
                        ("list", 1),
                        ("prompt", 1),
                        ("new", 3),
                    ]
                    .into_iter()
                    .all(|(action, calls)| {
                        let taken = log.lines().filter(|line| {
                            line.contains("session control for a front end")
                                && line.contains(&format!("action=\"{action}\""))
                        });
                        taken.count() >= calls
                    })
                    .then_some(())
                })
                .await;
            let stopped = tokio::process::Command::from(linked.a.rho("tool-call"))
                .args(["daemon", "stop"])
                .status()
                .await
                .unwrap();
            assert!(stopped.success(), "rho daemon stop");
        }
    );

    let stopping = Err("the daemon you are connected to is stopping; try again".to_owned());
    assert_eq!(
        [waited, read, listed, prompted],
        [
            stopping.clone(),
            stopping.clone(),
            stopping.clone(),
            stopping
        ],
        "a's log:\n{}",
        linked.a.isolated.daemon_log()
    );

    // SAFETY: as above.
    assert_eq!(unsafe { libc::kill(bridge, libc::SIGCONT) }, 0);
    // By then it read all that `a` sent before its link closed.
    linked
        .b
        .poll_until("b to see a gone", async || {
            let listed = linked
                .b_client
                .request::<MeshList>(&MeshListParams::default())
                .await
                .unwrap();
            listed
                .machines
                .iter()
                .all(|machine| !online(machine))
                .then_some(())
        })
        .await;
    // In other words when the stop came as it still asked `a`'s own jobs.
    assert!(opened.is_err(), "{opened:?}");
    assert_eq!(
        (
            last_turn(&linked.b, &on_b(&ended)).await,
            job_sessions(&linked.b_client).await
        ),
        (turn, sessions)
    );
}

/// The sessions `client`'s daemon has a job for.
async fn job_sessions(client: &rho_protocol::Client) -> BTreeSet<String> {
    let jobs = client.request::<JobList>(&JobListParams {}).await.unwrap();
    jobs.jobs
        .into_iter()
        .filter_map(|job| Some(job.session?.as_str().to_owned()))
        .collect()
}

/// The last turn of `session`, one of `sandbox`'s, on a connection of its
/// own.
async fn last_turn(sandbox: &Sandbox, session: &SessionId) -> Option<TurnId> {
    let client = sandbox.connect().await;
    client
        .request::<SessionObserve>(&SessionObserveParams {
            session: session.clone(),
            after: None,
        })
        .await
        .unwrap()
        .turn
}

// Covers: `b` runs a rho from before it held a steer to a permission mode,
// and a session there has a turn that takes messages. An agent on `a` held to
// a mode is told to update rho on `b` when it steers that turn or its prompt
// finds the session busy, and refused for its limit on running sessions when
// it prompts at it; none of these messages is sent. A steer of an agent held
// to no mode joins as before. Kills: a message an earlier rho takes whatever
// the session's mode.
// Owner: session-control prompt and steer (the mode-cap feature gate),
// through two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_agent_steers_only_a_linked_machine_whose_rho_checks_the_mode() {
    let (linked, _gate) = Linked::start_gated(/*hides*/ Some("steer_mode_caps")).await;
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let worker = started(
        &linked
            .ask(json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": blocked().to_string()}))
            .await,
    );
    blocks(&linked.b, &workspace).await;
    // The worker's own mode, so only the older rho stands in the way.
    let scope = json!({"access": "write", "workspaces": "any", "max_mode": "bypass"}).to_string();
    let held: &[(&str, &str)] = &[("RHO_SESSION_SCOPE", &scope)];
    let (free, unlimited): (&[(&str, &str)], &[&str]) = (&[], &[]);
    let at_limit: &[&str] = &["--max-sessions", "0"];
    let calls = [
        ("steer", unlimited, held, "held steer"),
        ("prompt", at_limit, held, "held at limit"),
        ("prompt", unlimited, held, "held prompt"),
        ("steer", unlimited, free, "free steer"),
    ];

    let mut answered = Vec::new();
    for (tool, limits, env, text) in calls {
        let host = stdio_server(&linked.a, "tool-call", limits, env).await;
        let message = json!({"session": worker, "prompt": text});
        answered.push(call(&host, tool, message).await.map(|_| ()));
    }
    std::fs::write(workspace.join("go"), "").unwrap();
    linked.done(&worker).await;
    let arrived = calls.map(|(.., text)| times(&linked.b, &on_b(&worker), text));

    let refusals: Vec<_> = answered
        .iter()
        .map(|answer| {
            answer.as_ref().err().map(|refusal| {
                ["update rho on b to", "concurrent sessions budget"]
                    .map(|why| refusal.contains(why))
            })
        })
        .collect();
    assert_eq!(
        (refusals, arrived),
        (
            vec![
                Some([true, false]),
                Some([false, true]),
                Some([true, false]),
                None
            ],
            [0, 0, 0, 1]
        ),
        "{answered:?}\nb's log:\n{}",
        linked.b.isolated.daemon_log()
    );
}

/// What `client`'s call of `tool` with `arguments` answered, marked as a
/// hub marks a call it forwards (`rho/forwarded`): its text, and whether it
/// is an error.
async fn forwarded(client: &McpClient, tool: &str, arguments: Value) -> (String, Option<bool>) {
    let Value::Object(arguments) = arguments else {
        panic!("arguments are an object");
    };
    // A hub's call, rather than its watch's check (`remotes::Asked`).
    let meta = Map::from_iter([("rho/forwarded".to_owned(), json!("call"))]);
    let request =
        CallToolRequest::new(CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments));
    let answer = tokio::time::timeout(DEADLINE, async {
        client
            .peer()
            .send_request_with_option(
                ClientRequest::CallToolRequest(request),
                PeerRequestOptions::no_options().with_meta(RequestMetaObject(meta.into())),
            )
            .await
            .unwrap()
            .await_response()
            .await
            .unwrap()
    })
    .await
    .expect("the tool answers");
    let ServerResult::CallToolResult(result) = answer else {
        panic!("a tool result, not {answer:?}");
    };
    let text = result.content[0].as_text().unwrap().text.clone();
    (text, result.is_error)
}

// Covers: a token whose reach on `b` names one folder there may start a
// session on `b` only in that folder, refused at `a` before `b` is asked;
// one whose folder is a symlink there is refused by `b`, which resolves
// the session's folder, so no session starts that `a` would then hold out
// of the token's reach; a call naming both a remote server and a linked machine is refused, and
// so is a hub's forwarded call naming a linked machine, which is served on
// `a`'s sessions only.
// Owner: rho mcp serve routing and token reach on linked machines,
// through the actual binary and two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tokens_reach_on_a_linked_machine_holds_its_calls() {
    let linked = Linked::start_with(
        LinkGrant::default(),
        Caller::Token(TOKEN),
        /*b_config*/ "",
    )
    .await;
    let outside = linked.outside.as_ref().unwrap();
    let allowed = linked.b.isolated.home.join("allowed");
    std::fs::create_dir_all(&allowed).unwrap();
    let allowed = allowed.canonicalize().unwrap();
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let narrow_secret = rotate(
        &linked.a,
        "narrow",
        &[
            "--scope",
            "write",
            "--workspace",
            "/",
            "--machine",
            &format!("b:{}", allowed.display()),
        ],
    );
    let narrow = http_client(&outside.url, &narrow_secret).await;
    let via = linked.b.isolated.home.join("via");
    std::os::unix::fs::symlink(&allowed, &via).unwrap();
    let via_secret = rotate(
        &linked.a,
        "via",
        &[
            "--scope",
            "write",
            "--workspace",
            "/",
            "--machine",
            &format!("b:{}", via.display()),
        ],
    );
    let through_symlink = http_client(&outside.url, &via_secret).await;

    let outside_folder = call(
        &narrow,
        "new",
        json!({"machine": "b", "workspace": workspace, "prompt": "hello"}),
    )
    .await;
    let in_folder = call(
        &narrow,
        "new",
        json!({"machine": "b", "workspace": allowed, "prompt": "hello"}),
    )
    .await
    .map(|started| started["session"].as_str().unwrap().starts_with("b:"));
    let symlinked = call(
        &through_symlink,
        "new",
        json!({"machine": "b", "workspace": via, "prompt": "hello"}),
    )
    .await;
    let both = call(
        &outside.client,
        "list",
        json!({"machine": "b", "server": "a"}),
    )
    .await;
    let hub_forwarded = forwarded(&outside.client, "list", json!({"machine": "b"})).await;

    assert_eq!(
        (outside_folder, in_folder, symlinked, both, hub_forwarded),
        (
            Err(format!(
                "token \"narrow\" may not reach workspace {}; it may reach: {}",
                workspace.display(),
                allowed.display()
            )),
            Ok(true),
            Err(format!(
                "rho daemon rejected rho/session/new: a may not call rho/session/new here: {} is outside the folders its caller may reach here ({}), as this machine resolves its paths; name them as it resolves them (code -32049)",
                allowed.display(),
                via.display()
            )),
            Err("name the machine one way: `server` names a remote server, `machine` or a session id `<machine>:<id>` a machine linked with this one; `list` names both".to_owned()),
            (
                "a call a hub forwards is served on this machine's sessions only, never on a machine linked with it".to_owned(),
                Some(true)
            ),
        ),
        "a's log:\n{}\nb's log:\n{}",
        linked.a.isolated.daemon_log(),
        linked.b.isolated.daemon_log()
    );
}

/// What `rho mcp webhook list --json` on `linked`'s `a` shows of webhook
/// `hook`.
fn hook_listed(linked: &Linked) -> Value {
    let output = linked
        .a
        .rho("tool-call")
        .args(["mcp", "webhook", "list", "--json"])
        .stdout(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let listing: Value = serde_json::from_slice(&output.stdout).unwrap();
    listing["webhooks"][0].clone()
}

// Covers: `new` with `notify` on `b` watches the session from `a`'s
// server, which POSTs its settled news, by its qualified id, to the
// webhook; a second watched session waits while `b`'s link is down, and
// `webhook list` shows why; once `b` unlinks `a`, the watch tells the
// webhook it detached, and `webhook list` shows the watch's end.
// Owner: rho mcp serve watches of a linked machine's sessions
// (`watch::remote_follow`), through the actual binary and two linked
// daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watch_follows_a_linked_machines_session_until_it_cannot() {
    let mut linked = Linked::start_with(
        LinkGrant::default(),
        Caller::Token(TOKEN),
        /*b_config*/ "",
    )
    .await;
    let (hook, mut received) = receiver().await;
    add_webhook(&linked.a, "hook", &hook, TOKEN, "hook-secret\n");
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let news = async |received: &mut tokio::sync::mpsc::UnboundedReceiver<_>| {
        let (_, body): (Option<String>, Value) = tokio::time::timeout(DEADLINE, received.recv())
            .await
            .expect("the server POSTs the news")
            .expect("the receiver runs");
        body
    };

    let done = started(
        &linked
            .ask(json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": bash("echo done"), "notify": "hook"}))
            .await,
    );
    let settled = news(&mut received).await;
    let blocked = started(
        &linked
            .ask(json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": bash(BLOCKED), "notify": "hook"}))
            .await,
    );
    cut(&mut linked).await;
    let waiting = linked
        .a
        .poll_until("the watch waits for b", async || {
            let waiting = hook_listed(&linked)["waiting"].clone();
            waiting.is_array().then_some(waiting)
        })
        .await;
    restore(&mut linked).await;
    linked
        .b_client
        .request::<MeshUnlink>(&MeshUnlinkParams::new("a"))
        .await
        .unwrap();
    let detached = news(&mut received).await;
    let ended = linked
        .a
        .poll_until("the watch's end is recorded", async || {
            let last = hook_listed(&linked)["last_delivery"].clone();
            last["ended"].is_string().then_some(last)
        })
        .await;
    std::fs::write(workspace.join("go"), "").unwrap();

    assert_eq!(
        (
            (&settled["session"], &settled["state"], &settled["server"]),
            waiting[0]["session"].clone(),
            (&detached["session"], detached["detached"].is_string()),
            (&ended["ended"], &ended["result"]),
        ),
        (
            (&json!(done), &json!("completed"), &json!("a")),
            json!(blocked),
            (&json!(blocked), true),
            (&detached["detached"], &json!({"delivered": 200})),
        ),
        "a's log:\n{}\nb's log:\n{}",
        linked.a.isolated.daemon_log(),
        linked.b.isolated.daemon_log()
    );
}

/// A machine's workspace, a repository whose `origin` answers only once
/// released, so a `new` with `worktree` waits there, fetching it.
pub(super) struct HeldWorktree {
    pub(super) workspace: std::path::PathBuf,
    marks: std::path::PathBuf,
}

impl HeldWorktree {
    pub(super) fn of(sandbox: &Sandbox) -> Self {
        let workspace = sandbox.workspace.canonicalize().unwrap();
        let marks = sandbox.isolated.home.join("marks");
        std::fs::create_dir_all(&marks).unwrap();
        let origin = marks.join("origin.sh");
        rho_tui_pty::write_program(
            &origin,
            &format!(
                "#!/bin/sh\ntouch {0}/asked\nwhile [ ! -e {0}/go ]; do sleep 0.1; done\nexec git upload-pack {1}\n",
                marks.display(),
                workspace.display()
            ),
        );
        // The person's own setting: rho fetches with no program that only a
        // repository's settings allow.
        std::fs::write(
            sandbox.isolated.home.join(".gitconfig"),
            "[protocol \"ext\"]\n\tallow = always\n",
        )
        .unwrap();
        for args in [
            vec!["init", "--quiet", "--initial-branch=main"],
            vec![
                "-c",
                "user.name=rho",
                "-c",
                "user.email=rho@example.com",
                "commit",
                "--quiet",
                "--allow-empty",
                "--message=first",
            ],
            vec![
                "remote",
                "add",
                "origin",
                &format!("ext::{}", origin.display()),
            ],
        ] {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&workspace)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        }
        Self { workspace, marks }
    }

    /// Waits until a `new` waits on it, which `sandbox`'s log shows should
    /// it not.
    pub(super) async fn asked(&self, sandbox: &Sandbox) {
        sandbox
            .poll_until("a fetch of the worktree's remote", async || {
                self.marks.join("asked").exists().then_some(())
            })
            .await;
    }

    /// Has its `origin` answer.
    pub(super) fn release(&self) {
        std::fs::write(self.marks.join("go"), "").unwrap();
    }
}

// Covers: `b`'s link drops while it opens a session `a`'s outside agent
// asked for, still fetching its worktree's remote: the agent is told the
// link dropped before `b` answered, so whether it opened the session is
// unknown, and how to find out.
// Owner: session-control router (`request_unbounded`), through the actual
// binary and two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_drops_mid_new_says_the_session_may_be_open() {
    let linked = Linked::start_with(
        LinkGrant::default(),
        Caller::Token(TOKEN),
        /*b_config*/ "",
    )
    .await;
    let worktree = HeldWorktree::of(&linked.b);
    let bridge = linked.bridge.id().unwrap().to_string();

    let (asked, ()) = tokio::join!(
        linked.ask(json!({"action": "new", "machine": "b", "workspace": worktree.workspace, "prompt": "hello", "worktree": true})),
        async {
            worktree.asked(&linked.a).await;
            let killed = std::process::Command::new("kill")
                .args(["-9", &bridge])
                .status()
                .unwrap();
            assert!(killed.success());
        }
    );
    worktree.release();

    assert_eq!(
        asked,
        Err("the link to b dropped before it answered, so whether it opened the session is unknown; once b is back, `list` with `machine` \"b\" shows its sessions".to_owned()),
        "a's log:\n{}\nb's log:\n{}",
        linked.a.isolated.daemon_log(),
        linked.b.isolated.daemon_log()
    );
}
