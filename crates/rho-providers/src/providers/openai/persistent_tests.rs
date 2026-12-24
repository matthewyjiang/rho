use super::super::{http_test_support::read_http_request, OpenAiProvider};
use crate::model::{ModelResponse, ToolResult};
use rho_sdk::provider::{provider_event_channel, ModelProvider, ProviderTurnContext};
use tokio::{io::AsyncWriteExt, net::TcpListener};

use std::collections::BTreeSet;

use pretty_assertions::assert_eq;
use rho_sdk::provider::ModelRequestOptions;
use serde_json::{json, Value};

use super::*;
use crate::model::ModelEvent;
use crate::model::{AssistantMessage, Message, ModelRequest, ProviderContextBlock};
use std::time::{Duration, SystemTime};

use super::super::auth::Auth;
use super::super::codex_request::{build_responses_create_body, codex_test_auth, ResponsesProfile};
use super::super::reasoning::OpenAiReasoningProfile;

const ASTRA: &str = "gpt-6.3-astra";

fn profile(auth: &Auth, model: &str) -> ResponsesProfile {
    ResponsesProfile::from_auth(auth, model)
}

fn body(profile: &ResponsesProfile, messages: &[Message], options: ModelRequestOptions) -> Value {
    build_responses_create_body(
        profile,
        &OpenAiReasoningProfile::unknown(),
        ModelRequest {
            messages,
            tools: &[],
            cancellation: Default::default(),
            reasoning_level: Default::default(),
            prompt_cache_key: None,
        },
        &options,
        /*hosted_web_search*/ false,
        &BTreeSet::new(),
    )
    .unwrap()
    .body
    .json()
}

// Covers: a quiet Codex stream must last beyond 120s but not outlive this turn.
// Owner: OpenAI SDK transport
#[tokio::test]
async fn persistent_websocket_uses_only_time_remaining() {
    use futures_util::{SinkExt, StreamExt};
    use tokio::time::{advance, pause};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let session = std::sync::Arc::new(local(&listener, codex_test_auth()));
    let provider = session.clone();
    let options = ModelRequestOptions::default().with_persistent_reasoning();
    let (events, mut rx) = provider_event_channel(16.try_into().unwrap());
    let task = tokio::spawn(async move {
        provider
            .send_turn_stream(
                request(&[Message::user_text("go")]),
                ProviderTurnContext::new(events).with_options(options),
            )
            .await
    });
    let mut socket = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let frame = socket.next().await.unwrap().unwrap().into_text().unwrap();
    let frame: Value = serde_json::from_str(&frame).unwrap();
    assert_eq!(
        frame["reasoning"]["experimental"]["persistent"]["deadline"],
        "24h"
    );
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            json!({"type":"response.output_text.delta","delta":"go"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    rx.recv().await.unwrap();
    pause();
    advance(Duration::from_secs(23 * 3600)).await;
    tokio::task::yield_now().await;
    assert!(!task.is_finished());
    advance(Duration::from_secs(3600)).await;
    let err = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(!err.is_retryable());
    assert_eq!(err.kind(), rho_sdk::ProviderErrorKind::Timeout);
    tokio::time::resume();
    let end = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .expect("expired request left a live socket");
    assert!(!matches!(end, Some(Ok(_))));
    drop(session);
}

fn request(messages: &[Message]) -> ModelRequest<'_> {
    ModelRequest {
        messages,
        tools: &[],
        cancellation: Default::default(),
        reasoning_level: Default::default(),
        prompt_cache_key: None,
    }
}

async fn serve(listener: &TcpListener, events: &[Value]) -> Value {
    let mut stream = listener.accept().await.unwrap().0;
    let raw = String::from_utf8(read_http_request(&mut stream).await).unwrap();
    let (_, data) = raw.split_once("\r\n\r\n").unwrap();
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
        )
        .await
        .unwrap();
    for event in events {
        stream
            .write_all(format!("data: {event}\n\n").as_bytes())
            .await
            .unwrap();
    }
    serde_json::from_str(data).unwrap()
}

fn local(listener: &TcpListener, auth: Auth) -> OpenAiProvider {
    OpenAiProvider::new_with_transport(
        ASTRA.into(),
        auth,
        super::super::provider_client(),
        Some(format!("http://{}", listener.local_addr().unwrap())),
        /*hosted_web_search*/ false,
        BTreeSet::new(),
    )
}

// Covers: storeless continuation needs every native item once, in order, without
// losing phase, re-encoding tool calls or renewing when a tool returns.
// Owner: OpenAI Responses SDK stream to next HTTP request
#[tokio::test]
async fn persistent_sse_replays_native_output_in_order() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = local(&listener, Auth::ApiKey("key".into()));
    let turn = PersistentReasoningTurn::start();
    let cutoff = chrono::Utc::now() + chrono::TimeDelta::hours(1);
    let output = json!([
    {"type":"reasoning_deadline","id":"rd","deadline":cutoff.to_rfc3339()},
    {"type":"reasoning","id":"r","encrypted_content":"sealed","summary":[]},
    {"type":"message","id":"msg","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"looking"}]},
    {"type":"clock_call","id":"cc","call_id":"clock1"},
    {"type":"clock_call_output","id":"co","call_id":"clock1","output":"2026-12-11T20:10:00Z"},
    {"type":"current_time_reminder","id":"ctr","current_time":"2026-12-11T20:11:00Z"},
    {"type":"reasoning_deadline","deadline":cutoff.to_rfc3339(),"reason":"activated"},
    {"type":"reasoning_deadline","deadline":cutoff.to_rfc3339(),"reason":"turn_start"},
    {"type":"function_call","id":"fc","name":"read","arguments":"{ }","call_id":"a"}
    ]);
    let done = json!({"type":"response.output_item.done","output_index":4,"item":output[4]});
    let mut stale = output[0].clone();
    stale["deadline"] = json!((cutoff + chrono::TimeDelta::hours(1)).to_rfc3339());
    let events = [
        json!({"type":"response.output_item.done","output_index":0,"item":stale}),
        done.clone(),
        done,
        json!({"type":"response.completed","response":{"id":"resp","output":output}}),
    ];
    let mut history = vec![Message::user_text("go")];
    let (tx, mut rx) = provider_event_channel(32.try_into().unwrap());
    let mut context = ProviderTurnContext::new(tx).with_persistent_reasoning(turn.clone());
    context.options = ModelRequestOptions::default();
    let (first, response) = tokio::join!(
        serve(&listener, &events),
        provider.send_turn_stream(request(&history), context)
    );
    let ModelResponse::Assistant(content) = response.unwrap();
    let mut context = Vec::new();
    let mut activity = Vec::new();
    while let Some(event) = rx.recv().await {
        match event {
            ModelEvent::ProviderContext {
                kind,
                position,
                replay,
                data,
            } => context.push(ProviderContextBlock {
                identity: provider.identity(),
                kind,
                position,
                replay,
                data,
            }),
            ModelEvent::HostedToolActivity { name, detail } => activity.push((name, detail)),
            _ => {}
        }
    }
    assert_eq!(
        activity,
        [("clock".to_string(), "2026-12-11T20:10:00Z".to_string())]
    );
    assert_eq!(turn.deadline().cutoff(), SystemTime::from(cutoff));
    history.push(Message::assistant(AssistantMessage {
        content,
        provenance: Some(provider.identity()),
        reasoning_summary: None,
        provider_context: context,
    }));
    history.push(Message::ToolResult(ToolResult::succeeded("a", "ok").into()));
    let (tx, _rx) = provider_event_channel(16.try_into().unwrap());
    let events = [json!({"type":"response.completed","response":{"output_text":"done"}})];
    let (next, response) = tokio::join!(
        serve(&listener, &events),
        provider.send_turn_stream(
            request(&history),
            ProviderTurnContext::new(tx).with_persistent_reasoning(turn.clone())
        )
    );
    response.unwrap();
    for body in [&first, &next] {
        assert_eq!(body["store"], false);
        assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
        assert_eq!(
            body["reasoning"],
            json!({"experimental":{"persistent":{"deadline":"24h"}},"summary":"auto"})
        );
        assert_eq!(body["tools"], json!([{"type":"clock"}]));
    }
    let mut expected = first["input"].as_array().unwrap().clone();
    expected.extend(output.as_array().unwrap().clone());
    expected.push(json!({"type":"function_call_output","call_id":"a","output":"ok"}));
    assert_eq!(next["input"], json!(expected));
    let normal = body(
        &profile(&Auth::ApiKey("key".into()), ASTRA),
        &history,
        ModelRequestOptions::default(),
    );
    assert!(normal["reasoning"]["effort"].is_string());
    assert!(normal.get("tools").is_none());
    let foreign = body(
        &profile(&codex_test_auth(), ASTRA),
        &history,
        ModelRequestOptions::default(),
    );
    assert!(foreign["input"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v.get("encrypted_content").is_none() && v.get("deadline").is_none()));
}

// Covers: a stale previous_response_id falls back with the full persistent body;
// cancelling the live SSE attempt releases it without waiting for its deadline.
// Owner: Codex SDK transport
#[tokio::test]
async fn persistent_codex_fallback_keeps_mode_and_cancels() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as Frame;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = local(&listener, codex_test_auth());
    let (events, mut rx) = provider_event_channel(16.try_into().unwrap());
    let turn = PersistentReasoningTurn::start();
    let messages = [Message::user_text("go")];
    let call =
        json!({"type":"function_call","id":"fc","name":"read","arguments":"{}","call_id":"a"});
    let server = async {
        let mut socket = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let _first = socket.next().await.unwrap().unwrap();
        socket
            .send(Frame::Text(
                json!({"type":"response.completed","response":{"id":"resp","output":[call,{"type":"reasoning","id":"rs","encrypted_content":"sealed"}]}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        socket
    };
    let (mut socket, response) = tokio::join!(
        server,
        provider.send_turn_stream(
            request(&messages),
            ProviderTurnContext::new(events).with_persistent_reasoning(turn.clone())
        )
    );
    let ModelResponse::Assistant(content) = response.unwrap();
    let ModelEvent::ProviderContext {
        kind,
        data,
        replay,
        position,
    } = rx.recv().await.unwrap()
    else {
        panic!("missing native call")
    };
    let call_block = ProviderContextBlock {
        identity: provider.identity(),
        kind,
        data,
        replay,
        position,
    };
    let ModelEvent::ProviderContext {
        kind,
        data,
        replay,
        position,
    } = rx.recv().await.unwrap()
    else {
        panic!("missing reasoning")
    };
    let encrypted = ProviderContextBlock {
        identity: provider.identity(),
        kind,
        data,
        replay,
        position,
    };
    let history = [
        Message::user_text("go"),
        Message::assistant(AssistantMessage {
            content,
            provenance: Some(provider.identity()),
            reasoning_summary: None,
            provider_context: vec![call_block, encrypted],
        }),
        Message::ToolResult(ToolResult::succeeded("a", "ok").into()),
    ];
    let foreign = body(
        &profile(&codex_test_auth(), "gpt-6.2-astra"),
        &history,
        ModelRequestOptions::default(),
    );
    assert!(foreign["input"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v.get("encrypted_content").is_none()));
    let (events, mut rx) = provider_event_channel(16.try_into().unwrap());
    let cancellation = rho_sdk::CancellationToken::default();
    let token = cancellation.clone();
    let task = tokio::spawn(async move {
        let mut request = request(&history);
        request.cancellation = token;
        provider
            .send_turn_stream(
                request,
                ProviderTurnContext::new(events).with_persistent_reasoning(turn),
            )
            .await
    });
    let mut frame: Value =
        serde_json::from_str(&socket.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    socket
        .send(Frame::Text(
            json!({"type":"error","code":"previous_response_not_found"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let mut http = listener.accept().await.unwrap().0;
    let raw = String::from_utf8(read_http_request(&mut http).await).unwrap();
    let body: Value = serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
    frame.as_object_mut().unwrap().remove("type");
    assert_eq!(
        frame
            .as_object_mut()
            .unwrap()
            .remove("previous_response_id"),
        Some(json!("resp"))
    );
    assert_eq!(frame["input"].as_array().unwrap().len(), 1);
    assert_eq!(body["input"][1], call);
    assert_eq!(body["input"][3], frame["input"][0]);
    assert!(body.get("previous_response_id").is_none());
    assert_eq!(body["tools"], json!([{"type":"clock"}]));
    assert_eq!(
        body["reasoning"]["experimental"]["persistent"]["deadline"],
        "24h"
    );
    http.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n").await.unwrap();
    rx.recv().await.unwrap();
    cancellation.cancel();
    assert_eq!(
        task.await.unwrap().unwrap_err().kind(),
        rho_sdk::ProviderErrorKind::Interrupted
    );
}
// Covers: a new attempt cannot reset the clock after a tool wait, a retry or
// replacement history. An expired recovery must fail before any network I/O.
// Owner: OpenAI SDK request boundary
#[tokio::test(start_paused = true)]
async fn persistent_expiry_survives_retries_and_reload() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = local(&listener, Auth::ApiKey("key".into()));
    let turn = PersistentReasoningTurn::start();
    let first = turn.deadline();
    turn.shorten_to(SystemTime::now() + Duration::from_secs(600));
    let earlier = turn.deadline();
    turn.shorten_to(first.cutoff());
    tokio::time::advance(Duration::from_secs(600)).await;
    assert_eq!(turn.deadline(), earlier);
    for handle in [
        turn,
        PersistentReasoningTurn::resume(SystemTime::UNIX_EPOCH),
    ] {
        let (tx, _rx) = provider_event_channel(16.try_into().unwrap());
        let err = provider
            .send_turn_stream(
                request(&[Message::user_text("compacted")]),
                ProviderTurnContext::new(tx).with_persistent_reasoning(handle),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind(), rho_sdk::ProviderErrorKind::Timeout);
        assert!(!err.is_retryable());
    }
}
// Covers: a server cutoff arriving midstream must interrupt a quiet read;
// stream activity cannot restart the clock. Ordinary requests keep 120s.
// Owner: OpenAI Responses HTTP transport
#[tokio::test]
async fn persistent_sse_honors_earlier_server_cutoff() {
    for persistent in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = local(&listener, Auth::ApiKey("key".into()));
        let (events, mut rx) = provider_event_channel(16.try_into().unwrap());
        let mut context = ProviderTurnContext::new(events);
        if persistent {
            context = context.with_persistent_reasoning(PersistentReasoningTurn::start());
        }
        let task = tokio::spawn(async move {
            provider
                .send_turn_stream(request(&[Message::user_text("go")]), context)
                .await
        });
        let mut stream = listener.accept().await.unwrap().0;
        read_http_request(&mut stream).await;
        let cutoff = chrono::Utc::now() + chrono::TimeDelta::seconds(600);
        let event = if persistent {
            json!({"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning_deadline","deadline":cutoff.to_rfc3339()}})
        } else {
            json!({"type":"response.output_text.delta","delta":"test"})
        };
        stream.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {event}\n\n").as_bytes()).await.unwrap();
        if persistent {
            stream
                .write_all(
                    b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"busy\"}\n\n",
                )
                .await
                .unwrap();
        }
        rx.recv().await.unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(121)).await;
        if persistent {
            tokio::task::yield_now().await;
            assert!(!task.is_finished());
            tokio::time::advance(Duration::from_secs(480)).await;
        }
        let err = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(err.kind(), rho_sdk::ProviderErrorKind::Timeout);
        assert_eq!(err.is_retryable(), !persistent);
        tokio::time::resume();
    }
}

// Covers: transport EOF is not a successful persistent response. Earlier cutoffs
// in added/repeated items and explicit expiry survive the failed attempt.
// Owner: OpenAI SDK HTTP transport
#[tokio::test]
async fn persistent_failed_attempt_retains_earliest_cutoff() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = local(&listener, Auth::ApiKey("key".into()));
    let messages = [Message::user_text("go")];
    let cutoff = chrono::Utc::now() + chrono::TimeDelta::minutes(10);
    let deadline = |event: &str, hours| json!({"type":event,"output_index":0,"item":{"type":"reasoning_deadline","id":"rd","deadline":(cutoff+chrono::TimeDelta::hours(hours)).to_rfc3339()}});
    let mut observed = Vec::new();
    for events in [
        vec![
            deadline("response.output_item.added", 0),
            json!({"type":"response.output_text.delta","delta":"partial"}),
        ],
        vec![
            deadline("response.output_item.done", 1),
            deadline("response.output_item.done", 0),
        ],
        vec![
            json!({"type":"response.incomplete","response":{"incomplete_details":{"reason":"reasoning_deadline_exceeded"},"usage":{"input_tokens":10,"output_tokens":2},"output":[{"type":"reasoning_deadline","deadline":"2020-01-01T00:00:00Z"}]}}),
        ],
    ] {
        let turn = PersistentReasoningTurn::start();
        let (tx, mut rx) = provider_event_channel(8.try_into().unwrap());
        let (_, response) = tokio::join!(
            serve(&listener, &events),
            provider.send_turn_stream(
                request(&messages),
                ProviderTurnContext::new(tx).with_persistent_reasoning(turn.clone())
            )
        );
        if turn.deadline().remaining().is_zero() {
            let mut billed = Vec::new();
            while let Some(event) = rx.recv().await {
                if let ModelEvent::Usage(usage) = event {
                    billed.push(usage);
                }
            }
            assert_eq!(billed.len(), 1);
        }
        observed.push((
            response.is_err(),
            turn.deadline().cutoff() <= SystemTime::from(cutoff),
            turn.deadline().remaining().is_zero(),
        ));
    }
    assert_eq!(
        observed,
        [(true, true, false), (true, true, false), (true, true, true)]
    );
}
