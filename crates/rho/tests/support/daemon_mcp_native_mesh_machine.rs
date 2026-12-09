//! An outside agent with no session, holding an MCP server token on `a`,
//! drives sessions on the linked machine `b` (`docs/mesh.md`): `b` takes
//! `a` itself, via the token, as each session's starter, held to the grant
//! it gives `a`.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, MeshGrantSet, SessionListDetailed},
    JobListParams, LinkGrant, MachineStarter, MeshGrantSetParams, SessionId,
    SessionListDetailedResponse, SessionListParams,
};
use serde_json::{json, Value};

use super::{
    super::{job_of, native, started},
    on_b, outcome, Caller, Linked,
};
use crate::mcp::{bash, BLOCKED};

/// The token `a`'s outside agent holds.
const TOKEN: &str = "grok";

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
    let linked = Linked::start_with(LinkGrant::default(), Caller::Token(TOKEN)).await;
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
    let job = job_of(&linked.b_client, &on_b(&worker)).await;
    let on_b_listed = listed(&linked.b_client)
        .await
        .sessions
        .into_iter()
        .find(|row| row.summary.session == on_b(&worker))
        .map(|row| (row.parent, row.parent_address, row.started_by_machine));
    let on_a = listed(&linked.a_client).await;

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
    let linked = Linked::start_with(grant.clone(), Caller::Token(TOKEN)).await;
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
