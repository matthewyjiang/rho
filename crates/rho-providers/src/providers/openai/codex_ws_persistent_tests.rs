use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;

use super::codex_ws_test_support::{body, immediate, tokens};
use super::*;
use crate::model::ProviderReportedErrorKind;

/// Serves one turn that sends `events`, then stays open and silent.
async fn ws_server_sends(events: Vec<Value>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        socket.next().await.unwrap().unwrap();
        for event in events {
            socket
                .send(Message::Text(event.to_string().into()))
                .await
                .unwrap();
        }
        std::future::pending::<()>().await;
    });
    format!("ws://{addr}/responses")
}

// Covers: a persistent turn that runs out of time after streaming its
// deadline fails with the deadline error over the websocket, not as a
// retryable "failed after output" stream
// Owner: codex websocket transport
#[tokio::test]
async fn deadline_exceeded_after_output_fails_as_itself() {
    let url = ws_server_sends(vec![
        json!({"type": "response.output_item.done", "output_index": 0, "item": {
            "type": "reasoning_deadline", "id": "rd_1",
            "deadline": "2026-12-09T14:00:00Z", "reason": "activated",
        }}),
        json!({"type": "response.incomplete", "response": {
            "id": "resp_late", "status": "incomplete",
            "incomplete_details": {"reason": "reasoning_deadline_exceeded"},
            "usage": {"input_tokens": 10, "output_tokens": 2},
        }}),
    ])
    .await;
    let transport = CodexWsTransport::new_with_url(url);
    let mut forward = |_event| Ok(());
    let mut on_event =
        Some(&mut forward as &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send));

    let error = immediate(transport.send_responses_turn(
        body(vec![json!({"role": "user", "content": "go"})]),
        &tokens(),
        &mut on_event,
    ))
    .await
    .unwrap_err();

    assert!(
        matches!(
            &error,
            ModelError::ProviderReported { kind: ProviderReportedErrorKind::InvalidResponse, error_type, .. }
                if error_type == REASONING_DEADLINE_EXCEEDED
        ),
        "{error:?}"
    );
}
