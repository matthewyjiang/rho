use super::*;
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

async fn receive(peer: &mut Peer) -> Value {
    let line = tokio::time::timeout(RESPONSE_DEADLINE, peer.reader.read_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_slice(&line).unwrap()
}

// Covers: linked job changes must not expose another starter's jobs or a
// private workspace, even when a formerly visible job becomes private.
// Owner: protocol server job forwarding.
#[tokio::test]
async fn linked_follow_lists_only_visible_direct_children() {
    let machine = DaemonId::new(PEER).unwrap();
    let mut child = job("child", JobState::Running);
    child.kind = JobKind::Session;
    child.session = Some(SessionId::new("session"));
    child.parent_address = Some(SessionAddress::new(
        machine.clone(),
        SessionId::new("parent"),
    ));
    let mut other = child.clone();
    other.id = JobId::new("other");
    other.session = Some(SessionId::new("other"));
    other.parent_address = Some(SessionAddress::new(
        DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
        SessionId::new("parent"),
    ));
    let mut held = child.clone();
    held.id = JobId::new("held");
    held.session = Some(SessionId::new("held"));
    held.parent_address = None;
    held.started_by_machine = Some(MachineStarter::new(machine, Some("holder".into())));
    held.workspace = "/private".into();
    let service = Arc::new(JobService {
        jobs: tokio::sync::watch::Sender::new(built_jobs(
            Duration::ZERO,
            vec![child.clone(), other.clone(), held.clone()],
        )),
    });
    let mut peer = Peer::connect(Arc::clone(&service));
    peer.send(linked_hello(
        "agent",
        &[],
        json!({"id": PEER, "name": "mac"}),
    ))
    .await;
    assert!(receive(&mut peer).await.get("result").is_some());
    peer.send(
        json!({"jsonrpc":"2.0", "id":2, "method":JOB_LIST,
        "params":JobListParams::following(FinishedJobs::Include)})
        .to_string(),
    )
    .await;
    let answer = receive(&mut peer).await;
    assert_eq!(
        answer,
        json!({"jsonrpc":"2.0", "id":2, "result":{"jobs":[child]}})
    );

    child.workspace = "/private".into();
    other.title = Some("another machine's work".into());
    held.workspace = "/work".into();
    service
        .jobs
        .send_replace(built_jobs(Duration::ZERO, vec![child, other, held.clone()]));
    assert_eq!(
        receive(&mut peer).await,
        json!({"jsonrpc":"2.0", "method":JOB_CHANGED,
        "params":{"jobs":[held], "removed":["child"]}})
    );
    peer.close_input().await;
    assert_eq!(peer.remaining().await, []);
}
