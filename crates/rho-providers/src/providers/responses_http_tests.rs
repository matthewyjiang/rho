use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
};

use super::super::openai::auth::{Auth, CodexAuthSource};
use super::{
    ResponsesEndpoint, ResponsesFailedAttemptKind, ResponsesHttpAuth, ResponsesHttpTransport,
};
use crate::providers::openai::responses_post;
use crate::{
    credentials::{CodexTokens, MemoryCredentialStore},
    model::ModelError,
    protocol::openai_responses::ResponsesBody,
};

#[derive(Clone, Default)]
struct CapturedRequest {
    path: String,
    headers: String,
}

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
    let mut buf = vec![0; 16_384];
    let mut request = Vec::new();
    loop {
        let bytes = stream.read(&mut buf).await.unwrap();
        if bytes == 0 {
            break;
        }
        request.extend_from_slice(&buf[..bytes]);
        let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let headers = &request[..header_end + 4];
        let headers_text = String::from_utf8_lossy(headers);
        let content_length = headers_text
            .lines()
            .find_map(|line| {
                let lower = line.to_ascii_lowercase();
                lower
                    .strip_prefix("content-length:")
                    .map(|value| value.trim().parse::<usize>().unwrap_or(0))
            })
            .unwrap_or(0);
        if request.len() >= header_end + 4 + content_length {
            break;
        }
    }
    request
}

type TestResponse = Box<dyn Fn(&CapturedRequest) -> (u16, String) + Send>;

/// Serves one scripted response per connection. Every response says
/// `connection: close` because the stream is dropped after one exchange: a
/// keep-alive response would let reqwest pool a socket the server already
/// closed, and the next POST could race that close and fail to send.
async fn spawn_sequential_server(
    responses: Vec<TestResponse>,
) -> (String, Arc<Mutex<Vec<CapturedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let captured = Arc::new(Mutex::new(Vec::new()));
    let server_captured = Arc::clone(&captured);
    tokio::spawn(async move {
        let mut remaining = responses.into_iter();
        while let Ok((mut stream, _)) = listener.accept().await {
            let raw = read_http_request(&mut stream).await;
            let raw = String::from_utf8_lossy(&raw);
            let (headers, _body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_ref(), ""));
            let path = headers
                .lines()
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let captured_request = CapturedRequest {
                path,
                headers: headers.to_string(),
            };
            server_captured.lock().await.push(captured_request.clone());
            let Some(respond) = remaining.next() else {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                    )
                    .await;
                continue;
            };
            let (status, body) = respond(&captured_request);
            let reason = match status {
                200 => "OK",
                401 => "Unauthorized",
                _ => "Error",
            };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    (base, captured)
}

fn transport<'a>(client: &'a reqwest::Client, api_base: &'a str) -> ResponsesHttpTransport<'a> {
    ResponsesHttpTransport::new(client, api_base)
}

fn codex_auth(tokens: CodexTokens) -> Auth {
    Auth::codex(
        tokens,
        CodexAuthSource::Env,
        Arc::new(MemoryCredentialStore::default()),
    )
}

#[tokio::test]
async fn api_key_create_and_compact_send_expected_headers_and_paths() {
    let (base, captured) = spawn_sequential_server(vec![
        Box::new(|_| (200, r#"{"ok":true}"#.into())),
        Box::new(|_| (200, r#"{"ok":true}"#.into())),
    ])
    .await;
    let client = crate::reqwest_client();
    let http = transport(&client, &base);
    let body = ResponsesBody::from(json!({"model":"gpt-5.4","store":false}));

    let create = http
        .post_json(
            &ResponsesHttpAuth::api_key("sk-test"),
            ResponsesEndpoint::Create,
            &body,
            None,
        )
        .await;
    assert!(create.failed_attempts.is_empty());
    assert_eq!(create.response.unwrap().status(), reqwest::StatusCode::OK);

    let compact = http
        .post_json(
            &ResponsesHttpAuth::api_key("sk-test"),
            ResponsesEndpoint::Compact,
            &body,
            None,
        )
        .await;
    assert!(compact.failed_attempts.is_empty());
    assert_eq!(compact.response.unwrap().status(), reqwest::StatusCode::OK);

    let requests = captured.lock().await.clone();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "/responses");
    let create_headers = requests[0].headers.to_ascii_lowercase();
    assert!(create_headers.contains("authorization: bearer sk-test"));
    assert!(create_headers.contains("user-agent: rho"));
    assert!(!create_headers.contains("openai-beta"));

    assert_eq!(requests[1].path, "/responses/compact");
    let compact_headers = requests[1].headers.to_ascii_lowercase();
    assert!(compact_headers.contains("user-agent: rho"));
    assert!(!compact_headers.contains("openai-beta"));
}

// Covers: keyless Responses HTTP must not send Authorization
// Owner: openai responses transport
#[tokio::test]
async fn keyless_create_and_compact_omit_authorization() {
    let (base, captured) = spawn_sequential_server(vec![
        Box::new(|_| (200, r#"{"ok":true}"#.into())),
        Box::new(|_| (200, r#"{"ok":true}"#.into())),
    ])
    .await;
    let client = crate::reqwest_client();
    let http = transport(&client, &base);
    let body = ResponsesBody::from(json!({"model":"gpt-5.4","store":false}));

    let create = http
        .post_json(
            &ResponsesHttpAuth::keyless(),
            ResponsesEndpoint::Create,
            &body,
            None,
        )
        .await;
    assert!(create.failed_attempts.is_empty());
    assert_eq!(create.response.unwrap().status(), reqwest::StatusCode::OK);

    let compact = http
        .post_json(
            &ResponsesHttpAuth::keyless(),
            ResponsesEndpoint::Compact,
            &body,
            None,
        )
        .await;
    assert!(compact.failed_attempts.is_empty());
    assert_eq!(compact.response.unwrap().status(), reqwest::StatusCode::OK);

    let requests = captured.lock().await.clone();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "/responses");
    let create_headers = requests[0].headers.to_ascii_lowercase();
    assert!(create_headers.contains("user-agent: rho"));
    assert!(!create_headers.contains("authorization"));
    assert!(!create_headers.contains("openai-beta"));

    assert_eq!(requests[1].path, "/responses/compact");
    let compact_headers = requests[1].headers.to_ascii_lowercase();
    assert!(compact_headers.contains("user-agent: rho"));
    assert!(!compact_headers.contains("authorization"));
    assert!(!compact_headers.contains("openai-beta"));
}

#[tokio::test]
async fn codex_create_and_compact_send_expected_headers_and_paths() {
    let (base, captured) = spawn_sequential_server(vec![
        Box::new(|_| (200, r#"{"ok":true}"#.into())),
        Box::new(|_| (200, r#"{"ok":true}"#.into())),
    ])
    .await;
    let client = crate::reqwest_client();
    let auth = codex_auth(CodexTokens {
        access_token: "access".into(),
        refresh_token: Some("refresh".into()),
        id_token: None,
        account_id: Some("acct_1".into()),
    });
    let http = transport(&client, &base);
    let refresh_url = format!("{base}/oauth/token");
    let create_body =
        ResponsesBody::from(json!({"model":"gpt-5.4","store":false,"service_tier":"priority"}));
    let compact_body = ResponsesBody::from(json!({"model":"gpt-5.4","store":false}));

    let create = responses_post::post(
        &http,
        &client,
        Some(&auth),
        &refresh_url,
        ResponsesEndpoint::Create,
        &create_body,
        None,
    )
    .await;
    assert!(create.failed_attempts.is_empty());
    assert!(create.response.is_ok());

    let compact = responses_post::post(
        &http,
        &client,
        Some(&auth),
        &refresh_url,
        ResponsesEndpoint::Compact,
        &compact_body,
        None,
    )
    .await;
    assert!(compact.failed_attempts.is_empty());
    assert!(compact.response.is_ok());

    let requests = captured.lock().await.clone();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "/responses");
    assert_eq!(requests[1].path, "/responses/compact");
    for request in &requests {
        let headers = request.headers.to_ascii_lowercase();
        assert!(headers.contains("authorization: bearer access"));
        assert!(headers.contains("user-agent: codex-cli"));
        assert!(headers.contains("originator: codex_cli_rs"));
        assert!(headers.contains("chatgpt-account-id: acct_1"));
        assert!(headers.contains("openai-beta: responses=experimental"));
    }
    assert!(requests[0]
        .headers
        .to_ascii_lowercase()
        .contains("x-codex-routing-hint: model=gpt-5.4;tier=priority"));
    let compact_headers = requests[1].headers.to_ascii_lowercase();
    assert!(compact_headers.contains("x-codex-routing-hint: model=gpt-5.4"));
    assert!(!compact_headers.contains("tier=priority"));
}

#[tokio::test]
async fn codex_compact_401_refresh_reports_auth_failed_attempt_and_retries() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let captured = Arc::new(Mutex::new(Vec::new()));
    let server_captured = Arc::clone(&captured);
    let compact_hits = Arc::new(AtomicUsize::new(0));
    let server_compact_hits = Arc::clone(&compact_hits);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let raw = read_http_request(&mut stream).await;
            let raw = String::from_utf8_lossy(&raw);
            let (headers, _body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_ref(), ""));
            let path = headers
                .lines()
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            server_captured.lock().await.push(CapturedRequest {
                path: path.clone(),
                headers: headers.to_string(),
            });
            let response = if path.contains("oauth/token") {
                let body = r#"{"access_token":"access-2","refresh_token":"refresh-2"}"#;
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                )
            } else {
                let n = server_compact_hits.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    "HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n".into()
                } else {
                    let body = r#"{"ok":true}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    )
                }
            };
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });

    let client = crate::reqwest_client();
    let auth = codex_auth(CodexTokens {
        access_token: "access".into(),
        refresh_token: Some("refresh".into()),
        id_token: None,
        account_id: Some("acct_1".into()),
    });
    let refresh_url = format!("{base}/oauth/token");
    let http = transport(&client, &base);

    let result = responses_post::post(
        &http,
        &client,
        Some(&auth),
        &refresh_url,
        ResponsesEndpoint::Compact,
        &ResponsesBody::from(json!({"model":"gpt-5.4","store":false})),
        None,
    )
    .await;
    assert_eq!(result.response.unwrap().status(), reqwest::StatusCode::OK);
    assert_eq!(result.failed_attempts.len(), 1);
    assert_eq!(
        result.failed_attempts[0].kind,
        ResponsesFailedAttemptKind::Authentication
    );

    let requests = captured.lock().await.clone();
    assert!(requests
        .iter()
        .any(|request| request.path == "/responses/compact"));
    assert!(requests
        .iter()
        .any(|request| request.path.contains("oauth/token")));
    let compact_requests: Vec<_> = requests
        .iter()
        .filter(|request| request.path == "/responses/compact")
        .collect();
    assert_eq!(compact_requests.len(), 2);
    for request in &compact_requests {
        let headers = request.headers.to_ascii_lowercase();
        assert!(headers.contains("x-codex-routing-hint: model=gpt-5.4"));
        assert!(!headers.contains("tier=priority"));
        assert!(headers.contains("openai-beta: responses=experimental"));
    }
    assert!(compact_requests[1]
        .headers
        .to_ascii_lowercase()
        .contains("authorization: bearer access-2"));
}

#[tokio::test]
async fn cancellation_during_send_returns_interrupted() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let accepted = Arc::new(tokio::sync::Notify::new());
    let server_accepted = Arc::clone(&accepted);
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        server_accepted.notify_one();
        // Hold the accepted connection open until the client cancels.
        std::future::pending::<()>().await;
    });

    let client = crate::reqwest_client();
    let http = transport(&client, &base);
    let cancellation = rho_sdk::CancellationToken::new();
    let cancel = cancellation.clone();
    let body = ResponsesBody::from(json!({"model":"gpt-5.4"}));
    let auth = ResponsesHttpAuth::api_key("sk-test");
    let post = http.post_json(&auth, ResponsesEndpoint::Create, &body, Some(&cancellation));
    let cancel_task = async move {
        accepted.notified().await;
        cancel.cancel();
    };
    let (result, ()) = tokio::join!(post, cancel_task);
    assert!(matches!(result.response, Err(ModelError::Interrupted)));
    assert!(result.failed_attempts.is_empty());
}

#[tokio::test]
async fn cancellation_during_refresh_returns_interrupted() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let refresh_started = Arc::new(tokio::sync::Notify::new());
    let server_refresh_started = Arc::clone(&refresh_started);
    tokio::spawn(async move {
        // First compact => 401.
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        let _ = stream
            .write_all(
                b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            )
            .await;
        let _ = stream.shutdown().await;

        // Refresh request hangs until cancelled.
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        server_refresh_started.notify_one();
        // Keep the socket open until the client drops the refresh future.
        let mut buf = [0u8; 64];
        let _ = stream.read(&mut buf).await;
    });

    let client = crate::reqwest_client_builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let auth = codex_auth(CodexTokens {
        access_token: "access".into(),
        refresh_token: Some("refresh".into()),
        id_token: None,
        account_id: None,
    });
    let refresh_url = format!("{base}/oauth/token");
    let http = transport(&client, &base);
    let cancellation = rho_sdk::CancellationToken::new();
    let cancel = cancellation.clone();
    let body = ResponsesBody::from(json!({"model":"gpt-5.4"}));
    let post = responses_post::post(
        &http,
        &client,
        Some(&auth),
        &refresh_url,
        ResponsesEndpoint::Compact,
        &body,
        Some(&cancellation),
    );
    let cancel_task = async move {
        refresh_started.notified().await;
        cancel.cancel();
    };
    let (result, ()) = tokio::join!(post, cancel_task);
    assert!(matches!(result.response, Err(ModelError::Interrupted)));
    assert_eq!(result.failed_attempts.len(), 1);
    assert_eq!(
        result.failed_attempts[0].kind,
        ResponsesFailedAttemptKind::Authentication
    );
}

#[tokio::test]
async fn refresh_failure_retains_authentication_failed_attempt() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        // First compact => 401.
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        let _ = stream
            .write_all(
                b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            )
            .await;
        let _ = stream.shutdown().await;

        // Refresh fails permanently.
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await;
        let _ = stream
            .write_all(
                b"HTTP/1.1 500 Internal Server Error\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
            )
            .await;
        let _ = stream.shutdown().await;
    });

    let client = crate::reqwest_client();
    let auth = codex_auth(CodexTokens {
        access_token: "access".into(),
        refresh_token: Some("refresh".into()),
        id_token: None,
        account_id: None,
    });
    let refresh_url = format!("{base}/oauth/token");
    let http = transport(&client, &base);

    let result = responses_post::post(
        &http,
        &client,
        Some(&auth),
        &refresh_url,
        ResponsesEndpoint::Compact,
        &ResponsesBody::from(json!({"model":"gpt-5.4"})),
        None,
    )
    .await;
    assert!(result.response.is_err());
    assert_eq!(result.failed_attempts.len(), 1);
    assert_eq!(
        result.failed_attempts[0].kind,
        ResponsesFailedAttemptKind::Authentication
    );
}

#[tokio::test]
async fn retry_send_failure_retains_authentication_failed_attempt() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let compact_hits = Arc::new(AtomicUsize::new(0));
    let server_compact_hits = Arc::clone(&compact_hits);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let raw = read_http_request(&mut stream).await;
            let raw = String::from_utf8_lossy(&raw);
            let (headers, _body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_ref(), ""));
            let path = headers
                .lines()
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let response = if path.contains("oauth/token") {
                let body = r#"{"access_token":"access-2","refresh_token":"refresh-2"}"#;
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
            } else {
                let n = server_compact_hits.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    "HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        .into()
                } else {
                    // Drop the connection so the retry send fails before a response.
                    let _ = stream.shutdown().await;
                    continue;
                }
            };
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });

    let client = crate::reqwest_client();
    let auth = codex_auth(CodexTokens {
        access_token: "access".into(),
        refresh_token: Some("refresh".into()),
        id_token: None,
        account_id: None,
    });
    let refresh_url = format!("{base}/oauth/token");
    let http = transport(&client, &base);

    let result = responses_post::post(
        &http,
        &client,
        Some(&auth),
        &refresh_url,
        ResponsesEndpoint::Compact,
        &ResponsesBody::from(json!({"model":"gpt-5.4"})),
        None,
    )
    .await;
    assert!(result.response.is_err());
    assert_eq!(result.failed_attempts.len(), 1);
    assert_eq!(
        result.failed_attempts[0].kind,
        ResponsesFailedAttemptKind::Authentication
    );
}

#[tokio::test]
async fn xai_create_and_compact_send_expected_headers_and_paths() {
    let (base, captured) = spawn_sequential_server(vec![
        Box::new(|_| (200, r#"{"ok":true}"#.into())),
        Box::new(|_| (200, r#"{"ok":true}"#.into())),
    ])
    .await;
    let client = crate::reqwest_client();
    let http = transport(&client, &base);
    let body = ResponsesBody::from(json!({"model":"grok-4.5"}));
    let auth = ResponsesHttpAuth::bearer("xai-token", crate::rho_user_agent());

    let create = http
        .post_json(&auth, ResponsesEndpoint::Create, &body, None)
        .await;
    assert!(create.failed_attempts.is_empty());
    assert_eq!(create.response.unwrap().status(), reqwest::StatusCode::OK);

    let compact = http
        .post_json(&auth, ResponsesEndpoint::Compact, &body, None)
        .await;
    assert!(compact.failed_attempts.is_empty());
    assert_eq!(compact.response.unwrap().status(), reqwest::StatusCode::OK);

    let requests = captured.lock().await.clone();
    assert_eq!(requests.len(), 2);
    let expected_ua = crate::rho_user_agent().to_ascii_lowercase();
    for (request, expected_path) in requests.iter().zip(["/responses", "/responses/compact"]) {
        assert_eq!(request.path, expected_path);
        let headers = request.headers.to_ascii_lowercase();
        assert!(headers.contains("authorization: bearer xai-token"));
        assert!(headers.contains(&format!("user-agent: {expected_ua}")));
        assert!(!headers.contains("openai-beta"));
        assert!(!headers.contains("originator"));
    }
}

#[derive(Clone, Copy)]
enum RefreshHookOutcome {
    Retry,
    Decline,
    Fail,
}

// Covers: 401 refresh hook must distinguish retry / final 401 / refresh error
// Owner: providers responses transport
#[tokio::test]
async fn refresh_hook_accounts_for_401_outcomes() {
    for outcome in [
        RefreshHookOutcome::Retry,
        RefreshHookOutcome::Decline,
        RefreshHookOutcome::Fail,
    ] {
        let (base, captured) = spawn_sequential_server(vec![
            Box::new(|_| (401, String::new())),
            Box::new(|_| (200, r#"{"ok":true}"#.into())),
        ])
        .await;
        let client = crate::reqwest_client();
        let http = transport(&client, &base);
        let auth = ResponsesHttpAuth::bearer("token-1", crate::rho_user_agent());
        let result = http
            .post_json_refreshing(
                &auth,
                || async move {
                    match outcome {
                        RefreshHookOutcome::Retry => Ok(Some(ResponsesHttpAuth::bearer(
                            "token-2",
                            crate::rho_user_agent(),
                        ))),
                        RefreshHookOutcome::Decline => Ok(None),
                        RefreshHookOutcome::Fail => {
                            Err(ModelError::InvalidResponse("xai refresh failed".into()))
                        }
                    }
                },
                || Ok(()),
                ResponsesEndpoint::Create,
                &ResponsesBody::from(json!({"model":"grok-4.5"})),
                None,
            )
            .await;
        let requests = captured.lock().await.clone();
        match outcome {
            RefreshHookOutcome::Retry => {
                assert_eq!(result.response.unwrap().status(), reqwest::StatusCode::OK);
                assert_eq!(result.failed_attempts.len(), 1);
                assert_eq!(requests.len(), 2);
                assert!(requests[1]
                    .headers
                    .to_ascii_lowercase()
                    .contains("authorization: bearer token-2"));
            }
            RefreshHookOutcome::Decline => {
                assert_eq!(
                    result.response.unwrap().status(),
                    reqwest::StatusCode::UNAUTHORIZED
                );
                assert!(result.failed_attempts.is_empty());
                assert_eq!(requests.len(), 1);
            }
            RefreshHookOutcome::Fail => {
                assert!(result.response.is_err());
                assert_eq!(result.failed_attempts.len(), 1);
                assert_eq!(
                    result.failed_attempts[0].kind,
                    ResponsesFailedAttemptKind::Authentication
                );
                assert_eq!(requests.len(), 1);
            }
        }
    }
}

// Covers: RequestAttemptFailed must fire before the refresh retry POST
// Owner: providers responses transport
#[tokio::test]
async fn refresh_retry_notifies_before_second_post() {
    let (base, captured) = spawn_sequential_server(vec![
        Box::new(|_| (401, String::new())),
        Box::new(|_| (200, r#"{"ok":true}"#.into())),
    ])
    .await;
    let client = crate::reqwest_client();
    let http = transport(&client, &base);
    let auth = ResponsesHttpAuth::bearer("token-1", crate::rho_user_agent());
    let noticed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let noticed_at_retry = Arc::clone(&noticed);
    let captured_at_retry = Arc::clone(&captured);
    let result = http
        .post_json_refreshing(
            &auth,
            || async {
                Ok(Some(ResponsesHttpAuth::bearer(
                    "token-2",
                    crate::rho_user_agent(),
                )))
            },
            || {
                noticed_at_retry.fetch_add(1, Ordering::SeqCst);
                let seen = captured_at_retry
                    .try_lock()
                    .expect("first request must be finished before retry notice");
                assert_eq!(
                    seen.len(),
                    1,
                    "retry POST must not start before the attempt event"
                );
                Ok(())
            },
            ResponsesEndpoint::Create,
            &ResponsesBody::from(json!({"model":"grok-4.5"})),
            None,
        )
        .await;
    assert_eq!(result.response.unwrap().status(), reqwest::StatusCode::OK);
    assert_eq!(noticed.load(Ordering::SeqCst), 1);
    assert_eq!(captured.lock().await.len(), 2);
}

// Covers: before_retry error must skip the refresh retry POST
// Owner: providers responses transport
#[tokio::test]
async fn refresh_retry_notice_error_skips_second_post() {
    let (base, captured) = spawn_sequential_server(vec![
        Box::new(|_| (401, String::new())),
        Box::new(|_| (200, r#"{"ok":true}"#.into())),
    ])
    .await;
    let client = crate::reqwest_client();
    let http = transport(&client, &base);
    let auth = ResponsesHttpAuth::bearer("token-1", crate::rho_user_agent());
    let result = http
        .post_json_refreshing(
            &auth,
            || async {
                Ok(Some(ResponsesHttpAuth::bearer(
                    "token-2",
                    crate::rho_user_agent(),
                )))
            },
            || Err(ModelError::Interrupted),
            ResponsesEndpoint::Create,
            &ResponsesBody::from(json!({"model":"grok-4.5"})),
            None,
        )
        .await;
    assert!(matches!(result.response, Err(ModelError::Interrupted)));
    assert_eq!(result.failed_attempts.len(), 1);
    assert_eq!(captured.lock().await.len(), 1);
}
