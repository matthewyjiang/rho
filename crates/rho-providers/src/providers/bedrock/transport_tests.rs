use std::time::Duration;

use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::*;
use crate::provider_backend::{ContentBlock, ModelResponse};

/// One canned HTTP response.
struct Reply {
    status: u16,
    headers: Vec<(&'static str, &'static str)>,
    body: Vec<u8>,
}

/// What the server saw of one request.
#[derive(Debug, PartialEq)]
struct Seen {
    line: String,
    /// The access key id the request was signed with, and its scope, or
    /// `bearer <key>` for a Bedrock API key.
    signed_by: Option<String>,
    version: Option<String>,
    beta: Option<String>,
    body: serde_json::Value,
}

/// Serves `replies` in order, one per connection, under `http://127.0.0.1:PORT`.
async fn serve(replies: Vec<Reply>) -> (Url, tokio::task::JoinHandle<Vec<Seen>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move {
        let mut seen = Vec::new();
        for reply in replies {
            let (mut stream, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept())
                .await
                .expect("the client sends every expected request")
                .unwrap();
            let mut bytes = Vec::new();
            let header_end = loop {
                let mut chunk = [0; 4096];
                let n = stream.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let head = String::from_utf8(bytes[..header_end].to_vec()).unwrap();
            let header = |name: &str| {
                head.lines().find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case(name)
                        .then(|| value.trim().to_owned())
                })
            };
            let length: usize = header("content-length").map_or(0, |value| value.parse().unwrap());
            while bytes.len() < header_end + length {
                let mut chunk = [0; 4096];
                let n = stream.read(&mut chunk).await.unwrap();
                bytes.extend_from_slice(&chunk[..n]);
            }
            seen.push(Seen {
                line: head.lines().next().unwrap().to_owned(),
                signed_by: header("authorization").and_then(|value| {
                    if let Some(key) = value.strip_prefix("Bearer ") {
                        return Some(format!("bearer {key}"));
                    }
                    let credential = value.strip_prefix("AWS4-HMAC-SHA256 Credential=")?;
                    let (key_id, scope) = credential.split_once('/')?;
                    let (_date, scope) = scope.split_once('/')?;
                    let scope = scope.split(',').next()?;
                    Some(format!("{key_id} {scope}"))
                }),
                version: header("anthropic-version"),
                beta: header("anthropic-beta"),
                body: serde_json::from_slice(&bytes[header_end..]).unwrap(),
            });
            let mut response = format!("HTTP/1.1 {} Test\r\n", reply.status);
            for (name, value) in &reply.headers {
                response.push_str(&format!("{name}: {value}\r\n"));
            }
            response.push_str(&format!(
                "content-length: {}\r\nconnection: close\r\n\r\n",
                reply.body.len()
            ));
            stream.write_all(response.as_bytes()).await.unwrap();
            stream.write_all(&reply.body).await.unwrap();
        }
        seen
    });
    (base, task)
}

fn sse_reply(text: &str) -> Reply {
    let events = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":3,"output_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}),
        json!({"type":"message_stop"}),
    ];
    let body = events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .collect::<String>();
    Reply {
        status: 200,
        headers: vec![("content-type", "text/event-stream")],
        body: body.into_bytes(),
    }
}

fn refused(error_type: &'static str) -> Reply {
    Reply {
        status: 403,
        headers: vec![("x-amzn-errortype", error_type)],
        body: br#"{"message":"refused"}"#.to_vec(),
    }
}

/// A transport whose AWS CLI exports `AKIDTEST`, then `AKIDNEXT`.
fn transport(base: Url) -> BedrockTransport {
    let client = crate::reqwest_client_builder().build().unwrap();
    let credentials = ["AKIDTEST", "AKIDNEXT"]
        .map(|id| AwsCredentials::new(id, "secret", Some("token".into()), None));
    BedrockTransport::at(
        client,
        base,
        "us-west-2",
        BedrockAuth::SigV4(AwsCliCredentials::canned(credentials.into())),
    )
}

/// The text of a streamed turn, or the HTTP status it failed with.
async fn streamed_text(response: reqwest::Response) -> Result<String, String> {
    let response = crate::provider_backend::http_error::error_for_status(response)
        .await
        .map_err(|error| match error {
            ModelError::HttpStatus { status, .. } => format!("http {}", status.as_u16()),
            other => other.to_string(),
        })?;
    let response =
        crate::protocol::anthropic_messages::collect_anthropic_sse_response(response, &mut |_| {
            Ok(())
        })
        .await
        .map_err(|error| error.to_string())?;
    let ModelResponse::Assistant(blocks) = response;
    Ok(blocks
        .into_iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text),
            _ => None,
        })
        .collect())
}

const MESSAGES: &str = "POST /anthropic/v1/messages HTTP/1.1";

#[tokio::test]
async fn sends_the_messages_body_to_the_runtime_signed_for_the_region() {
    let body = json!({
        "model": "global.anthropic.claude-haiku-4-5-20251001-v1:0",
        "stream": true,
        "max_tokens": 5,
        "messages": [{"role": "user", "content": "hi"}]
    });
    for beta in [None, Some("effort-2025-11-24")] {
        let (base, server) = serve(vec![sse_reply("hi")]).await;
        let response = transport(base)
            .messages(serde_json::to_vec(&body).unwrap(), "2023-06-01", beta)
            .await
            .unwrap();
        let text = streamed_text(response).await;
        assert_eq!(
            (text, server.await.unwrap()),
            (
                Ok("hi".to_owned()),
                vec![Seen {
                    line: MESSAGES.into(),
                    signed_by: Some("AKIDTEST us-west-2/bedrock/aws4_request".into()),
                    version: Some("2023-06-01".into()),
                    beta: beta.map(String::from),
                    body: body.clone(),
                }]
            ),
            "{beta:?}"
        );
    }
}

// Covers: a Bedrock API key goes as `Authorization: Bearer <key>` on the
// same Messages request, unsigned, and a refusal is not retried (there are
// no credentials to export again).
// Owner: Bedrock transport
#[tokio::test]
async fn an_api_key_is_sent_as_a_bearer_token_instead_of_signing() {
    let body = json!({"model": "global.anthropic.claude-haiku-5-5", "max_tokens": 5});
    for (reply, expected) in [
        (sse_reply("hi"), Ok("hi".to_owned())),
        (refused("ExpiredTokenException"), Err("http 403".to_owned())),
    ] {
        let (base, server) = serve(vec![reply]).await;
        let client = crate::reqwest_client_builder().build().unwrap();
        let transport = BedrockTransport::at(
            client,
            base,
            "us-west-2",
            BedrockAuth::select(AwsEnvironment::default(), Some("test-key".into()), None),
        );
        let response = transport
            .messages(serde_json::to_vec(&body).unwrap(), "2023-06-01", None)
            .await
            .unwrap();
        let text = streamed_text(response).await;
        let seen = server.await.unwrap();
        assert_eq!(text, expected);
        assert_eq!(
            seen.iter()
                .map(|seen| seen.signed_by.as_deref())
                .collect::<Vec<_>>(),
            [Some("bearer test-key")]
        );
    }
}

#[tokio::test]
async fn exports_credentials_again_once_when_they_are_refused() {
    let cases = [
        (
            "an expired token is replaced and the request sent again",
            vec![refused("ExpiredTokenException"), sse_reply("hi")],
            Ok("hi"),
            vec!["AKIDTEST", "AKIDNEXT"],
        ),
        (
            "a signature refused twice is an error, not a loop",
            vec![
                refused("InvalidSignatureException"),
                refused("InvalidSignatureException"),
            ],
            Err("http 403"),
            vec!["AKIDTEST", "AKIDNEXT"],
        ),
        (
            "a policy denial is not a credentials problem",
            vec![refused("AccessDeniedException")],
            Err("http 403"),
            vec!["AKIDTEST"],
        ),
    ];
    for (name, replies, expected, signers) in cases {
        let (base, server) = serve(replies).await;
        let response = transport(base)
            .messages(br#"{"stream":true}"#.to_vec(), "2023-06-01", None)
            .await
            .unwrap();
        let text = streamed_text(response).await;
        let key_ids: Vec<String> = server
            .await
            .unwrap()
            .into_iter()
            .map(|seen| {
                assert_eq!(seen.line, MESSAGES, "{name}");
                let signed_by = seen.signed_by.unwrap_or_default();
                signed_by.split(' ').next().unwrap_or_default().to_owned()
            })
            .collect();
        assert_eq!(
            (text, key_ids),
            (
                expected.map(String::from).map_err(String::from),
                signers.into_iter().map(String::from).collect::<Vec<_>>()
            ),
            "{name}"
        );
    }
}

#[test]
fn reads_the_region_from_a_configured_endpoint() {
    for (endpoint, region) in [
        (
            "https://bedrock-runtime.us-west-2.example.test",
            Some("us-west-2"),
        ),
        (
            "https://bedrock-runtime-fips.us-east-1.example.test",
            Some("us-east-1"),
        ),
        (
            "https://bedrock-runtime.cn-north-1.example.test.cn",
            Some("cn-north-1"),
        ),
        ("https://gateway.example.test/bedrock", None),
    ] {
        assert_eq!(
            region_from_endpoint(&Url::parse(endpoint).unwrap()).as_deref(),
            region,
            "{endpoint}"
        );
    }
}
