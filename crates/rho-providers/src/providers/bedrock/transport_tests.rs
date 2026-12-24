use std::time::Duration;

use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::*;
use crate::provider_backend::ContentBlock;

/// One canned HTTP response.
struct Reply {
    status: u16,
    headers: Vec<(&'static str, &'static str)>,
    body: Vec<u8>,
}

/// The request line and `authorization` of each request served.
type Seen = Vec<(String, Option<String>)>;

/// Serves `replies` in order, one per connection, under `http://127.0.0.1:PORT`.
async fn serve(replies: Vec<Reply>) -> (Url, tokio::task::JoinHandle<Seen>) {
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
            seen.push((
                head.lines().next().unwrap().to_owned(),
                header("authorization"),
            ));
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

fn stream_reply(events: &[serde_json::Value]) -> Reply {
    let mut body = Vec::new();
    for event in events {
        let bytes = STANDARD.encode(event.to_string());
        body.extend(event_stream::encode(
            &[(":message-type", "event"), (":event-type", "chunk")],
            json!({ "bytes": bytes }).to_string().as_bytes(),
        ));
    }
    Reply {
        status: 200,
        headers: vec![],
        body,
    }
}

fn text_events(text: &str) -> Vec<serde_json::Value> {
    vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":3,"output_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}),
        json!({"type":"message_stop"}),
    ]
}

fn invoke_reply(text: &str) -> Reply {
    Reply {
        status: 200,
        headers: vec![("content-type", "application/json")],
        body: json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "content": [{"type": "text", "text": text}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 3, "output_tokens": 2}
        })
        .to_string()
        .into_bytes(),
    }
}

fn denied(error_type: &'static str) -> Reply {
    Reply {
        status: 403,
        headers: vec![("x-amzn-errortype", error_type)],
        body: br#"{"message":"denied"}"#.to_vec(),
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

/// The text of a turn, or the error kind it failed with.
fn outcome(result: Result<ModelResponse, ModelError>) -> Result<String, String> {
    match result {
        Ok(ModelResponse::Assistant(blocks)) => Ok(blocks
            .into_iter()
            .filter_map(|block| match block {
                ContentBlock::Text(text) => Some(text),
                _ => None,
            })
            .collect()),
        Err(ModelError::HttpStatus { status, .. }) => Err(format!("http {}", status.as_u16())),
        Err(ModelError::ProviderReported {
            kind, error_type, ..
        }) => Err(format!("{error_type} {kind:?}")),
        Err(other) => Err(other.to_string()),
    }
}

async fn turn(transport: &BedrockTransport) -> Result<ModelResponse, ModelError> {
    let model = "us.anthropic.claude-sonnet-4-5-20250929-v1:0";
    let body = invoke_body(
        json!({"model": model, "stream": true, "messages": []}),
        None,
    );
    match transport
        .invoke_stream(model, &body, &mut |_| Ok(()))
        .await?
    {
        Some(response) => Ok(response),
        None => {
            let value = transport.invoke(model, body).await?;
            let response: crate::protocol::anthropic_messages::AnthropicResponse =
                serde_json::from_value(value).unwrap();
            crate::protocol::anthropic_messages::convert_anthropic_response(response)
        }
    }
}

const STREAM: &str = "POST /model/us.anthropic.claude-sonnet-4-5-20250929-v1%3A0/invoke-with-response-stream HTTP/1.1";
const INVOKE: &str = "POST /model/us.anthropic.claude-sonnet-4-5-20250929-v1%3A0/invoke HTTP/1.1";

#[tokio::test]
async fn streams_and_falls_back_to_invoke_only_when_streaming_is_denied() {
    struct Case {
        name: &'static str,
        replies: Vec<Reply>,
        /// Two turns on one transport.
        outcomes: [Result<&'static str, &'static str>; 2],
        requests: Vec<&'static str>,
    }
    let throttled = {
        let mut reply = stream_reply(&text_events("partial")[..2]);
        reply.body.extend(event_stream::encode(
            &[
                (":message-type", "exception"),
                (":exception-type", "throttlingException"),
            ],
            br#"{"message":"slow down"}"#,
        ));
        reply
    };
    let cases = [
        Case {
            name: "streams",
            replies: vec![
                stream_reply(&text_events("hi")),
                stream_reply(&text_events("again")),
            ],
            outcomes: [Ok("hi"), Ok("again")],
            requests: vec![STREAM, STREAM],
        },
        Case {
            name: "denied streaming falls back and stays on invoke",
            replies: vec![
                denied("AccessDeniedException:http://internal.test/"),
                invoke_reply("hi"),
                invoke_reply("again"),
            ],
            outcomes: [Ok("hi"), Ok("again")],
            requests: vec![STREAM, INVOKE, INVOKE],
        },
        Case {
            name: "another 403 is an error",
            replies: vec![
                denied("UnrecognizedClientException"),
                denied("UnrecognizedClientException"),
            ],
            outcomes: [Err("http 403"), Err("http 403")],
            requests: vec![STREAM, STREAM],
        },
        Case {
            name: "a stream exception is reported with its kind",
            replies: vec![throttled, stream_reply(&text_events("hi"))],
            outcomes: [Err("throttlingException RateLimit"), Ok("hi")],
            requests: vec![STREAM, STREAM],
        },
    ];
    for case in cases {
        let (base, server) = serve(case.replies).await;
        let transport = transport(base);
        let first = outcome(turn(&transport).await);
        let second = outcome(turn(&transport).await);
        let seen = server.await.unwrap();
        assert_eq!(
            (
                [first, second],
                seen.iter()
                    .map(|(line, _)| line.as_str())
                    .collect::<Vec<_>>()
            ),
            (
                case.outcomes
                    .map(|outcome| outcome.map(String::from).map_err(String::from)),
                case.requests
            ),
            "{}",
            case.name
        );
        assert!(
            seen.iter()
                .all(
                    |(_, authorization)| authorization.as_deref().is_some_and(|value| value
                        .starts_with("AWS4-HMAC-SHA256 Credential=AKIDTEST/")
                        && value.contains("/us-west-2/bedrock/aws4_request"))
                ),
            "{}: every request is signed for the region",
            case.name
        );
    }
}

#[test]
fn shapes_the_messages_body_for_bedrock() {
    let body = json!({"model": "m", "stream": true, "max_tokens": 5, "messages": []});
    assert_eq!(
        [
            invoke_body(body.clone(), None),
            invoke_body(body, Some("beta-1"))
        ],
        [
            json!({"anthropic_version": "bedrock-2023-05-31", "max_tokens": 5, "messages": []}),
            json!({
                "anthropic_version": "bedrock-2023-05-31",
                "anthropic_beta": ["beta-1"],
                "max_tokens": 5,
                "messages": []
            }),
        ]
    );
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

#[tokio::test]
async fn exports_credentials_again_once_when_they_are_refused() {
    let cases = [
        (
            "an expired token is replaced and the request sent again",
            vec![
                denied("ExpiredTokenException"),
                stream_reply(&text_events("hi")),
            ],
            Ok("hi"),
            ["AKIDTEST", "AKIDNEXT"],
        ),
        (
            "a signature refused twice is an error, not a loop",
            vec![
                denied("InvalidSignatureException"),
                denied("InvalidSignatureException"),
            ],
            Err("http 403"),
            ["AKIDTEST", "AKIDNEXT"],
        ),
    ];
    for (name, replies, expected, signers) in cases {
        let (base, server) = serve(replies).await;
        let result = outcome(turn(&transport(base)).await);
        let seen = server.await.unwrap();
        let key_ids: Vec<&str> = seen
            .iter()
            .map(|(line, authorization)| {
                assert_eq!(line, STREAM, "{name}");
                authorization
                    .as_deref()
                    .and_then(|value| value.strip_prefix("AWS4-HMAC-SHA256 Credential="))
                    .and_then(|value| value.split('/').next())
                    .unwrap_or_default()
            })
            .collect();
        assert_eq!(
            (result, key_ids),
            (
                expected.map(String::from).map_err(String::from),
                signers.to_vec()
            ),
            "{name}"
        );
    }
}
