use std::{
    future::Future,
    num::NonZeroUsize,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{Message, ModelRequest},
    provider::{provider_event_channel, ModelProvider, ProviderTurnContext},
};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
};
use url::Url;

use super::{
    tests::read_complete_http_request, ProviderBuildOptions, ProviderBuilder, ProviderCredential,
};
use crate::{
    auth::credential_command::{
        credential_command, register_credential_command, CredentialCommand,
    },
    provider::{CustomHostAuth, CustomProviderSpec, OpenAiCompatibleApi},
    providers::openai_compatible::CompatibleAuth,
    reasoning::ReasoningLevel,
};

/// Prints `token-1`, `token-2`, … one per run.
struct Numbered {
    key: Vec<String>,
    runs: AtomicUsize,
}

impl CredentialCommand for Numbered {
    fn key(&self) -> &[String] {
        &self.key
    }

    fn run(&self) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        let run = self.runs.fetch_add(1, Ordering::SeqCst) + 1;
        Box::pin(async move { Ok(format!(r#"{{"token": "token-{run}"}}"#).into_bytes()) })
    }
}

/// A `composer` host on `api` whose credential is a fresh [`Numbered`].
fn command_host(
    api: OpenAiCompatibleApi,
    endpoint: Url,
) -> (Arc<Numbered>, Arc<dyn ModelProvider>) {
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
    crate::provider::install_custom_openai_compatible_providers([CustomProviderSpec::new(
        "composer", None,
    )
    .with_api(api)
    .with_auth(CustomHostAuth::Command)])
    .unwrap();
    let command = Arc::new(Numbered {
        key: vec!["numbered".to_owned()],
        runs: AtomicUsize::new(0),
    });
    // Each case's endpoint is new, so no earlier case's credential is kept.
    register_credential_command("composer", endpoint.as_str(), command.clone());
    let provider = ProviderBuilder::new(
        ProviderBuildOptions::new("composer", "local-model", ReasoningLevel::Off)
            .unwrap()
            .with_auth("composer-command")
            .unwrap()
            .endpoint(endpoint)
            .unwrap(),
        ProviderCredential::OpenAiCompatible(CompatibleAuth::Command(
            credential_command("composer").unwrap(),
        )),
    )
    .build()
    .unwrap();
    (command, provider)
}

async fn send_one_turn(provider: &dyn ModelProvider) -> bool {
    let messages = [Message::user_text("hello")];
    let (sender, _receiver) = provider_event_channel(NonZeroUsize::MIN);
    provider
        .send_turn_stream(
            ModelRequest {
                messages: &messages,
                tools: &[],
                cancellation: Default::default(),
                reasoning_level: ReasoningLevel::Off,
                prompt_cache_key: None,
            },
            ProviderTurnContext::new(sender),
        )
        .await
        .is_ok()
}

/// Reads one request and answers `status` with `extra` headers; returns the
/// request line and its `Authorization`.
async fn answer(stream: &mut TcpStream, status: &str, extra: &str) -> (String, Option<String>) {
    let raw = read_complete_http_request(stream).await;
    let head = String::from_utf8_lossy(&raw).into_owned();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or_default().to_owned();
    let authorization = lines.find_map(|line| {
        line.split_once(':')
            .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
            .map(|(_, value)| value.trim().to_owned())
    });
    let response =
        format!("HTTP/1.1 {status}\r\n{extra}content-length: 0\r\nconnection: close\r\n\r\n");
    stream.write_all(response.as_bytes()).await.unwrap();
    (request_line, authorization)
}

// Covers: a custom host's credential command must reach the wire on each API
// a custom host speaks, run once more when the host answers 401, and never
// go along on a redirect to another host.
// Owner: provider builder (client policy and credential) through the SDK
// streaming API and HTTP wire.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn command_credentials_refresh_on_401_and_stay_on_their_host() {
    let _lock = crate::provider::custom_provider_registry_test_lock();
    for (api, path) in [
        (OpenAiCompatibleApi::Responses, "/responses"),
        (OpenAiCompatibleApi::ChatCompletions, "/chat/completions"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let (command, provider) = command_host(api, endpoint);
        let server = async {
            let (mut refused, _) = listener.accept().await.unwrap();
            let first = answer(&mut refused, "401 Unauthorized", "").await;
            let (mut retried, _) = listener.accept().await.unwrap();
            // Stop at the HTTP boundary: response parsing is not under test.
            let second = answer(&mut retried, "400 Bad Request", "").await;
            vec![first, second]
        };
        let (_, requests) = tokio::join!(send_one_turn(provider.as_ref()), server);
        let request_line = format!("POST {path} HTTP/1.1");
        assert_eq!(
            requests,
            vec![
                (request_line.clone(), Some("Bearer token-1".to_owned())),
                (request_line, Some("Bearer token-2".to_owned())),
            ],
            "{path}"
        );
        assert_eq!(command.runs.load(Ordering::SeqCst), 2, "{path}");
    }

    for api in [
        OpenAiCompatibleApi::Responses,
        OpenAiCompatibleApi::ChatCompletions,
    ] {
        let configured = TcpListener::bind("127.0.0.1:0").await.unwrap();
        // Another host on this machine: `localhost` rather than 127.0.0.1.
        let elsewhere = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Url::parse(&format!("http://{}", configured.local_addr().unwrap())).unwrap();
        let location = format!(
            "location: http://localhost:{}/v1\r\n",
            elsewhere.local_addr().unwrap().port()
        );
        let (_, provider) = command_host(api, endpoint);
        let (reached, mut reached_elsewhere) = tokio::sync::oneshot::channel();
        let other_host = tokio::spawn(async move {
            let (mut stream, _) = elsewhere.accept().await.unwrap();
            let head = String::from_utf8_lossy(&read_complete_http_request(&mut stream).await)
                .to_ascii_lowercase();
            reached
                .send(head.lines().any(|line| line.starts_with("authorization:")))
                .unwrap();
            let refused =
                "HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            stream.write_all(refused.as_bytes()).await.unwrap();
        });
        let server = async {
            let (mut stream, _) = configured.accept().await.unwrap();
            answer(&mut stream, "307 Temporary Redirect", &location).await;
        };
        tokio::join!(send_one_turn(provider.as_ref()), server);
        other_host.abort();
        // A followed redirect ends the turn only once the other host has
        // answered, which it does after saying what it was sent.
        if let Ok(carried) = reached_elsewhere.try_recv() {
            assert!(!carried, "{api:?} carried the token to another host");
        }
    }
    crate::provider::reset_custom_openai_compatible_providers_for_tests();
}
