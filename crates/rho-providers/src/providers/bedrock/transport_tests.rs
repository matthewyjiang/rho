use std::{sync::Mutex, time::Duration};

use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use super::*;
use crate::{
    auth::aws_cli::{AwsCliOutput, AwsCliRun, ScriptedCli},
    provider_backend::{ContentBlock, ModelResponse},
};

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

/// The head and body of the request on `stream`.
async fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let mut bytes = Vec::new();
    let mut read_more = async |bytes: &mut Vec<u8>| {
        let mut chunk = [0; 4096];
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0, "the request ends early");
        bytes.extend_from_slice(&chunk[..n]);
    };
    let header_end = loop {
        read_more(&mut bytes).await;
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let head = String::from_utf8(bytes[..header_end].to_vec()).unwrap();
    let length: usize = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, value)| value.trim().parse().unwrap());
    while bytes.len() < header_end + length {
        read_more(&mut bytes).await;
    }
    (head, bytes.split_off(header_end))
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
            let (head, body) = read_request(&mut stream).await;
            let header = |name: &str| {
                head.lines().find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case(name)
                        .then(|| value.trim().to_owned())
                })
            };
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
                body: serde_json::from_slice(&body).unwrap(),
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

/// Signs with what an AWS CLI exports: `AKIDTEST`, then `AKIDNEXT`.
fn cli_auth() -> BedrockAuth {
    let ids = Mutex::new(["AKIDTEST", "AKIDNEXT"].into_iter());
    let cli = ScriptedCli(move |_: &AwsCliRun| {
        let printed = json!({
            "Version": 1,
            "AccessKeyId": ids.lock().unwrap().next().unwrap(),
            "SecretAccessKey": "secret",
            "SessionToken": "session-token",
        });
        Ok(AwsCliOutput::new(
            Some(0),
            printed.to_string().into_bytes(),
            b"",
        ))
    });
    BedrockAuth::SigV4(Box::new(AwsCliCredentials::new(
        std::sync::Arc::new(cli),
        AwsEnvironment::default(),
        None,
    )))
}

fn transport(base: Url) -> BedrockTransport {
    let client = crate::reqwest_client_builder().build().unwrap();
    BedrockTransport::at(client, base, "us-west-2", cli_auth())
}

/// The text of a streamed turn, or the HTTP status it failed with.
async fn streamed_text(answer: Result<reqwest::Response, ModelError>) -> Result<String, String> {
    let response = answer.map_err(|error| match error {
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
            .await;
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
            .await;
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

fn unauthorized() -> Reply {
    Reply {
        status: 401,
        headers: vec![],
        body: br#"{"type":"error","error":{"type":"authentication_error"}}"#.to_vec(),
    }
}

// Covers: a request Bedrock refuses is not sent again; after a 401 the
// cached credentials are forgotten, so the next request exports new ones,
// while a 403 (a policy denial) keeps them.
// Owner: Bedrock transport
#[tokio::test]
async fn a_401_forgets_the_credentials_for_the_next_request() {
    let cases = [
        (
            "a 401 exports again next time",
            unauthorized(),
            "http 401",
            ["AKIDTEST", "AKIDNEXT"],
        ),
        (
            "a policy denial keeps the credentials",
            refused("AccessDeniedException"),
            "http 403",
            ["AKIDTEST", "AKIDTEST"],
        ),
    ];
    for (name, first, refusal, signers) in cases {
        let (base, server) = serve(vec![first, sse_reply("hi")]).await;
        let transport = transport(base);
        let mut texts = Vec::new();
        for _ in 0..2 {
            let response = transport
                .messages(br#"{"stream":true}"#.to_vec(), "2023-06-01", None)
                .await;
            texts.push(streamed_text(response).await);
        }
        let key_ids: Vec<String> = server
            .await
            .unwrap()
            .into_iter()
            .map(|seen| {
                let signed_by = seen.signed_by.unwrap_or_default();
                signed_by.split(' ').next().unwrap_or_default().to_owned()
            })
            .collect();
        assert_eq!(
            (texts, key_ids),
            (
                vec![Err(refusal.to_owned()), Ok("hi".to_owned())],
                signers.map(String::from).to_vec()
            ),
            "{name}"
        );
    }
}

// Covers: when Bedrock's answer redirects to another host, neither the
// client that sends turns nor the one that lists models goes there, so that
// host gets no session token and no body, and the redirect is the answer.
// Owner: Bedrock transport
#[tokio::test]
async fn a_redirect_takes_no_credential_or_body_to_another_host() {
    let bedrock = crate::provider::provider_descriptor("aws-bedrock").unwrap();
    let clients = [
        (
            "turns",
            crate::providers::builder::provider_http_client(None, bedrock, None),
        ),
        ("listing", crate::model::provider_models::bedrock::client()),
    ];
    for (name, client) in clients {
        let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let location = format!("http://{}/", other.local_addr().unwrap());
        let (saw, mut leaked) = tokio::sync::mpsc::unbounded_channel();
        let other = tokio::spawn(async move {
            let (mut stream, _) = other.accept().await.unwrap();
            let (head, body) = read_request(&mut stream).await;
            let token = head.to_ascii_lowercase().contains("x-amz-security-token");
            saw.send((token, String::from_utf8(body).unwrap())).unwrap();
            let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            stream.write_all(answer).await.unwrap();
        });
        let (base, server) = serve(vec![Reply {
            status: 307,
            headers: vec![("location", location.leak())],
            body: Vec::new(),
        }])
        .await;
        let response = cli_auth()
            .send(
                &client.unwrap(),
                SignedRequest {
                    method: reqwest::Method::POST,
                    url: &base,
                    headers: &[],
                    body: br#"{"prompt":"private"}"#.to_vec(),
                    region: "us-west-2",
                },
            )
            .await
            .unwrap();
        server.await.unwrap();
        other.abort();
        assert_eq!(
            (leaked.try_recv().ok(), response.status().as_u16()),
            (None, 307),
            "{name}"
        );
    }
}

// Covers: Bedrock may quote the signed request, token included, in a
// refusal, whose body becomes the diagnostic a host logs; a 401 or 403 keeps
// its status alone, signed or sent with a key.
// Owner: Bedrock transport
#[tokio::test]
async fn a_refusal_keeps_only_its_status() {
    let key = || BedrockAuth::select(AwsEnvironment::default(), Some("test-key".into()), None);
    for (status, auth) in [
        (401, cli_auth()),
        (403, cli_auth()),
        (401, key()),
        (403, key()),
    ] {
        let (base, server) = serve(vec![Reply {
            status,
            headers: Vec::new(),
            body: br#"{"message":"x-amz-security-token:hunter2"}"#.to_vec(),
        }])
        .await;
        let client = crate::reqwest_client_builder().build().unwrap();
        let refused = BedrockTransport::at(client, base, "us-west-2", auth)
            .messages(b"{}".to_vec(), "2023-06-01", None)
            .await
            .unwrap_err();
        server.await.unwrap();
        assert!(!format!("{refused:?}").contains("hunter2"), "{refused:?}");
        let reported = crate::providers::sdk_contract::provider_error_from_model_error(refused);
        assert_eq!(
            (
                reported.http_status(),
                reported.message(),
                reported.diagnostic()
            ),
            (Some(status), format!("HTTP {status}").as_str(), None)
        );
    }
}
