//! The native `sessions` tool across machines (`docs/mesh.md`), through two
//! real daemons in sandboxed homes linked over loopback: `a`, whose agent
//! calls the tool, dials `b`'s bridge. Each step is one turn of `a`'s agent,
//! as in the rest of `native`.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        MeshGrantSet, MeshLink, MeshLinkCode, MeshList, MeshRename, SessionAnswer,
        SessionConfigure, SessionListDetailed, SessionObserve,
    },
    Client, DaemonIdentity, InputAnswer, InputRequestId, LinkGrant, MeshGrantSetParams,
    MeshLinkCodeParams, MeshLinkParams, MeshListParams, MeshRenameParams, PermissionMode,
    SessionAddress, SessionAnswerParams, SessionChange, SessionConfigureParams, SessionId,
    SessionListParams, SessionObserveParams,
};
use serde_json::{json, Value};

use super::{ask, job_of, native, started};
use crate::{
    acp_sessions::{fake_claude_playing, new_claude_session, next_input, prompt},
    devices::{serve_bridge_at, serve_restartable_bridge},
    gate::Gate,
    mcp::{
        bash, call, http_client, http_server, rotate, stdio_server, McpClient, Sandbox, BLOCKED,
    },
    mesh::online,
    queue::queue_of,
    serve_http::HeldAddress,
    sessions::Follower,
};

/// Two linked machines, `a` and `b`, named so; `a`'s agent session, or an
/// outside agent's MCP client of `a`'s `rho mcp serve --http`, drives
/// `b`'s sessions within the grant `b` gives `a`.
struct Linked {
    a: Sandbox,
    a_client: Client,
    a_id: DaemonIdentity,
    host: McpClient,
    agent: SessionId,
    /// The outside agent's, when [`Caller::Token`] calls.
    outside: Option<Outside>,
    b: Sandbox,
    b_client: Client,
    b_id: DaemonIdentity,
    /// `b`'s bridge, which `a` dials, and where it listens.
    bridge: tokio::process::Child,
    bridge_address: HeldAddress,
}

/// Who calls session control on `a`.
#[derive(Clone, Copy)]
enum Caller {
    /// `a`'s agent, through its `sessions` tool, as every agent does.
    Session,
    /// An outside agent, through `a`'s `rho mcp serve --http`, with the
    /// write token of this name, which reaches `a`'s every folder and `b`'s
    /// (`--machine b`).
    Token(&'static str),
}

/// An outside agent's way in on `a`: its `rho mcp serve --http`, stopped
/// when dropped.
struct Outside {
    _server: tokio::process::Child,
    url: String,
    client: McpClient,
}

impl Outside {
    /// `a`'s HTTP server, named `a`, and a client of it with the write
    /// token `token`, which reaches `a`'s every folder and every folder of
    /// `b` (`--machine b`).
    async fn serve(a: &Sandbox, token: &str) -> Self {
        let secret = rotate(
            a,
            token,
            &["--scope", "write", "--workspace", "/", "--machine", "b"],
        );
        let (server, url) = http_server(a, &["--name", "a"], &[]).await;
        let client = http_client(&url, &secret).await;
        Self {
            _server: server,
            url,
            client,
        }
    }
}

/// Names the machine `client` reaches `name`, and answers its identity.
async fn named(client: &Client, name: &str) -> DaemonIdentity {
    client
        .request::<MeshRename>(&MeshRenameParams::new(name))
        .await
        .unwrap();
    client
        .request::<MeshList>(&MeshListParams::default())
        .await
        .unwrap()
        .this_machine
}

impl Linked {
    async fn start(grant: LinkGrant) -> Self {
        Self::start_with(grant, Caller::Session, /*b_config*/ "").await
    }

    /// [`Self::start`], with `a`'s agent calling the `sessions` tool as
    /// `caller` says, and `b`'s config holding the `b_config` TOML, whose
    /// keys before any table are `behavior` keys.
    async fn start_with(grant: LinkGrant, caller: Caller, b_config: &str) -> Self {
        let b = Sandbox::new();
        b.set_config("bypass", b_config);
        let b_client = b.start_titling_daemon("tool-call").await;
        let served = serve_restartable_bridge(&b).await;
        Self::link(b, b_client, served, grant, caller).await
    }

    /// [`Self::start`] with the default grant, and `a` dialing `b`'s bridge
    /// through a [`Gate`], which is open and `hides` a feature of `b`'s, if
    /// one is named.
    async fn start_gated(hides: Option<&'static str>) -> (Self, Gate) {
        let b = Sandbox::new();
        b.set_permission_mode("bypass");
        let b_client = b.start_titling_daemon("tool-call").await;
        let served = serve_restartable_bridge(&b).await;
        let gate = Gate::before_hiding(&b, &served.1, hides).await;
        gate.open();
        let linked = Self::link(b, b_client, served, LinkGrant::default(), Caller::Session).await;
        (linked, gate)
    }

    /// Starts machine `a` and links it with `b` over the bridge `b` serves
    /// and records.
    async fn link(
        b: Sandbox,
        b_client: Client,
        (bridge, bridge_address): (tokio::process::Child, HeldAddress),
        grant: LinkGrant,
        caller: Caller,
    ) -> Self {
        // Both sandboxes run on this host, whose name each takes.
        let b_id = named(&b_client, "b").await;
        let a = Sandbox::new();
        a.set_permission_mode("bypass");
        // Its log says which calls it took.
        let mut a_daemon = a.rho("tool-call");
        a_daemon.env("RHO_LOG", "info,rho_coding_agent=debug");
        let (_, a_client) = a.spawn_daemon(a_daemon, &[]).await;
        let a_id = named(&a_client, "a").await;
        rho_providers::ensure_rustls_ring_provider();
        let code = b_client
            .request::<MeshLinkCode>(&MeshLinkCodeParams::default())
            .await
            .unwrap()
            .pairing;
        a_client
            .request::<MeshLink>(&MeshLinkParams::new(code))
            .await
            .unwrap();
        b_client
            .request::<MeshGrantSet>(&MeshGrantSetParams::new("a", grant))
            .await
            .unwrap();
        let outside = match caller {
            Caller::Session => None,
            Caller::Token(token) => Some(Outside::serve(&a, token).await),
        };
        let linked = Self {
            host: stdio_server(&a, "tool-call", &[], &[]).await,
            agent: a.new_session(&a_client).await,
            outside,
            a,
            a_client,
            a_id,
            b,
            b_client,
            b_id,
            bridge,
            bridge_address,
        };
        linked.wait_for_b("b online", online).await;
        linked
    }

    /// What one turn of the agent's `sessions` call `arguments` answered,
    /// or the outside agent's call of the tool `arguments`' `action` names.
    async fn ask(&self, mut arguments: Value) -> Result<Value, String> {
        let Some(outside) = &self.outside else {
            return ask(&self.a, &self.a_client, &self.host, &self.agent, arguments).await;
        };
        let action = arguments
            .as_object_mut()
            .and_then(|arguments| arguments.remove("action"))
            .unwrap_or_else(|| panic!("a call naming its action, not {arguments}"));
        call(&outside.client, action.as_str().unwrap(), arguments).await
    }

    /// The agent's `wait`s on `session` until it is done: the last one.
    async fn done(&self, session: &SessionId) -> Value {
        let mut cursor = Value::Null;
        self.a
            .poll_until(&format!("{session} done"), async || {
                let mut arguments =
                    json!({"action": "wait", "session": session, "timeout_secs": 50});
                if cursor.is_string() {
                    arguments["cursor"] = cursor.clone();
                }
                let waited = self.ask(arguments).await.unwrap();
                cursor = waited["cursor"].clone();
                (waited["done"] == json!(true)).then_some(waited)
            })
            .await
    }

    /// Waits until `a` lists `b` as `ready` says.
    async fn wait_for_b(&self, what: &str, ready: impl Fn(&rho_protocol::LinkedMachine) -> bool) {
        self.a
            .poll_until(what, async || {
                let listed = self
                    .a_client
                    .request::<MeshList>(&MeshListParams::default())
                    .await
                    .unwrap();
                listed
                    .machines
                    .iter()
                    .any(|machine| machine.identity.id == self.b_id.id && ready(machine))
                    .then_some(())
            })
            .await;
    }

    /// A person on `b` approves, once, what `b`'s session `qualified`
    /// asked first, as `waited` reports it.
    async fn approve_on_b(&self, qualified: &SessionId, waited: &Value) {
        let request: InputRequestId = serde_json::from_value(waited["inputs"][0]["id"].clone())
            .unwrap_or_else(|_| panic!("the session to ask first, not {waited}"));
        self.b_client
            .request::<SessionAnswer>(&SessionAnswerParams {
                session: on_b(qualified),
                request,
                answer: InputAnswer::AllowOnce,
            })
            .await
            .unwrap();
    }

    /// The permission mode `b`'s session `session` runs in.
    async fn mode_on_b(&self, session: &SessionId) -> PermissionMode {
        self.b_client
            .request::<SessionObserve>(&SessionObserveParams {
                session: session.clone(),
                after: None,
            })
            .await
            .unwrap()
            .options
            .permission_mode
            .current
    }
}

#[path = "daemon_mcp_native_mesh_bot.rs"]
mod bot;
#[path = "daemon_mcp_native_mesh_history.rs"]
mod history;
#[path = "daemon_mcp_native_mesh_machine.rs"]
mod machine;
#[path = "daemon_mcp_native_mesh_notices.rs"]
mod notices;

#[path = "daemon_mcp_native_mesh_servers.rs"]
mod servers;
#[path = "daemon_mcp_native_mesh_switch.rs"]
mod switch;

/// The id on `b` of the session `qualified` names there.
fn on_b(qualified: &SessionId) -> SessionId {
    match qualified.as_str().strip_prefix("b:") {
        Some(id) => SessionId::new(id),
        None => panic!("a session of b, not {qualified}"),
    }
}

/// Kills `b`'s bridge, which drops the link, and waits until `a` sees so.
async fn cut(linked: &mut Linked) {
    linked.bridge.kill().await.unwrap();
    linked
        .wait_for_b("b not online", |machine| !online(machine))
        .await;
}

/// Serves `b`'s bridge again where it listened, and waits until `a` dialed
/// it.
async fn restore(linked: &mut Linked) {
    let (bridge, _) = serve_bridge_at(&linked.b, &linked.bridge_address).await;
    linked.bridge = bridge;
    linked.wait_for_b("b online again", online).await;
}

/// The final answer of the turn a `wait` reported.
fn outcome(waited: &Value) -> Value {
    match waited["outcome"]["text"].as_str() {
        Some(text) => serde_json::from_str(text).unwrap_or_else(|_| json!(text)),
        None => panic!("a turn that ended with an answer, not {waited}"),
    }
}

// Covers: an agent starts a session on a linked machine by its name, which
// opens there in the workspace named, with no parent there and the agent's
// session, by address, as the one that started it; every other action
// takes its qualified id, `b:<id>`: `wait` follows it, its question is the
// starter's to `answer`, `read` pages its transcript, `prompt` starts its
// next turn, which `steer` reaches and `cancel` ends. A `list` of that
// machine names it with its starter, and this machine's own session list
// keeps it as a remote child of the agent's session.
// Owner: session-control router, through the native tool and two linked
// daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_drives_a_session_on_a_linked_machine() {
    let linked = Linked::start(LinkGrant::default()).await;
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let question = json!({
        "id": "ask",
        "name": "questionnaire",
        "arguments": {
            "questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}],
        },
    })
    .to_string();

    let worker = started(
        &linked
            .ask(json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": question}))
            .await,
    );
    let asked = linked.done(&worker).await;
    let request = asked["inputs"][0]["id"].clone();
    let answered = linked
        .ask(json!({"action": "answer", "session": worker, "request": request, "answers": {"color": ["Blue"]}}))
        .await;
    let replied = linked.done(&worker).await;
    let read = linked
        .ask(json!({"action": "read", "session": worker}))
        .await
        .unwrap();
    let listed = linked
        .ask(json!({"action": "list", "machine": "b"}))
        .await
        .unwrap();
    let job = job_of(&linked.b_client, &on_b(&worker)).await;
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

    let prompted = linked
        .ask(json!({"action": "prompt", "session": worker, "prompt": bash(BLOCKED)}))
        .await;
    // Its turn starts or runs by now, so this one joins it.
    let joined = linked
        .ask(json!({"action": "prompt", "session": worker, "prompt": "hurry"}))
        .await;
    let cancelled = linked
        .ask(json!({"action": "cancel", "session": worker}))
        .await;
    let ended = linked.done(&worker).await;

    let entry = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["session"] == json!(worker))
        .cloned();
    assert_eq!(
        (
            asked["inputs"][0]["ask"]["kind"].clone(),
            answered.map(|answered| answered["session"].clone()),
            outcome(&replied),
            read["session"].clone(),
            entry.map(|entry| (entry["parent"].clone(), entry["workspace"].clone())),
            (job.parent, job.parent_address, job.workspace),
            remote
                .iter()
                .map(|row| (row.address.clone(), row.machine.clone(), row.parent.clone()))
                .collect::<Vec<_>>(),
        ),
        (
            json!("question"),
            Ok(json!(worker)),
            json!({"answers": [{"id": "color", "answer": "Blue"}], "source": "session"}),
            json!(worker),
            Some((json!(linked.agent), json!(workspace))),
            (
                None,
                Some(SessionAddress::new(
                    linked.a_id.id.clone(),
                    linked.agent.clone()
                )),
                workspace.clone(),
            ),
            vec![(
                SessionAddress::new(linked.b_id.id.clone(), on_b(&worker)),
                "b".to_owned(),
                linked.agent.clone(),
            )],
        ),
        "a's log:\n{}\nb's log:\n{}",
        linked.a.isolated.daemon_log(),
        linked.b.isolated.daemon_log()
    );
    assert_eq!(
        (
            prompted.map(|prompted| prompted["session"].clone()),
            joined.map(|joined| (joined["session"].clone(), joined["turn"].clone())),
            cancelled.map(|cancelled| cancelled["session"].clone()),
            ended["state"].clone(),
        ),
        (
            Ok(json!(worker)),
            Ok((json!(worker), json!("joined"))),
            Ok(json!(worker)),
            json!("cancelled"),
        )
    );
}

// Covers: a Windows folder named for a linked machine reaches that machine,
// whose refusal the caller reads, instead of being refused here because
// this machine's paths start at `/`; a list held to one is answered too.
// Owner: session control's folders on a linked machine, through two linked
// daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_linked_machine_judges_a_folder_named_there() {
    let linked = Linked::start(LinkGrant::default()).await;
    let folder = r"C:\Users\name";
    let started = linked
        .ask(json!({"action": "new", "machine": "b", "workspace": folder, "prompt": "hello"}))
        .await;
    let listed = linked
        .ask(json!({"action": "list", "machine": "b", "workspace": folder}))
        .await;

    assert_eq!(
        (started, listed.map(|listed| listed["sessions"].clone())),
        (
            Err(r"rho daemon rejected rho/session/new: invalid cwd C:\Users\name: not an absolute path (code -32602)".to_owned()),
            Ok(json!([])),
        )
    );
}

// Covers: a list of every machine lists this machine's sessions and the
// linked machine's, qualified; with the linked machine's daemon stopped it
// lists this machine's, naming the other machine with why it can't be
// reached, as its link knows it down (its daemon said goodbye when it
// stopped) rather than as a call that went unanswered, and an action on
// that machine's session fails with the same reason, while this machine's
// session list still holds the remote child.
// Owner: session-control router fan-out, through two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_of_every_machine_names_one_it_cannot_reach() {
    let (linked, gate) = Linked::start_gated(/*hides*/ None).await;
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let worker = started(
        &linked
            .ask(
                json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": "hello"}),
            )
            .await,
    );
    linked.done(&worker).await;
    let sessions = |listed: &Value| -> Vec<Value> {
        let mut sessions: Vec<Value> = listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["session"].clone())
            .collect();
        sessions.sort_by_key(Value::to_string);
        sessions
    };
    let both = linked
        .ask(json!({"action": "list", "machine": "*"}))
        .await
        .unwrap();

    // `b`'s bridge starts its daemon again for the next dial, so none may
    // reach it.
    gate.shut();
    let stopped = tokio::process::Command::from(linked.b.rho("tool-call"))
        .args(["daemon", "stop"])
        .status()
        .await
        .unwrap();
    assert!(stopped.success(), "rho daemon stop");
    linked
        .wait_for_b("b not online", |machine| !online(machine))
        .await;
    let one = linked
        .ask(json!({"action": "list", "machine": "*"}))
        .await
        .unwrap();
    let waited = linked
        .ask(json!({"action": "wait", "session": worker, "timeout_secs": 0}))
        .await;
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

    let mut expected = vec![json!(linked.agent), json!(worker)];
    expected.sort_by_key(Value::to_string);
    // Stopped, as it said, or dialed again and not up yet: either way
    // known down, never a call left unanswered.
    let says_down = |reason: &str| {
        reason.starts_with("rho stopped on b") || reason.starts_with("b is not connected")
    };
    let down = says_down(one["unreachable"][0]["error"].as_str().unwrap_or_default());
    assert_eq!(
        (
            sessions(&both),
            both.get("unreachable").cloned(),
            sessions(&one),
            one["unreachable"][0]["machine"].clone(),
            down,
            waited.map_err(|error| says_down(&error)),
            remote.len(),
        ),
        (
            expected,
            None,
            vec![json!(linked.agent)],
            json!("b"),
            true,
            Err(true),
            1,
        ),
        "{one}"
    );
}

// Covers: a session a linked machine started opens within the mode its
// grant allows, and so does a session it starts on its own machine, though
// that machine's sessions open in Bypass, its start asking a person there
// first as that mode does; it may not reach another machine, as the one
// that started it. A stricter mode chosen on the starter's machine for its
// child sessions lowers that cap for the next one.
// Owner: session-control origin stamp and mode cap, through two linked
// daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_a_linked_machine_started_stays_home_within_its_cap() {
    let linked = Linked::start(LinkGrant::default().up_to(PermissionMode::AllowEdits)).await;
    let workspace = linked.b.workspace.canonicalize().unwrap();
    let start_there = native(json!({"action": "new", "workspace": workspace, "prompt": "hello"}));
    let worker = started(
        &linked
            .ask(json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": start_there.to_string()}))
            .await,
    );
    // Within its cap it asks first, as a session in that mode does, of a
    // person on its own machine.
    let asked = linked.done(&worker).await;
    linked.approve_on_b(&worker, &asked).await;
    let child = SessionId::new(
        outcome(&linked.done(&worker).await)["session"]
            .as_str()
            .expect("the worker started a session"),
    );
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
    linked
        .a_client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: linked.agent.clone(),
            change: SessionChange::StartedSessionPermissionMode {
                mode: Some(PermissionMode::Supervised),
            },
        })
        .await
        .unwrap();
    let limited = started(
        &linked
            .ask(
                json!({"action": "new", "machine": "b", "workspace": workspace, "prompt": "hello"}),
            )
            .await,
    );

    assert_eq!(
        (
            linked.mode_on_b(&on_b(&worker)).await,
            linked.mode_on_b(&child).await,
            linked.mode_on_b(&on_b(&limited)).await,
            refused,
        ),
        (
            PermissionMode::AllowEdits,
            PermissionMode::AllowEdits,
            PermissionMode::Supervised,
            json!("this session's work was started from a, so it uses sessions on this machine only, never on a"),
        ),
        "b's log:\n{}",
        linked.b.isolated.daemon_log()
    );
}

// Covers: an agent on `a` prompts a session on `b` whose agent, Claude Code
// over ACP v1, takes no message mid-turn, while a turn of it waits for a
// person: the message waits in that session's queue, as the caller's. Kills:
// a prompt that fails because the session cannot be steered.
// Owner: session-control prompt (the queue fallback), through the native
// tool and two linked daemons. The queue runs what it holds by its own tests;
// here that turn would run in `b`'s login environment, outside the sandbox's
// scripted agent, so the person never answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_to_a_busy_session_that_takes_no_steer_there_is_queued() {
    let b = Sandbox::new();
    let environment = fake_claude_playing(&b, "session_asks.json");
    b.set_permission_mode("supervised");
    let b_client = b.start_titling_daemon("tool-call").await;
    let served = serve_restartable_bridge(&b).await;
    let linked = Linked::link(b, b_client, served, LinkGrant::default(), Caller::Session).await;
    let session = new_claude_session(&linked.b, &linked.b_client, environment.clone()).await;
    let (mut live, _) = Follower::attach(&linked.b, &session, Vec::new(), /*after*/ None).await;
    prompt(&linked.b_client, &session, "Start.", &environment).await;
    next_input(&mut live).await;

    let sent = linked
        .ask(json!({"action": "prompt", "session": format!("b:{session}"), "prompt": "Then this."}))
        .await
        .map(|answer| answer["turn"].clone());

    let queued: Vec<_> = queue_of(&linked.b, &session)
        .await
        .into_iter()
        .flat_map(|queue| queue.messages)
        .map(|message| (message.text, message.steer, message.from.is_some()))
        .collect();
    assert_eq!(
        (sent, queued),
        (
            Ok(json!("queued")),
            vec![("Then this.".to_owned(), false, true)]
        ),
        "b's log:\n{}",
        linked.b.isolated.daemon_log()
    );
}
