//! The native `sessions` tool across machines (`docs/mesh.md`), through two
//! real daemons in sandboxed homes linked over loopback: `a`, whose agent
//! calls the tool, dials `b`'s bridge. Each step is one turn of `a`'s agent,
//! as in the rest of `native`.

use std::time::{Duration, Instant};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        MeshGrantSet, MeshLink, MeshLinkCode, MeshList, MeshRename, SessionAnswer,
        SessionListDetailed, SessionObserve,
    },
    Client, DaemonIdentity, InputAnswer, InputRequestId, LinkGrant, MeshGrantSetParams,
    MeshLinkCodeParams, MeshLinkParams, MeshListParams, MeshRenameParams, PermissionMode,
    SessionAddress, SessionAnswerParams, SessionId, SessionListParams, SessionObserveParams,
};
use serde_json::{json, Value};

use super::{ask, job_of, native, started};
use crate::{
    devices::serve_bridge,
    mcp::{bash, stdio_server, McpClient, Sandbox, BLOCKED},
    mesh::online,
};

/// How long a list of every machine may take with one of them stopped: the
/// router's wait for a linked machine (`session_control::router`), which a
/// link known to be down never reaches.
const PROMPTLY: Duration = Duration::from_secs(10);

/// Two linked machines, `a` and `b`, named so; `a`'s agent session drives
/// `b`'s sessions within the grant `b` gives `a`.
struct Linked {
    a: Sandbox,
    a_client: Client,
    a_id: DaemonIdentity,
    host: McpClient,
    agent: SessionId,
    b: Sandbox,
    b_client: Client,
    b_id: DaemonIdentity,
    /// `b`'s bridge, which `a` dials, and where it listens.
    bridge: tokio::process::Child,
    bridge_address: String,
}

/// Who `a`'s agent calls the `sessions` tool as.
#[derive(Clone, Copy)]
enum Caller {
    /// Its own session, as every agent does.
    Session,
    /// The outside agent holding the MCP server token of this name, with
    /// no session, as a client of `rho mcp serve` does through the daemon;
    /// a debug build's daemon takes it so for the tests
    /// (`tools::sessions::control`).
    Token(&'static str),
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
        let b_client = b.start_daemon("tool-call").await;
        // Both sandboxes run on this host, whose name each takes.
        let b_id = named(&b_client, "b").await;
        let (bridge, bridge_address) = serve_bridge(&b).await;
        let a = Sandbox::new();
        a.set_permission_mode("bypass");
        let a_client = match caller {
            Caller::Session => a.start_daemon("tool-call").await,
            Caller::Token(token) => {
                let mut daemon = a.rho("tool-call");
                daemon.env("RHO_TEST_SESSIONS_TOOL_TOKEN", token);
                a.spawn_daemon(daemon, &[]).await.1
            }
        };
        let a_id = named(&a_client, "a").await;
        let _ = rustls::crypto::ring::default_provider().install_default();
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
        let linked = Self {
            host: stdio_server(&a, "tool-call", &[], &[]).await,
            agent: a.new_session(&a_client).await,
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

    /// What one turn of the agent's `sessions` call `arguments` answered.
    async fn ask(&self, arguments: Value) -> Result<Value, String> {
        ask(&self.a, &self.a_client, &self.host, &self.agent, arguments).await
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

#[path = "daemon_mcp_native_mesh_machine.rs"]
mod machine;
#[path = "daemon_mcp_native_mesh_notices.rs"]
mod notices;

#[path = "daemon_mcp_native_mesh_servers.rs"]
mod servers;

/// The id on `b` of the session `qualified` names there.
fn on_b(qualified: &SessionId) -> SessionId {
    match qualified.as_str().strip_prefix("b:") {
        Some(id) => SessionId::new(id),
        None => panic!("a session of b, not {qualified}"),
    }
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
    // Steerable once its turn reads input, past its start.
    let steered = linked
        .a
        .poll_until("the worker's turn to take a steer", async || {
            linked
                .ask(json!({"action": "steer", "session": worker, "prompt": "hurry"}))
                .await
                .ok()
        })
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
            steered["session"].clone(),
            cancelled.map(|cancelled| cancelled["session"].clone()),
            ended["state"].clone(),
        ),
        (
            Ok(json!(worker)),
            json!(worker),
            Ok(json!(worker)),
            json!("cancelled"),
        )
    );
}

// Covers: a list of every machine lists this machine's sessions and the
// linked machine's, qualified; with the linked machine's daemon stopped it
// lists this machine's at once, naming the other machine with why it can't
// be reached, as its daemon said goodbye when it stopped, and an action on
// that machine's session fails at once with the same reason, while this
// machine's session list still holds the remote child.
// Owner: session-control router fan-out, through two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_of_every_machine_names_one_it_cannot_reach() {
    let linked = Linked::start(LinkGrant::default()).await;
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

    let stopped = tokio::process::Command::from(linked.b.rho("tool-call"))
        .args(["daemon", "stop"])
        .status()
        .await
        .unwrap();
    assert!(stopped.success(), "rho daemon stop");
    linked
        .wait_for_b("b not online", |machine| !online(machine))
        .await;
    let asked = Instant::now();
    let one = linked
        .ask(json!({"action": "list", "machine": "*"}))
        .await
        .unwrap();
    let took = asked.elapsed();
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
    // Stopped, as it said, or dialed again and not up yet: either way, at
    // once.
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
            took < PROMPTLY,
            waited.map_err(|error| says_down(&error)),
            remote.len(),
        ),
        (
            expected,
            None,
            vec![json!(linked.agent)],
            json!("b"),
            true,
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
// that started it.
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

    assert_eq!(
        (
            linked.mode_on_b(&on_b(&worker)).await,
            linked.mode_on_b(&child).await,
            refused,
        ),
        (
            PermissionMode::AllowEdits,
            PermissionMode::AllowEdits,
            json!("this session's work was started from a, so it uses sessions on this machine only, never on a"),
        ),
        "b's log:\n{}",
        linked.b.isolated.daemon_log()
    );
}
