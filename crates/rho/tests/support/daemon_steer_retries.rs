//! Sending a steer again under its idempotency key, through a real daemon:
//! it applies once, and its key answers with its id after the turn ended
//! and after the daemon unloaded the session.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::SessionSteerQueried, DaemonFeature, ErrorCode, IdempotencyKey, JobState, SessionEvent,
    SessionSteerParams, SessionSteerQuery, SteerId,
};
use serde_json::json;

use super::sessions::{is_state, settled_job, Follower, Sandbox, UNLOAD_SOON};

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
    let blocked = json!({
        "id": "blocked",
        "name": "bash",
        "arguments": {"command": "while [ ! -e go ]; do sleep 0.02; done; echo go"},
    });
    sandbox.prompt_tool_call(&client, &session, &blocked).await;
    live.read_until(|event| matches!(event, SessionEvent::ToolCall(_)))
        .await;
    let steer = |key: &str| {
        let query = SessionSteerQuery::new(
            SessionSteerParams {
                session: session.clone(),
                text: "use tabs".to_owned(),
            },
            Vec::new(),
        )
        .with_idempotency_key(IdempotencyKey::new(key));
        let client = &client;
        async move {
            client
                .request::<SessionSteerQueried>(&query)
                .await
                .map(|answer| answer.id)
                .map_err(|error| error.error_code())
        }
    };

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
