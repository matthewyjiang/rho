use pretty_assertions::assert_eq;
use rho_sdk::{
    CancellationToken, HostChoice, HostInputRequest, HostInputResponse, HostQuestion, SelectionMode,
};
use tokio::time::{timeout, Duration};

use super::{ChildAsker, ChildInputError, SubagentHostInputBridge};

/// Tripwire for a wait on a condition that holds at once unless the bridge
/// hangs.
const TEST_BUDGET: Duration = Duration::from_secs(10);

/// Run `run-1` of agent `worker`, writing session `child-1`.
fn asker() -> ChildAsker {
    ChildAsker {
        run_id: "run-1".into(),
        agent_id: "worker".into(),
        session: Some(rho_sdk::SessionId::from_string("child-1").unwrap()),
    }
}

fn sample_request() -> HostInputRequest {
    let question = HostQuestion::new(
        "color",
        "Choose one color",
        vec![
            HostChoice::new("red", "red"),
            HostChoice::new("blue", "blue"),
        ],
        SelectionMode::One,
    )
    .unwrap();
    HostInputRequest::questionnaire("pick", vec![question]).unwrap()
}

#[tokio::test]
async fn unbound_bridge_rejects_child_requests() {
    let bridge = SubagentHostInputBridge::new();
    let error = bridge
        .request(asker(), sample_request(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("interactive parent session"));
}

#[tokio::test]
async fn child_cancellation_ends_a_waiting_request() {
    let bridge = SubagentHostInputBridge::new();
    let receiver = bridge.bind_parent();
    let cancellation = CancellationToken::new();
    let child = tokio::spawn({
        let bridge = bridge.clone();
        let cancellation = cancellation.clone();
        async move {
            bridge
                .request(asker(), sample_request(), &cancellation)
                .await
        }
    });
    // Cancels once the child waits on the parent's answer.
    timeout(TEST_BUDGET, async {
        while receiver.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("request should be queued within TEST_BUDGET (10 s)");
    cancellation.cancel();
    let error = timeout(TEST_BUDGET, child)
        .await
        .expect("child join within TEST_BUDGET (10 s)")
        .expect("child task")
        .unwrap_err();
    assert!(matches!(
        error,
        ChildInputError::Unanswered(rho_sdk::Error::Cancelled)
    ));
}

#[tokio::test]
async fn reports_a_parent_that_stopped_accepting_requests() {
    let bridge = SubagentHostInputBridge::new();
    let receiver = bridge.bind_parent();
    drop(receiver);
    let cancellation = CancellationToken::new();

    let error = timeout(
        TEST_BUDGET,
        bridge.request(asker(), sample_request(), &cancellation),
    )
    .await
    .expect("request timeout within TEST_BUDGET (10 s)")
    .unwrap_err();

    assert!(matches!(
        error,
        ChildInputError::Unanswered(rho_sdk::Error::Interrupted { message, .. })
            if message.contains("stopped accepting delegated questionnaires")
    ));
}

#[tokio::test]
async fn reports_a_queued_request_the_parent_dropped() {
    let bridge = SubagentHostInputBridge::new();
    let receiver = bridge.bind_parent();
    let cancellation = CancellationToken::new();
    let child = tokio::spawn({
        let bridge = bridge.clone();
        async move {
            bridge
                .request(asker(), sample_request(), &cancellation)
                .await
        }
    });

    timeout(TEST_BUDGET, async {
        while receiver.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("request should be queued within TEST_BUDGET (10 s)");
    drop(receiver);

    let error = timeout(TEST_BUDGET, child)
        .await
        .expect("request timeout within TEST_BUDGET (10 s)")
        .expect("request task")
        .unwrap_err();
    assert!(matches!(
        error,
        ChildInputError::Unanswered(rho_sdk::Error::Interrupted { message, .. })
            if message.contains("dropped without a response")
    ));
}

#[tokio::test]
async fn forwards_the_child_identity_to_the_parent() {
    let bridge = SubagentHostInputBridge::new();
    let mut receiver = bridge.bind_parent();
    let request = sample_request();
    let request_id = request.id().clone();
    let cancellation = CancellationToken::new();

    let child = tokio::spawn({
        let bridge = bridge.clone();
        async move { bridge.request(asker(), request, &cancellation).await }
    });

    let pending = timeout(TEST_BUDGET, receiver.recv())
        .await
        .expect("bridge delivery within TEST_BUDGET (10 s)")
        .expect("pending request");
    let super::SubagentHostInputRequest::Question(pending) = pending else {
        panic!("expected a question")
    };
    assert_eq!(
        (&pending.asker, pending.request.id()),
        (&asker(), &request_id)
    );
    pending
        .response
        .send(Ok(HostInputResponse::new().answer("color", ["blue"])))
        .unwrap();

    let response = timeout(TEST_BUDGET, child)
        .await
        .expect("child join within TEST_BUDGET (10 s)")
        .expect("child task")
        .expect("child response");
    assert_eq!(
        response.answers().get("color").map(Vec::as_slice),
        Some(["blue".to_string()].as_slice())
    );
}
