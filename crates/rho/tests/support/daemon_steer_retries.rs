//! Sending a steer again under its idempotency key, through a real daemon:
//! it applies once, and its key answers with its id after the turn ended
//! and after the daemon unloaded the session, though never to a linked
//! machine the session is beyond.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{MeshGrantSet, MeshLink, MeshLinkCode, SessionSteerQueried},
    AnyPairing, Client, DaemonFeature, ErrorCode, IdempotencyKey, JobState, LinkGrant,
    MeshGrantSetParams, MeshLinkCodeParams, MeshLinkParams, SessionEvent, SessionId,
    SessionSteerParams, SessionSteerQuery, SteerId,
};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};
use serde_json::json;

use super::{
    devices::{connect_over_bridge, serve_bridge},
    sessions::{
        answer, blue, first_request, is_state, settled_job, Follower, Sandbox, UNLOAD_SOON,
    },
};

/// A bash call that runs until a file `go` appears in the workspace, so the
/// turn takes steers until the test writes it.
fn blocked() -> serde_json::Value {
    json!({
        "id": "blocked",
        "name": "bash",
        "arguments": {"command": "while [ ! -e go ]; do sleep 0.02; done; echo go"},
    })
}

/// Steers `session` through `client` with "use tabs" under `key`: the
/// steer's id, or the error's code.
async fn steer(
    client: &Client,
    session: &SessionId,
    key: &'static str,
) -> Result<SteerId, Option<ErrorCode>> {
    let query = SessionSteerQuery::new(
        SessionSteerParams {
            session: session.clone(),
            text: "use tabs".to_owned(),
        },
        Vec::new(),
    )
    .with_idempotency_key(IdempotencyKey::new(key));
    client
        .request::<SessionSteerQueried>(&query)
        .await
        .map(|answer| answer.id)
        .map_err(|error| error.error_code())
}

// Covers: a steer sent again under its key while the turn runs stages
// nothing and answers with the first one's id, so the turn applies it once;
// after the turn ended, after the daemon unloaded the session idle, and
// once a client reopened it, the key still answers with that id, from the
// job's record while unloaded and from what the reload read; a new key with no
// turn running is `NotSteerable`, an empty key `InvalidParams`, and the
// hello names `steer_retries`. Kills: a daemon staging a steer sent again,
// forgetting its keys at the turn's end, or not writing them to the record.
// Owner: daemon steer keys (`sessions/steer.rs`, `sessions/steer_keys.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_sent_again_under_its_key_applies_once() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let session = sandbox.new_session(&client).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    sandbox
        .prompt_tool_call(&client, &session, &blocked())
        .await;
    live.read_until(|event| matches!(event, SessionEvent::ToolCall(_)))
        .await;
    let steer = |key: &'static str| steer(&client, &session, key);

    let first = steer("k1").await.expect("the running turn takes the steer");
    let while_running = steer("k1").await;
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    live.read_until(is_state(JobState::Completed)).await;
    settled_job(&sandbox, &client, &session).await;
    let after_the_turn = steer("k1").await;
    let new_key = steer("k2").await;
    let applied: Vec<SteerId> = live
        .leave()
        .await
        .into_iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::UserMessage { steer, .. } => steer,
            _ => None,
        })
        .collect();
    sandbox.wait_unloaded(&session, /*times*/ 1).await;
    let unloaded = steer("k1").await;
    let (reopened, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let reloaded = steer("k1").await;
    reopened.leave().await;
    let empty = steer("").await;

    assert_eq!(
        (
            client
                .daemon_features()
                .contains(&DaemonFeature::SteerRetries),
            while_running,
            after_the_turn,
            new_key,
            applied,
            unloaded,
            reloaded,
            empty,
        ),
        (
            true,
            Ok(first.clone()),
            Ok(first.clone()),
            Err(Some(ErrorCode::NotSteerable)),
            vec![first.clone()],
            Ok(first.clone()),
            Ok(first),
            Err(Some(ErrorCode::InvalidParams)),
        ),
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Links `here` with `there`, whose person `person` is, and connects to
/// `there` as that linked machine, for as long as the bridge is kept.
pub(super) async fn as_linked(
    there: &Sandbox,
    person: &Client,
    here: &Sandbox,
    here_client: &Client,
) -> (impl Sized, Client) {
    let (bridge, address) = serve_bridge(there).await;
    rho_providers::ensure_rustls_ring_provider();
    let minted = person
        .request::<MeshLinkCode>(&MeshLinkCodeParams::default())
        .await
        .unwrap();
    let Ok(AnyPairing::Code(pairing)) = minted.pairing.parse::<AnyPairing>() else {
        panic!("a v2 pairing string, not {}", minted.pairing);
    };
    here_client
        .request::<MeshLink>(&MeshLinkParams::new(pairing.to_string()))
        .await
        .unwrap();
    let store = FileCredentialStore::with_rho_home(here.isolated.rho_home()).unwrap();
    let links: serde_json::Value =
        serde_json::from_str(&store.get_secret_fresh("mesh-links").unwrap().unwrap()).unwrap();
    let token = links["links"][0]["dial_token"]
        .as_str()
        .expect("the link holds a token to reach the other machine with");
    let (linked, _) = connect_over_bridge(&address, token, "linked").await;
    (bridge, linked)
}

// Covers: a linked machine whose folders a session works outside is refused
// a steer sent again under the key another caller's steer took, while the
// session is loaded and once the daemon unloaded it, though the key answers
// that caller both times. Kills: a key looked up before a linked machine's
// limit, on either path, handing it the id of a steer on a session it may
// not reach.
// Owner: daemon steer keys (`sessions/steer.rs`), under linked machines'
// limits (`sessions/limit.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_known_steer_key_never_lets_a_linked_machine_past_its_folders() {
    let there = Sandbox::new();
    there.set_permission_mode("bypass");
    let person = there.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let here = Sandbox::new();
    let here_client = here.start_daemon("fixed").await;
    let (_bridge, linked) = as_linked(&there, &person, &here, &here_client).await;
    // The session works in the workspace, outside the one folder granted.
    let granted = there.workspace.join("granted");
    std::fs::create_dir(&granted).unwrap();
    let here_name = here_client.daemon_identity().unwrap().name.clone();
    person
        .request::<MeshGrantSet>(&MeshGrantSetParams::new(
            &here_name,
            LinkGrant::default().in_folders(vec![granted.canonicalize().unwrap()]),
        ))
        .await
        .unwrap();
    let session = there.new_session(&person).await;
    let (mut live, _) = Follower::attach(&there, &session, Vec::new(), None).await;
    there.prompt_tool_call(&person, &session, &blocked()).await;
    live.read_until(|event| matches!(event, SessionEvent::ToolCall(_)))
        .await;

    let first = steer(&person, &session, "k1")
        .await
        .expect("the running turn takes the steer");
    let loaded = (
        steer(&linked, &session, "k1").await,
        steer(&person, &session, "k1").await,
    );
    std::fs::write(there.workspace.join("go"), "").unwrap();
    live.read_until(is_state(JobState::Completed)).await;
    live.leave().await;
    there.wait_unloaded(&session, /*times*/ 1).await;
    let unloaded = (
        steer(&linked, &session, "k1").await,
        steer(&person, &session, "k1").await,
    );

    let refused = Err(Some(ErrorCode::NotForLinkedMachines));
    assert_eq!(
        (loaded, unloaded),
        ((refused.clone(), Ok(first.clone())), (refused, Ok(first)),),
        "daemon log:\n{}",
        there.isolated.daemon_log()
    );
}

// Covers: a steer delayed past the start of another turn must not reach it,
// while a retry of one the first turn took still answers with its receipt.
// Owner: daemon steer staging (sessions/steer.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delayed_steer_cannot_reach_the_next_turn() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let mut previous = None;
    for key in ["first", "second"] {
        let ask = json!({"id": key, "name": "questionnaire", "arguments": {
            "questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}]
        }});
        let turn = sandbox
            .prompt_keyed(&client, &session, &ask.to_string(), None)
            .await
            .unwrap();
        live.read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
            .await;
        let request = first_request(&live.events).id;
        if let Some((query, receipt)) = previous {
            let retry = client.request::<SessionSteerQueried>(&query).await.unwrap();
            assert_eq!(retry, receipt);
            let delayed = query.with_idempotency_key(IdempotencyKey::new(key));
            let stale = client
                .request::<SessionSteerQueried>(&delayed)
                .await
                .unwrap_err();
            assert_eq!(stale.error_code(), Some(ErrorCode::NotSteerable));
        }
        let query = SessionSteerQuery::from(SessionSteerParams {
            session: session.clone(),
            text: "use tabs".to_owned(),
        })
        .with_expected_turn(turn)
        .with_idempotency_key(IdempotencyKey::new(key));
        let receipt = client.request::<SessionSteerQueried>(&query).await.unwrap();
        let expected = vec![receipt.id.clone()];
        previous = Some((query, receipt));
        answer(&client, &session, request, blue()).await.unwrap();
        live.read_until(is_state(JobState::Completed)).await;
        let seen: Vec<_> = live
            .events
            .drain(..)
            .filter_map(|(_, event)| match event {
                SessionEvent::UserMessage { steer, .. } => steer,
                _ => None,
            })
            .collect();
        assert_eq!(seen, expected);
    }
    live.leave().await;
}
