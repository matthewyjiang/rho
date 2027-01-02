use std::{
    num::NonZeroUsize,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

use pretty_assertions::assert_eq;
use reqwest::StatusCode;
use rho_sdk::{
    model::{
        ContentBlock, Message, ModelEvent, ModelIdentity, ModelRequest, ModelResponse, ModelUsage,
    },
    provider::{
        provider_event_channel, ModelProvider as SdkModelProvider, ModelRequestOptions,
        ProviderTurnContext,
    },
    CancellationToken, ProviderErrorKind, ReasoningLevel,
};

use super::{callback_event_sink, provider_error_from_model_error, CallbackEventKind};
use crate::model::{ModelError, ProviderReportedErrorKind};

#[derive(Clone)]
struct FakeProvider {
    identity: ModelIdentity,
    calls: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    response: ModelResponse,
}

#[derive(Clone, Debug, PartialEq)]
struct RecordedRequest {
    messages: Vec<Message>,
    reasoning_level: ReasoningLevel,
    prompt_cache_key: Option<String>,
}

impl FakeProvider {
    fn new(response: ModelResponse) -> Self {
        Self {
            identity: ModelIdentity::new("fake", "test", "model"),
            calls: Arc::new(AtomicUsize::new(0)),
            requests: Arc::new(Mutex::new(Vec::new())),
            response,
        }
    }

    fn model_identity(&self) -> ModelIdentity {
        self.identity.clone()
    }

    async fn complete_turn(&self, request: ModelRequest<'_>) -> Result<ModelResponse, ModelError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(RecordedRequest {
                messages: request.messages.to_vec(),
                reasoning_level: request.reasoning_level,
                prompt_cache_key: request.prompt_cache_key.map(str::to_owned),
            });
        if request.cancellation.is_cancelled() {
            return Err(ModelError::Interrupted);
        }
        Ok(self.response.clone())
    }

    async fn stream_turn(
        &self,
        request: ModelRequest<'_>,
        on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
        _on_request_event: &mut (dyn FnMut(rho_sdk::provider::ProviderRequestEvent) -> Result<(), ModelError>
                  + Send),
    ) -> Result<ModelResponse, ModelError> {
        let response = self.complete_turn(request).await?;
        let ModelResponse::Assistant(blocks) = &response;
        for block in blocks {
            if let ContentBlock::Text(text) = block {
                on_event(ModelEvent::OutputDelta(text.clone()))?;
            }
        }
        Ok(response)
    }
}

crate::impl_sdk_model_provider!(FakeProvider);

/// Fake provider whose `native_compact_turn` returns bare `CompactionOutput`.
/// Compiles against the macro dual-return path (`response.into()`).
#[derive(Clone)]
struct FakeNativeCompactProvider {
    identity: ModelIdentity,
    response: ModelResponse,
    compact_messages: Vec<Message>,
}

impl FakeNativeCompactProvider {
    fn new(response: ModelResponse, compact_messages: Vec<Message>) -> Self {
        Self {
            identity: ModelIdentity::new("fake", "test", "native-compact"),
            response,
            compact_messages,
        }
    }

    fn model_identity(&self) -> ModelIdentity {
        self.identity.clone()
    }

    async fn complete_turn(&self, request: ModelRequest<'_>) -> Result<ModelResponse, ModelError> {
        if request.cancellation.is_cancelled() {
            return Err(ModelError::Interrupted);
        }
        Ok(self.response.clone())
    }

    async fn stream_turn(
        &self,
        request: ModelRequest<'_>,
        on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
        _on_request_event: &mut (dyn FnMut(rho_sdk::provider::ProviderRequestEvent) -> Result<(), ModelError>
                  + Send),
    ) -> Result<ModelResponse, ModelError> {
        let response = self.complete_turn(request).await?;
        let ModelResponse::Assistant(blocks) = &response;
        for block in blocks {
            if let ContentBlock::Text(text) = block {
                on_event(ModelEvent::OutputDelta(text.clone()))?;
            }
        }
        Ok(response)
    }

    fn native_compact_available(&self) -> bool {
        true
    }

    async fn native_compact_turn(
        &self,
        request: ModelRequest<'_>,
    ) -> Result<rho_sdk::CompactionOutput, ModelError> {
        if request.cancellation.is_cancelled() {
            return Err(ModelError::Interrupted);
        }
        rho_sdk::CompactionOutput::new(self.compact_messages.clone())
            .map_err(|error| ModelError::InvalidResponse(error.to_string()))
    }
}

crate::impl_sdk_model_provider!(FakeNativeCompactProvider, native_compact);

/// Emits one event per await so bridge backpressure can stall further progress.
#[derive(Clone)]
struct YieldingProvider {
    identity: ModelIdentity,
    deltas: Vec<String>,
    emitted: Arc<AtomicUsize>,
}

impl YieldingProvider {
    fn new(deltas: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            identity: ModelIdentity::new("fake", "test", "yielding"),
            deltas: deltas.into_iter().map(Into::into).collect(),
            emitted: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn model_identity(&self) -> ModelIdentity {
        self.identity.clone()
    }

    async fn complete_turn(&self, request: ModelRequest<'_>) -> Result<ModelResponse, ModelError> {
        if request.cancellation.is_cancelled() {
            return Err(ModelError::Interrupted);
        }
        Ok(ModelResponse::Assistant(
            self.deltas
                .iter()
                .map(|delta| ContentBlock::Text(delta.clone()))
                .collect(),
        ))
    }

    async fn stream_turn(
        &self,
        request: ModelRequest<'_>,
        on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
        _on_request_event: &mut (dyn FnMut(rho_sdk::provider::ProviderRequestEvent) -> Result<(), ModelError>
                  + Send),
    ) -> Result<ModelResponse, ModelError> {
        if request.cancellation.is_cancelled() {
            return Err(ModelError::Interrupted);
        }
        for delta in &self.deltas {
            if request.cancellation.is_cancelled() {
                return Err(ModelError::Interrupted);
            }
            on_event(ModelEvent::OutputDelta(delta.clone()))?;
            self.emitted.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
        }
        self.complete_turn(request).await
    }
}

crate::impl_sdk_model_provider!(YieldingProvider);

#[derive(Clone)]
struct CancellingUsageProvider;

impl CancellingUsageProvider {
    fn model_identity(&self) -> ModelIdentity {
        ModelIdentity::new("fake", "test", "cancelling-usage")
    }

    async fn complete_turn(&self, _request: ModelRequest<'_>) -> Result<ModelResponse, ModelError> {
        unreachable!("test uses streaming")
    }

    async fn stream_turn(
        &self,
        request: ModelRequest<'_>,
        on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
        on_request_event: &mut (dyn FnMut(rho_sdk::provider::ProviderRequestEvent) -> Result<(), ModelError>
                  + Send),
    ) -> Result<ModelResponse, ModelError> {
        on_request_event(
            rho_sdk::provider::ProviderRequestEvent::RequestAttemptFailed {
                kind: ProviderErrorKind::Unavailable,
                usage: ModelUsage::default(),
            },
        )?;
        on_event(ModelEvent::Usage(ModelUsage {
            output_tokens: Some(7),
            ..ModelUsage::default()
        }))?;
        request.cancellation.cancel();
        std::future::pending().await
    }
}

crate::impl_sdk_model_provider!(CancellingUsageProvider);

/// Transport whose completion never resolves, so only the adapter can end the
/// turn.
#[derive(Clone)]
struct HangingProvider;

impl HangingProvider {
    fn model_identity(&self) -> ModelIdentity {
        ModelIdentity::new("fake", "test", "hanging")
    }

    async fn complete_turn(&self, _request: ModelRequest<'_>) -> Result<ModelResponse, ModelError> {
        std::future::pending().await
    }

    async fn stream_turn(
        &self,
        _request: ModelRequest<'_>,
        _on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
        _on_request_event: &mut (dyn FnMut(rho_sdk::provider::ProviderRequestEvent) -> Result<(), ModelError>
                  + Send),
    ) -> Result<ModelResponse, ModelError> {
        std::future::pending().await
    }
}

crate::impl_sdk_model_provider!(HangingProvider);

fn request<'a>(
    messages: &'a [Message],
    cancellation: CancellationToken,
    reasoning_level: ReasoningLevel,
) -> ModelRequest<'a> {
    ModelRequest {
        messages,
        tools: &[],
        cancellation,
        reasoning_level,
        prompt_cache_key: Some("session-1"),
    }
}

#[test]
fn callback_sink_timestamps_events_at_the_callback_boundary() {
    let cancellation = CancellationToken::new();
    let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
    let notify = Arc::new(tokio::sync::Notify::new());
    let mut sink = callback_event_sink(cancellation, Arc::clone(&pending), notify);
    let before = std::time::Instant::now();

    sink(ModelEvent::OutputDelta("hello".into())).unwrap();

    let after = std::time::Instant::now();
    let captured = pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .pop_front()
        .expect("captured callback event");
    assert!(captured.observed_at >= before);
    assert!(captured.observed_at <= after);
    assert!(matches!(
        captured.kind,
        CallbackEventKind::Model(ModelEvent::OutputDelta(text)) if text == "hello"
    ));
}

#[tokio::test]
async fn callback_events_accepted_before_cancellation_are_forwarded() {
    let provider = CancellingUsageProvider;
    let cancellation = CancellationToken::new();
    let messages = [Message::user_text("hello")];
    let (sender, mut receiver) = provider_event_channel(NonZeroUsize::new(1).unwrap());
    let mut provider_future = provider.send_turn_stream(
        request(&messages, cancellation, ReasoningLevel::Off),
        ProviderTurnContext::new(sender),
    );

    let (result, event) = tokio::join!(&mut provider_future, receiver.recv());

    assert_eq!(result.unwrap_err().kind(), ProviderErrorKind::Interrupted);
    assert_eq!(
        event,
        Some(ModelEvent::Usage(ModelUsage {
            output_tokens: Some(7),
            ..ModelUsage::default()
        }))
    );
    assert_eq!(
        receiver.recv_request_event().await,
        Some(
            rho_sdk::provider::ProviderRequestEvent::RequestAttemptFailed {
                kind: ProviderErrorKind::Unavailable,
                usage: ModelUsage::default(),
            }
        )
    );
}

#[tokio::test]
async fn cancels_a_non_streaming_turn_that_never_completes() {
    let provider = HangingProvider;
    let cancellation = CancellationToken::new();
    let messages = [Message::user_text("hello")];
    let turn = provider.send_turn(request(
        &messages,
        cancellation.clone(),
        ReasoningLevel::Off,
    ));

    let (result, ()) = tokio::join!(turn, async move { cancellation.cancel() });

    assert_eq!(result.unwrap_err().kind(), ProviderErrorKind::Interrupted);
}

#[tokio::test]
async fn cancels_a_streaming_turn_that_never_completes() {
    let provider = HangingProvider;
    let cancellation = CancellationToken::new();
    let messages = [Message::user_text("hello")];
    let (sender, _receiver) = provider_event_channel(NonZeroUsize::new(1).unwrap());
    let turn = provider.send_turn_stream(
        request(&messages, cancellation.clone(), ReasoningLevel::Off),
        ProviderTurnContext::new(sender),
    );

    let (result, ()) = tokio::join!(turn, async move { cancellation.cancel() });

    assert_eq!(result.unwrap_err().kind(), ProviderErrorKind::Interrupted);
}

#[test]
fn maps_model_errors_to_sanitized_provider_errors() {
    let cases = [
        (
            ModelError::missing_credentials(
                "missing OpenAI API key; run /login openai in the TUI or set OPENAI_API_KEY as a CI/dev override",
            ),
            ProviderErrorKind::Authentication,
            false,
        ),
        (
            crate::model::registry::missing_credentials_error("openai-codex"),
            ProviderErrorKind::Authentication,
            false,
        ),
        (
            crate::model::registry::missing_credentials_error("anthropic"),
            ProviderErrorKind::Authentication,
            false,
        ),
        (
            crate::model::registry::missing_credentials_error("github-copilot"),
            ProviderErrorKind::Authentication,
            false,
        ),
        (
            crate::model::registry::missing_credentials_error("xai-oauth"),
            ProviderErrorKind::Authentication,
            false,
        ),
        (
            ModelError::Credentials("vault locked".into()),
            ProviderErrorKind::Authentication,
            false,
        ),
        (
            ModelError::Interrupted,
            ProviderErrorKind::Interrupted,
            false,
        ),
        (
            ModelError::StreamIdleTimeout {
                timeout: std::time::Duration::from_secs(30),
            },
            ProviderErrorKind::Timeout,
            true,
        ),
        (
            ModelError::ProviderReported {
                kind: crate::model::ProviderReportedErrorKind::InvalidResponse,
                error_type: "reasoning_deadline_exceeded".into(),
                message: "persistent reasoning reached its deadline".into(),
            },
            ProviderErrorKind::Timeout,
            false,
        ),
        (
            ModelError::StreamFailedAfterOutput {
                message: "truncated stream".into(),
            },
            ProviderErrorKind::InvalidResponse,
            true,
        ),
        (
            ModelError::InvalidResponse("bad json".into()),
            ProviderErrorKind::InvalidResponse,
            false,
        ),
        (
            ModelError::RetryableInvalidResponse {
                error_type: "malformed_generation".into(),
                message: "try again".into(),
            },
            ProviderErrorKind::InvalidResponse,
            true,
        ),
        (
            ModelError::UnsupportedReasoning {
                provider: "xai",
                model: "grok-composer-2.5-fast".into(),
                requested: ReasoningLevel::High,
            },
            ProviderErrorKind::Other,
            false,
        ),
        (
            ModelError::UnsupportedProvider("unknown".into()),
            ProviderErrorKind::Other,
            false,
        ),
        (
            ModelError::HttpStatus {
                status: StatusCode::UNAUTHORIZED,
                body: "secret-token-should-not-leak".into(),
                retry_after: None,
            },
            ProviderErrorKind::Authentication,
            false,
        ),
        (
            ModelError::HttpStatus {
                status: StatusCode::TOO_MANY_REQUESTS,
                body: "retry later".into(),
                retry_after: None,
            },
            ProviderErrorKind::RateLimit,
            true,
        ),
        (
            ModelError::HttpStatus {
                status: StatusCode::BAD_GATEWAY,
                body: "upstream".into(),
                retry_after: None,
            },
            ProviderErrorKind::Unavailable,
            true,
        ),
        (
            ModelError::HttpStatus {
                status: StatusCode::BAD_REQUEST,
                body: "nope".into(),
                retry_after: None,
            },
            ProviderErrorKind::Other,
            false,
        ),
        (
            ModelError::Io(std::io::Error::other("disk full")),
            ProviderErrorKind::Other,
            true,
        ),
    ];

    for (error, kind, retryable) in cases {
        let converted = provider_error_from_model_error(error);
        assert_eq!(converted.kind(), kind);
        assert_eq!(converted.is_retryable(), retryable);
        assert!(!converted.message().contains("secret-token-should-not-leak"));
        assert!(!format!("{converted:?}").contains("secret-token-should-not-leak"));
    }
}

// Covers: an empty answer, as every protocol reports it, that the SDK can't
// tell from another temporary failure, or takes one of those for it
// Owner: provider SDK error mapping
#[test]
fn only_an_empty_answer_is_marked_as_one() {
    let other = ModelError::RetryableInvalidResponse {
        error_type: "malformed_generation".into(),
        message: "try again".into(),
    };
    let marked = [ModelError::empty_assistant(), other]
        .map(|error| provider_error_from_model_error(error).is_empty_response());
    assert_eq!(marked, [true, false]);
}

#[test]
fn http_error_messages_include_status_without_bodies() {
    let converted = provider_error_from_model_error(ModelError::HttpStatus {
        status: StatusCode::FORBIDDEN,
        body: "authorization=super-secret".into(),
        retry_after: None,
    });

    assert_eq!(converted.kind(), ProviderErrorKind::Authentication);
    assert_eq!(converted.message(), "HTTP 403");
    assert_eq!(converted.http_status(), Some(403));
    assert_eq!(converted.is_retryable(), false);
    assert!(!converted.message().contains("super-secret"));
    assert!(!converted.to_string().contains("super-secret"));
    assert_eq!(converted.diagnostic(), Some("authorization=super-secret"));
}

// Covers: transport request failures keep a public message and never copy
// the reqwest URL. Timeouts, connect failures, and builder errors get a
// specific message, a connect failure with the OS's reason; other transport
// failures stay generic.
// Owner: provider SDK error mapping
#[tokio::test]
async fn transport_request_errors_keep_sanitized_public_messages() {
    const SECRET: &str = "secret-token-should-not-leak";

    let (connection, refused) = connection_refused_error(SECRET).await;
    let timeout = request_timeout_error(SECRET).await;
    let builder = builder_error();

    let cases = [
        (
            connection,
            ProviderErrorKind::Unavailable,
            true,
            format!("provider request failed to connect: {refused}"),
        ),
        (
            timeout,
            ProviderErrorKind::Timeout,
            true,
            "provider request timed out".into(),
        ),
        (
            builder,
            ProviderErrorKind::Other,
            false,
            "provider client configuration failed".into(),
        ),
    ];

    for (error, kind, retryable, message) in cases {
        assert_sanitized_transport_request(error, kind, retryable, &message, SECRET);
    }
}

fn assert_sanitized_transport_request(
    error: reqwest::Error,
    kind: ProviderErrorKind,
    retryable: bool,
    message: &str,
    secret: &str,
) {
    let converted = provider_error_from_model_error(ModelError::from(error));
    assert_eq!(converted.kind(), kind, "{message}");
    assert_eq!(converted.is_retryable(), retryable, "{message}");
    assert_eq!(converted.message(), message);
    assert_eq!(converted.diagnostic(), None, "{message}");

    let display = converted.to_string();
    let debug = format!("{converted:?}");
    for leaked in [secret, "127.0.0.1", "://"] {
        assert!(
            !converted.message().contains(leaked),
            "{message} leaked {leaked} in message"
        );
        assert!(
            !display.contains(leaked),
            "{message} leaked {leaked} in display"
        );
        assert!(
            !debug.contains(leaked),
            "{message} leaked {leaked} in debug"
        );
    }
}

fn secret_url(address: std::net::SocketAddr, secret: &str) -> String {
    format!("http://{address}/chat?key={secret}")
}

async fn bind_local() -> (tokio::net::TcpListener, std::net::SocketAddr) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local listener");
    let address = listener.local_addr().expect("listener address");
    (listener, address)
}

/// A request to a port nothing listens on, and the OS's own words for the
/// refusal. The port is loopback's TCP discard port, as elsewhere in these
/// suites: no test's server gets it, since each binds an ephemeral port. A
/// port that was bound and then closed is free for a test running beside
/// this one to bind, and its server would then answer.
async fn connection_refused_error(secret: &str) -> (reqwest::Error, String) {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], 9));
    let refused = std::net::TcpStream::connect(address)
        .expect_err("the discard port should refuse the connection")
        .to_string();
    let error = crate::reqwest_client()
        .get(secret_url(address, secret))
        .send()
        .await
        .expect_err("the discard port should refuse the connection");
    (error, refused)
}

async fn request_timeout_error(secret: &str) -> reqwest::Error {
    let (listener, address) = bind_local().await;
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.expect("accept timeout client");
        std::future::pending::<()>().await;
        drop(socket);
    });
    let client = crate::reqwest_client_builder()
        // timing-ok: a 10 ms timeout on a never-answering socket is the only way to produce reqwest is_timeout()
        .timeout(std::time::Duration::from_millis(10))
        .build()
        .expect("timeout client");
    let error = client
        .get(secret_url(address, secret))
        .send()
        .await
        .expect_err("held connection should time out");
    server.abort();
    error
}

fn builder_error() -> reqwest::Error {
    crate::reqwest_client()
        .get("not-a-url")
        .build()
        .expect_err("invalid URL should fail request construction")
}

#[tokio::test]
async fn providers_implement_sdk_contract_directly() {
    let provider = FakeProvider::new(ModelResponse::Assistant(vec![ContentBlock::Text(
        "hello".into(),
    )]));
    let sdk: Arc<dyn SdkModelProvider> = Arc::new(provider.clone());
    let messages = [Message::user_text("hi")];

    let response = sdk
        .send_turn(request(
            &messages,
            CancellationToken::new(),
            ReasoningLevel::High,
        ))
        .await
        .unwrap();

    assert_eq!(
        response,
        ModelResponse::Assistant(vec![ContentBlock::Text("hello".into())])
    );
    assert_eq!(sdk.identity(), ModelIdentity::new("fake", "test", "model"));
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        provider
            .requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        [RecordedRequest {
            messages: vec![Message::user_text("hi")],
            reasoning_level: ReasoningLevel::High,
            prompt_cache_key: Some("session-1".into()),
        }]
    );
}

#[tokio::test]
async fn callback_stream_bridge_forwards_events_in_order() {
    let provider = FakeProvider::new(ModelResponse::Assistant(vec![
        ContentBlock::Text("hello".into()),
        ContentBlock::Text(" world".into()),
    ]));
    let (events, mut receiver) = provider_event_channel(NonZeroUsize::new(4).unwrap());
    let messages = [Message::user_text("hi")];

    let (result, received) = tokio::join!(
        provider.send_turn_stream(
            request(
                &messages,
                CancellationToken::new(),
                ReasoningLevel::default()
            ),
            ProviderTurnContext::new(events)
        ),
        async {
            let mut received = Vec::new();
            while let Some(event) = receiver.recv().await {
                received.push(event);
            }
            received
        }
    );

    assert_eq!(
        result.unwrap(),
        ModelResponse::Assistant(vec![
            ContentBlock::Text("hello".into()),
            ContentBlock::Text(" world".into()),
        ])
    );
    assert_eq!(
        received,
        [
            ModelEvent::OutputDelta("hello".into()),
            ModelEvent::OutputDelta(" world".into()),
        ]
    );
}

#[tokio::test]
async fn callback_stream_bridge_handles_bursts_larger_than_host_capacity() {
    let provider = FakeProvider::new(ModelResponse::Assistant(vec![
        ContentBlock::Text("one".into()),
        ContentBlock::Text("two".into()),
        ContentBlock::Text("three".into()),
    ]));
    let (events, mut receiver) = provider_event_channel(NonZeroUsize::new(1).unwrap());
    let messages = [Message::user_text("hi")];

    let (result, received) = tokio::join!(
        provider.send_turn_stream(
            request(
                &messages,
                CancellationToken::new(),
                ReasoningLevel::default()
            ),
            ProviderTurnContext::new(events)
        ),
        async {
            let mut received = Vec::new();
            while let Some(event) = receiver.recv().await {
                received.push(event);
            }
            received
        }
    );

    assert_eq!(
        result.unwrap(),
        ModelResponse::Assistant(vec![
            ContentBlock::Text("one".into()),
            ContentBlock::Text("two".into()),
            ContentBlock::Text("three".into()),
        ])
    );
    assert_eq!(
        received,
        [
            ModelEvent::OutputDelta("one".into()),
            ModelEvent::OutputDelta("two".into()),
            ModelEvent::OutputDelta("three".into()),
        ]
    );
}

#[tokio::test]
async fn callback_stream_bridge_applies_host_backpressure_across_awaits() {
    let provider = YieldingProvider::new(["a", "b", "c", "d", "e"]);
    let emitted = Arc::clone(&provider.emitted);
    let (events, mut receiver) = provider_event_channel(NonZeroUsize::new(1).unwrap());
    let turn = tokio::spawn({
        let provider = provider.clone();
        async move {
            let messages = [Message::user_text("hi")];
            provider
                .send_turn_stream(
                    request(
                        &messages,
                        CancellationToken::new(),
                        ReasoningLevel::default(),
                    ),
                    ProviderTurnContext::new(events),
                )
                .await
        }
    });

    // Drive the stream until the host channel is full and the bridge is waiting
    // on bounded send. Further provider progress must stall until the host reads.
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            tokio::task::yield_now().await;
            if emitted.load(Ordering::SeqCst) >= 2 {
                break;
            }
        }
    })
    .await
    .expect("provider should emit until host backpressure engages");

    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert_eq!(emitted.load(Ordering::SeqCst), 2);

    let first = receiver.recv().await.expect("first buffered host event");
    assert_eq!(first, ModelEvent::OutputDelta("a".into()));

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            tokio::task::yield_now().await;
            if emitted.load(Ordering::SeqCst) >= 3 {
                break;
            }
        }
    })
    .await
    .expect("provider should resume after the host drains capacity");

    drop(receiver);
    let _ = turn.await;
}

#[tokio::test]
async fn callback_stream_bridge_observes_cancellation_between_events() {
    let provider = YieldingProvider::new(["one", "two", "three"]);
    let (events, mut receiver) = provider_event_channel(NonZeroUsize::new(4).unwrap());
    let messages = [Message::user_text("hi")];
    let cancellation = CancellationToken::new();

    let turn = provider.send_turn_stream(
        request(&messages, cancellation.clone(), ReasoningLevel::default()),
        ProviderTurnContext::new(events),
    );
    let consumer = async {
        let first = receiver.recv().await;
        cancellation.cancel();
        while receiver.recv().await.is_some() {}
        first
    };

    let (result, first) = tokio::join!(turn, consumer);
    assert_eq!(first, Some(ModelEvent::OutputDelta("one".into())));
    assert_eq!(result.unwrap_err().kind(), ProviderErrorKind::Interrupted);
}

#[tokio::test]
async fn cancellation_before_turn_is_reported_as_interrupted() {
    let provider = FakeProvider::new(ModelResponse::Assistant(vec![]));
    let cancellation = CancellationToken::new();
    cancellation.cancel();

    let error = provider
        .send_turn(request(&[], cancellation, ReasoningLevel::default()))
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ProviderErrorKind::Interrupted);
}

#[tokio::test]
async fn fake_native_compact_provider_returns_compaction_output_through_sdk() {
    use std::sync::Arc;

    let compact_messages = vec![Message::System("system".into()), Message::user_text("kept")];
    let provider = FakeNativeCompactProvider::new(
        ModelResponse::Assistant(vec![ContentBlock::Text("ok".into())]),
        compact_messages.clone(),
    );
    let sdk: Arc<dyn SdkModelProvider> = Arc::new(provider);
    let messages = [Message::user_text("compact me")];
    let response = sdk
        .native_compact(
            request(
                &messages,
                CancellationToken::new(),
                ReasoningLevel::default(),
            ),
            ModelRequestOptions::default(),
        )
        .expect("native compact advertised")
        .await;
    let (result, failed_attempts) = response.into_parts();
    assert!(failed_attempts.is_empty());
    let output = result.expect("compaction output");
    assert_eq!(output.messages(), compact_messages.as_slice());
}

#[test]
fn provider_reported_errors_map_by_semantic_kind() {
    let cases = [
        (
            ProviderReportedErrorKind::Unavailable,
            ProviderErrorKind::Unavailable,
            true,
        ),
        (
            ProviderReportedErrorKind::RateLimit,
            ProviderErrorKind::RateLimit,
            true,
        ),
        (
            ProviderReportedErrorKind::Timeout,
            ProviderErrorKind::Timeout,
            true,
        ),
        (
            ProviderReportedErrorKind::InvalidResponse,
            ProviderErrorKind::InvalidResponse,
            false,
        ),
    ];

    for (reported_kind, kind, retryable) in cases {
        let error = provider_error_from_model_error(ModelError::ProviderReported {
            kind: reported_kind,
            error_type: "wire_error_type".into(),
            message: "details".into(),
        });
        assert_eq!(error.kind(), kind, "{reported_kind:?}");
        assert_eq!(error.is_retryable(), retryable, "{reported_kind:?}");
        assert_eq!(error.diagnostic(), Some("wire_error_type: details"));
        assert!(!error.message().contains("wire_error_type"));
        assert!(!format!("{error:?}").contains("details"));
    }
}

// Covers: each provider's context-window rejection maps to ContextOverflow so
// the SDK can compact and retry; unrelated 400s stay generic.
// Owner: provider SDK error mapping
#[test]
fn context_window_rejections_map_to_context_overflow() {
    let http = |status: StatusCode, body: &str| ModelError::HttpStatus {
        status,
        body: body.into(),
        retry_after: None,
    };
    let reported = |error_type: &str, message: &str| ModelError::ProviderReported {
        kind: ProviderReportedErrorKind::InvalidResponse,
        error_type: error_type.into(),
        message: message.into(),
    };
    let responses = |line| {
        use crate::protocol::openai_responses::{handle_codex_sse_line, CodexSseState};
        handle_codex_sse_line(line, &mut CodexSseState::default(), &mut None).unwrap_err()
    };
    let cases = [
        (
            "openai chat",
            http(
                StatusCode::BAD_REQUEST,
                r#"{"error":{"message":"This model's maximum context length is 128000 tokens.","code":"context_length_exceeded"}}"#,
            ),
            ProviderErrorKind::ContextOverflow,
        ),
        (
            "anthropic http",
            http(
                StatusCode::BAD_REQUEST,
                r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 201234 tokens > 200000 maximum"}}"#,
            ),
            ProviderErrorKind::ContextOverflow,
        ),
        (
            "anthropic stream",
            reported("invalid_request_error", "prompt is too long: 201234 tokens > 200000 maximum"),
            ProviderErrorKind::ContextOverflow,
        ),
        (
            "codex stream",
            reported(
                "context_length_exceeded",
                "Your input exceeds the context window of this model.",
            ),
            ProviderErrorKind::ContextOverflow,
        ),
        (
            "xai",
            http(
                StatusCode::BAD_REQUEST,
                "This model's maximum prompt length is 131072 but the request contains 140000 tokens.",
            ),
            ProviderErrorKind::ContextOverflow,
        ),
        (
            "gemini",
            http(
                StatusCode::BAD_REQUEST,
                "The input token count (1100000) exceeds the maximum number of tokens allowed (1048576).",
            ),
            ProviderErrorKind::ContextOverflow,
        ),
        (
            "llama.cpp",
            http(
                StatusCode::BAD_REQUEST,
                r#"{"error":{"type":"exceed_context_size_error","message":"the request exceeds the available context size"}}"#,
            ),
            ProviderErrorKind::ContextOverflow,
        ),
        (
            "anthropic invalid request",
            reported("invalid_request_error", "invalid tool schema"),
            ProviderErrorKind::Other,
        ),
        (
            "openai responses invalid request",
            responses(r#"data: {"type":"response.failed","response":{"error":{"code":"invalid_request_error","message":"bad input"}}}"#),
            ProviderErrorKind::Other,
        ),
        (
            "codex stream invalid request",
            responses(r#"data: {"type":"error","error":{"type":"invalid_request_error","message":"bad input"}}"#),
            ProviderErrorKind::Other,
        ),
        (
            "chat completions upstream failure",
            ModelError::ProviderReported {
                kind: ProviderReportedErrorKind::Unavailable,
                error_type: "finish_reason_error".into(),
                message: "generation failed".into(),
            },
            ProviderErrorKind::Unavailable,
        ),
        (
            "unrelated 400",
            http(StatusCode::BAD_REQUEST, "invalid tool schema"),
            ProviderErrorKind::Other,
        ),
        (
            "server error mentioning context",
            http(StatusCode::INTERNAL_SERVER_ERROR, "maximum context length"),
            ProviderErrorKind::Unavailable,
        ),
    ];

    for (case, error, kind) in cases {
        let converted = provider_error_from_model_error(error);
        assert_eq!(converted.kind(), kind, "{case}");
        if matches!(
            kind,
            ProviderErrorKind::ContextOverflow | ProviderErrorKind::Other
        ) {
            assert!(!converted.is_retryable(), "{case}");
            assert!(converted.diagnostic().is_some(), "{case}");
        }
    }
}

// Covers: a hard quota must not schedule retries, even with a Retry-After header.
// Owner: provider error classification at the SDK boundary.
#[test]
fn only_temporary_rate_limits_carry_retry_after() {
    let delay = std::time::Duration::from_secs(45);
    for (body, retry_after) in [
        ("slow down", Some(delay)),
        (
            r#"{"error":{"code":"rate_limit_exceeded","message":"not insufficient_quota"}}"#,
            Some(delay),
        ),
        (
            r#"{"error":{"code":"insufficient_quota","message":"account details"}}"#,
            None,
        ),
        (
            r#"{"error":{"type":"insufficient_quota","code":429}}"#,
            None,
        ),
    ] {
        let converted = provider_error_from_model_error(ModelError::HttpStatus {
            status: StatusCode::TOO_MANY_REQUESTS,
            body: body.into(),
            retry_after: Some(delay),
        });
        assert_eq!(converted.kind(), ProviderErrorKind::RateLimit);
        assert_eq!(converted.is_retryable(), retry_after.is_some(), "{body}");
        assert_eq!(converted.retry_after(), retry_after);
        assert_eq!(converted.diagnostic(), Some(body));
        assert!(!converted.message().contains("account details"));
    }
}

// Covers: an answer that ended early says why in plain words, and free text in
// place of a reason stays out of the public message
// Owner: provider error sanitization
#[test]
fn answers_ended_early_name_a_reason_but_no_provider_text() {
    for (reason, expected) in [
        (
            "content_filter",
            "the provider's content filter stopped the answer",
        ),
        (
            "max_output_tokens",
            "the answer was cut off at the provider's output token limit",
        ),
        (
            "new_reason",
            "the provider ended the answer early: new_reason",
        ),
        (
            "made-up private text",
            "the provider ended the answer early without a known reason",
        ),
    ] {
        let error = provider_error_from_model_error(ModelError::ProviderReported {
            kind: crate::model::ProviderReportedErrorKind::InvalidResponse,
            error_type: "response_incomplete".into(),
            message: format!("incomplete response returned, reason: {reason}"),
        });
        assert_eq!((error.message(), error.is_retryable()), (expected, false));
    }
}
