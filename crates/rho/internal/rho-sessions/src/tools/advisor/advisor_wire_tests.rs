//! What two advisor calls of one session send to real provider adapters.

use pretty_assertions::assert_eq;
use rho_providers::{
    providers::{
        builder::{ProviderBuildOptions, ProviderCredential},
        factory::build_sdk_provider_explicit,
        openai::auth::Auth,
        openai_compatible::CompatibleAuth,
    },
    reasoning::ReasoningLevel,
};
use rho_sdk::{
    model::{ContentBlock, Message},
    CancellationToken, ProviderRequestUsageRecording, SessionId,
};
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

use crate::agent::{internal_definition, run_one_shot_with_provider, OneShotAgentRequest};

/// Reads one request's JSON body and refuses it, which ends the call.
async fn take_body(socket: TcpStream) -> Value {
    let mut socket = BufReader::new(socket);
    let mut length = 0;
    loop {
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    socket.read_exact(&mut body).await.unwrap();
    socket
        .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}")
        .await
        .unwrap();
    serde_json::from_slice(&body).unwrap()
}

/// The body of an advisor call that reviews `history`.
async fn sent(
    provider: &str,
    model: &str,
    credential: ProviderCredential,
    session: &SessionId,
    history: &[Message],
) -> Value {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let options = ProviderBuildOptions::new(provider, model, ReasoningLevel::Off)
        .unwrap()
        .endpoint(endpoint.parse().unwrap())
        .unwrap();
    let provider = build_sdk_provider_explicit(options, credential).unwrap();
    let call = run_one_shot_with_provider(
        provider.as_ref(),
        OneShotAgentRequest {
            definition: internal_definition(super::ADVISOR_AGENT_ID),
            usage_purpose: super::USAGE_PURPOSE,
            // Anthropic refuses other levels without a cached model list.
            reasoning: Some(ReasoningLevel::Off),
            input: crate::conversation::pieces(history)
                .into_iter()
                .map(ContentBlock::Text)
                .collect(),
            cancellation: CancellationToken::new(),
            session_id: session,
            workspace_path: std::path::Path::new("/test/workspace"),
        },
        ProviderRequestUsageRecording::default(),
        /*updates*/ None,
    );
    tokio::pin!(call);
    let body = tokio::select! {
        body = async { take_body(listener.accept().await.unwrap().0).await } => body,
        answer = &mut call => panic!("ended before its request was read: {answer:?}"),
    };
    call.await.expect_err("the request was refused");
    body
}

/// A session's history at one advisor call, and at a later one.
fn histories() -> [Vec<Message>; 2] {
    let mut history = vec![
        Message::System("You are a coding agent.".into()),
        Message::user_text("fix the failing test"),
    ];
    let mut work = |steps: std::ops::Range<usize>| {
        for step in steps {
            history.push(Message::assistant_text(format!(
                "step {step}: {}",
                "looking at the code ".repeat(50)
            )));
        }
        history.clone()
    };
    [work(0..30), work(30..50)]
}

/// The user message's blocks, without the cache marks, and where those are.
fn blocks(message: &Value) -> (Vec<Value>, Vec<usize>) {
    let mut blocks = message["content"].as_array().unwrap().clone();
    let marked = blocks
        .iter_mut()
        .enumerate()
        .filter_map(|(index, block)| {
            let mark = block.as_object_mut().unwrap().remove("cache_control");
            mark.map(|_| index)
        })
        .collect();
    (blocks, marked)
}

// Covers: a second advisor call must start with what the first one had cached,
// or the whole conversation is paid for again. Anthropic caches up to a marked
// block and looks for it at most 20 blocks before the next mark.
// Owner: advisor request, on the Anthropic wire
#[tokio::test]
async fn a_second_call_reuses_the_first_ones_blocks_on_anthropic() {
    let session = SessionId::new();
    let mut calls = Vec::new();
    for history in histories() {
        let key = ProviderCredential::OpenAiCompatible(CompatibleAuth::ApiKey("test-key".into()));
        let body = sent("anthropic", "claude-sonnet-4-5", key, &session, &history).await;
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        calls.push((body["system"].clone(), blocks(&messages[0])));
    }
    let (first_system, (first, first_marks)) = &calls[0];
    let (second_system, (second, second_marks)) = &calls[1];

    assert_eq!(first_system, second_system);
    let [cached] = first_marks[..] else {
        panic!("one mark expected: {first_marks:?}");
    };
    // All but the piece that was still growing.
    assert_eq!(cached, first.len() - 2);
    assert_eq!(first[..=cached], second[..=cached]);
    assert!(second_marks.iter().any(|mark| mark - cached < 20));
}

// Covers: as above for OpenAI, which caches whatever a request starts with,
// but only looks where its cache key leads.
// Owner: advisor request, on the OpenAI wire
#[tokio::test]
async fn a_second_call_reuses_the_first_ones_blocks_on_openai() {
    let session = SessionId::new();
    let mut calls = Vec::new();
    for history in histories() {
        let key = ProviderCredential::OpenAi {
            auth: Auth::ApiKey("test-key".into()),
        };
        calls.push(sent("openai", "gpt-5.5", key, &session, &history).await);
    }
    let input = |body: &Value| {
        let user = body["input"].as_array().unwrap().last().unwrap().clone();
        blocks(&user).0
    };
    let (first, second) = (input(&calls[0]), input(&calls[1]));

    assert!(calls[0]["prompt_cache_key"].is_string());
    assert_eq!(calls[0]["prompt_cache_key"], calls[1]["prompt_cache_key"]);
    assert_eq!(calls[0]["instructions"], calls[1]["instructions"]);
    let settled = first.len() - 1;
    assert!(settled > 1);
    assert_eq!(first[..settled], second[..settled]);
}
