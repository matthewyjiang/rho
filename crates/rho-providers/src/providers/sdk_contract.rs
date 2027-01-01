//! Shared helpers for exposing application transports through the public SDK
//! provider contract.
//!
//! Built-in providers implement [`rho_sdk::provider::ModelProvider`] directly.
//! Callback-based stream transports remain an internal detail and are bridged
//! here into the SDK's bounded async event sender.
//!
//! Diagnostic truncation uses
//! [`rho_sdk::DIAGNOSTIC_TRUNCATION_MARKER`]. Packaging this crate therefore
//! requires a published `rho-sdk` that exports that marker; bump both crates
//! together when the shared diagnostic surface changes.

use std::{
    collections::VecDeque,
    future::Future,
    sync::{Arc, Mutex},
    time::Instant,
};

use rho_sdk::{
    model::{ModelEvent, ModelResponse},
    provider::{ProviderEventSender, ProviderRequestEvent},
    CancellationToken, ProviderError, ProviderErrorKind, Retryability,
    DIAGNOSTIC_TRUNCATION_MARKER,
};
use tokio::sync::Notify;

use super::context_overflow::mentions_context_overflow;
use crate::model::{ModelError, TransportError, TransportFailureKind};
use crate::protocol::openai_responses::{public_incomplete_message, RESPONSE_INCOMPLETE};

/// Converts an application [`ModelError`] into a sanitized public [`ProviderError`].
///
/// HTTP response bodies and other transport payloads are omitted so credentials
/// and provider-private content do not enter the SDK error contract. Transport
/// failures keep a public message and never copy the request URL or source
/// error text. Timeouts, connect failures, and client-builder errors get a
/// specific message; other transport failures stay generic.
pub fn provider_error_from_model_error(error: ModelError) -> ProviderError {
    match error {
        ModelError::MissingCredentials(_) => ProviderError::new(
            ProviderErrorKind::Authentication,
            error.to_string(),
            Retryability::Permanent,
        ),
        ModelError::Credentials(_) => ProviderError::new(
            ProviderErrorKind::Authentication,
            "credential store operation failed",
            Retryability::Permanent,
        ),
        ModelError::SignIn(message) => ProviderError::new(
            ProviderErrorKind::Authentication,
            message,
            Retryability::Permanent,
        ),
        // rho's own words, which never quote what the command printed.
        ModelError::CredentialCommand(message) => ProviderError::new(
            ProviderErrorKind::Authentication,
            message,
            Retryability::Permanent,
        ),
        ModelError::Interrupted => ProviderError::interrupted("provider stream interrupted"),
        ModelError::StreamIdleTimeout { timeout } => ProviderError::new(
            ProviderErrorKind::Timeout,
            format!(
                "provider stream received no data for {timeout:?}; the connection may be stale"
            ),
            Retryability::Retryable,
        ),
        // The broken stream cannot be resumed, but retrying the turn as a
        // fresh request may well succeed.
        ModelError::StreamFailedAfterOutput { message } => ProviderError::new(
            ProviderErrorKind::InvalidResponse,
            "the provider connection ended before the answer was complete",
            Retryability::Retryable,
        )
        .with_diagnostic(sanitize_diagnostic(&message)),
        ModelError::InvalidResponse(details) => ProviderError::new(
            ProviderErrorKind::InvalidResponse,
            "provider returned an invalid response",
            Retryability::Permanent,
        )
        .with_diagnostic(sanitize_diagnostic(&details)),
        ModelError::RetryableInvalidResponse {
            ref error_type,
            ref message,
        } if error.is_empty_assistant() => {
            ProviderError::empty_response(sanitize_diagnostic(&format!("{error_type}: {message}")))
        }
        ModelError::RetryableInvalidResponse {
            error_type,
            message,
        } => ProviderError::new(
            ProviderErrorKind::InvalidResponse,
            "provider returned a temporary invalid response",
            Retryability::Retryable,
        )
        .with_diagnostic(sanitize_diagnostic(&format!("{error_type}: {message}"))),
        ModelError::HttpStatus { status, body, .. }
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS
                && serde_json::from_str(&body)
                    .is_ok_and(|event| crate::protocol::reports_insufficient_quota(&event)) =>
        {
            quota_exhausted(&body).with_http_status(status.as_u16())
        }
        ModelError::ProviderReported { error_type, message, .. }
            if error_type == crate::protocol::INSUFFICIENT_QUOTA =>
        {
            quota_exhausted(&format!("{error_type}: {message}"))
        }
        ModelError::ProviderReported {
            error_type,
            message,
            ..
        } if mentions_context_overflow(&error_type) || mentions_context_overflow(&message) => {
            context_overflow_error(&format!("{error_type}: {message}"))
        }
        ModelError::HttpStatus { status, body, .. }
            if status.is_client_error() && mentions_context_overflow(&body) =>
        {
            context_overflow_error(&body)
        }
        ModelError::ProviderReported { error_type, .. }
            if error_type == crate::protocol::openai_responses::REASONING_DEADLINE_EXCEEDED => persistent_timeout(),
        ModelError::ProviderReported {
            error_type,
            message,
            ..
        } if error_type == RESPONSE_INCOMPLETE => ProviderError::new(
            ProviderErrorKind::InvalidResponse,
            public_incomplete_message(&message),
            Retryability::Permanent,
        )
        .with_diagnostic(sanitize_diagnostic(&format!("{error_type}: {message}"))),
        ModelError::ProviderReported {
            kind,
            error_type,
            message,
        } => {
            let (provider_kind, public_message, retryability) = match kind {
                crate::model::ProviderReportedErrorKind::Timeout => (
                    ProviderErrorKind::Timeout,
                    if error_type == crate::auth::renewal::WAIT_TIMEOUT {
                        crate::auth::renewal::wait_timeout_message()
                    } else {
                        "provider reported a timeout".to_string()
                    },
                    Retryability::Retryable,
                ),
                crate::model::ProviderReportedErrorKind::RateLimit => (
                    ProviderErrorKind::RateLimit,
                    "provider reported a rate limit; run /limits for usage windows".to_string(),
                    Retryability::Retryable,
                ),
                crate::model::ProviderReportedErrorKind::Unavailable => (
                    ProviderErrorKind::Unavailable,
                    "provider reported a temporary failure".to_string(),
                    Retryability::Retryable,
                ),
                crate::model::ProviderReportedErrorKind::InvalidResponse if error_type == "invalid_request_error" => (
                    ProviderErrorKind::Other,
                    "provider rejected the request".to_string(),
                    Retryability::Permanent,
                ),
                crate::model::ProviderReportedErrorKind::InvalidResponse => (
                    ProviderErrorKind::InvalidResponse,
                    "provider reported an invalid response".to_string(),
                    Retryability::Permanent,
                ),
            };
            ProviderError::new(provider_kind, public_message, retryability).with_diagnostic(
                sanitize_diagnostic(&format!("{error_type}: {message}")),
            )
        }
        ModelError::UnsupportedReasoning {
            provider,
            model,
            requested,
        } => ProviderError::new(
            ProviderErrorKind::Other,
            format!(
                "provider '{provider}' model '{model}' does not support reasoning level '{requested}'"
            ),
            Retryability::Permanent,
        ),
        ModelError::UnsupportedProvider(provider) => ProviderError::new(
            ProviderErrorKind::Other,
            format!("unsupported provider '{provider}'"),
            Retryability::Permanent,
        ),
        ModelError::HttpStatus {
            status,
            body,
            retry_after,
        } => {
            let status_code = status.as_u16();
            let (kind, retryability) = match status_code {
                401 | 403 => (ProviderErrorKind::Authentication, Retryability::Permanent),
                408 | 504 => (ProviderErrorKind::Timeout, Retryability::Retryable),
                429 => (ProviderErrorKind::RateLimit, Retryability::Retryable),
                500..=599 => (ProviderErrorKind::Unavailable, Retryability::Retryable),
                _ => (ProviderErrorKind::Other, Retryability::Permanent),
            };
            let message = match kind {
                ProviderErrorKind::RateLimit => {
                    rate_limit_message(format!("HTTP {status_code}"), retry_after)
                }
                _ => format!("HTTP {status_code}"),
            };
            let mut error =
                ProviderError::new(kind, message, retryability).with_http_status(status_code);
            if let Some(retry_after) = retry_after.filter(|delay| !delay.is_zero()) {
                error = error.with_retry_after(retry_after);
            }
            if body.is_empty() {
                error
            } else {
                error.with_diagnostic(sanitize_diagnostic(&body))
            }
        }
        ModelError::Request(error) => provider_error_from_transport_request(error),
        ModelError::Io(error) => {
            use crate::credentials::process_lock::LockError;
            let source = error.get_ref();
            if let Some(lock) = source.and_then(|source| source.downcast_ref::<LockError>()) {
                let kind = match lock {
                    LockError::Timeout { .. } => ProviderErrorKind::Timeout,
                    LockError::Unavailable => ProviderErrorKind::Other,
                };
                return ProviderError::new(kind, lock.to_string(), Retryability::Retryable);
            }
            ProviderError::new(
                ProviderErrorKind::Other,
                "provider I/O failed",
                Retryability::Retryable,
            )
        }
    }
}

#[doc(hidden)]
pub fn persistent_timeout() -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::Timeout,
        "persistent reasoning reached its deadline (up to 24 hours); send a message to continue",
        Retryability::Permanent,
    )
}

fn quota_exhausted(diagnostic: &str) -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::RateLimit,
        "provider quota exhausted; check your plan or billing",
        Retryability::Permanent,
    )
    .with_diagnostic(sanitize_diagnostic(diagnostic))
}

fn context_overflow_error(diagnostic: &str) -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::ContextOverflow,
        "request exceeds the model context window",
        Retryability::Permanent,
    )
    .with_diagnostic(sanitize_diagnostic(diagnostic))
}

fn provider_error_from_transport_request(error: TransportError) -> ProviderError {
    match error.kind() {
        TransportFailureKind::Timeout => ProviderError::new(
            ProviderErrorKind::Timeout,
            "provider request timed out",
            Retryability::Retryable,
        ),
        TransportFailureKind::Builder => ProviderError::new(
            ProviderErrorKind::Other,
            "provider client configuration failed",
            Retryability::Permanent,
        ),
        TransportFailureKind::Connect => ProviderError::new(
            ProviderErrorKind::Unavailable,
            match error.os_cause() {
                Some(cause) => format!("provider request failed to connect: {cause}"),
                None => "provider request failed to connect".into(),
            },
            // Asking again installs no certificates.
            if error
                .os_cause()
                .is_some_and(crate::tls::names_no_ca_certificates)
            {
                Retryability::Permanent
            } else {
                Retryability::Retryable
            },
        ),
        TransportFailureKind::Other => ProviderError::new(
            ProviderErrorKind::Unavailable,
            "provider request failed",
            Retryability::Retryable,
        ),
    }
}

fn sanitize_diagnostic(value: &str) -> String {
    const MAX_BYTES: usize = crate::provider_backend::http_error::MAX_ERROR_BODY_BYTES;

    let mut diagnostic = String::new();
    let mut truncated = false;
    for character in value.chars() {
        let escaped = match character {
            '\n' | '\t' => character.to_string(),
            character if character.is_control() => character.escape_default().to_string(),
            character => character.to_string(),
        };
        if diagnostic.len() + escaped.len() > MAX_BYTES {
            truncated = true;
            break;
        }
        diagnostic.push_str(&escaped);
    }
    if truncated {
        diagnostic.push_str(DIAGNOSTIC_TRUNCATION_MARKER);
    }
    diagnostic
}

fn rate_limit_message(base: String, retry_after: Option<std::time::Duration>) -> String {
    match retry_after.filter(|delay| !delay.is_zero()) {
        Some(delay) => format!(
            "{base}; retry in {}; run /limits for usage windows",
            rho_sdk::format_retry_after(delay)
        ),
        None => format!("{base}; run /limits for usage windows"),
    }
}

/// Event buffered by the application callback adapter.
#[doc(hidden)]
#[derive(Debug)]
pub struct CallbackEvent {
    kind: CallbackEventKind,
    observed_at: Instant,
}

#[derive(Debug)]
enum CallbackEventKind {
    Model(ModelEvent),
    Request(ProviderRequestEvent),
}

impl CallbackEvent {
    fn model(event: ModelEvent) -> Self {
        Self {
            kind: CallbackEventKind::Model(event),
            observed_at: Instant::now(),
        }
    }

    fn request(event: ProviderRequestEvent) -> Self {
        Self {
            kind: CallbackEventKind::Request(event),
            observed_at: Instant::now(),
        }
    }
}

/// Shared queue used by the callback sinks and [`drive_callback_stream`].
pub type CallbackEventQueue = Arc<Mutex<VecDeque<CallbackEvent>>>;

/// Builds the synchronous callback used by application stream transports.
///
/// Events are buffered temporarily because the callback cannot await. The
/// companion [`drive_callback_stream`] loop drains that buffer through the
/// SDK's bounded event sender before polling the provider again.
pub fn callback_event_sink(
    cancellation: CancellationToken,
    pending: CallbackEventQueue,
    notify: Arc<Notify>,
) -> impl FnMut(ModelEvent) -> Result<(), ModelError> + Send {
    move |event| {
        if cancellation.is_cancelled() {
            return Err(ModelError::Interrupted);
        }
        pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back(CallbackEvent::model(event));
        notify.notify_one();
        Ok(())
    }
}

/// Builds the synchronous physical request callback used by application transports.
pub fn callback_request_event_sink(
    cancellation: CancellationToken,
    pending: CallbackEventQueue,
    notify: Arc<Notify>,
) -> impl FnMut(ProviderRequestEvent) -> Result<(), ModelError> + Send {
    move |event| {
        if cancellation.is_cancelled() {
            return Err(ModelError::Interrupted);
        }
        pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back(CallbackEvent::request(event));
        notify.notify_one();
        Ok(())
    }
}

/// Drives a non-streaming transport turn, abandoning it if the request's
/// cancellation token fires first.
///
/// The streaming counterpart is [`drive_callback_stream`], which checks the
/// same token before each poll of the transport. Both exist so a transport
/// never has to race the token itself.
pub async fn drive_completion<Fut>(
    cancellation: CancellationToken,
    completion: Fut,
) -> Result<ModelResponse, ProviderError>
where
    Fut: Future<Output = Result<ModelResponse, ModelError>>,
{
    tokio::select! {
        result = completion => result.map_err(provider_error_from_model_error),
        () = cancellation.cancelled() => {
            Err(provider_error_from_model_error(ModelError::Interrupted))
        }
    }
}

/// Drains buffered callback events through the bounded SDK event channel and
/// drives the provider future with host backpressure across awaits.
pub async fn drive_callback_stream<Fut>(
    cancellation: CancellationToken,
    events: ProviderEventSender,
    pending: CallbackEventQueue,
    notify: Arc<Notify>,
    provider: Fut,
) -> Result<ModelResponse, ProviderError>
where
    Fut: Future<Output = Result<ModelResponse, ModelError>>,
{
    let mut provider = std::pin::pin!(provider);
    let mut provider_result: Option<Result<ModelResponse, ModelError>> = None;

    loop {
        loop {
            let next = pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pop_front();
            let Some(event) = next else {
                break;
            };
            let CallbackEvent { kind, observed_at } = event;
            match kind {
                CallbackEventKind::Model(event) => events.send_observed(event, observed_at).await?,
                CallbackEventKind::Request(ProviderRequestEvent::RequestAttemptFailed {
                    kind,
                    usage,
                }) => {
                    events
                        .send_request_attempt_failed_observed(kind, usage, observed_at)
                        .await?;
                }
            }
        }

        if let Some(result) = provider_result.take() {
            return result.map_err(provider_error_from_model_error);
        }

        let notified = notify.notified();
        let has_pending = !pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty();
        if has_pending {
            continue;
        }

        tokio::select! {
            biased;
            () = notified => {}
            () = cancellation.cancelled() => {
                return Err(ProviderError::interrupted("provider stream interrupted"));
            }
            result = &mut provider => {
                provider_result = Some(result);
            }
        }
    }
}

/// Implements [`rho_sdk::provider::ModelProvider`] for an application transport
/// that already exposes inherent `model_identity`, `complete_turn`, and
/// `stream_turn` methods.
///
/// Streaming buffers same-poll callback bursts, then applies the SDK event
/// channel's async backpressure before polling the provider again.
///
/// This adapter owns turn-level cancellation for both paths, so transports must
/// not race the token themselves. `send_turn` cancels the completion future
/// here; `send_turn_stream` delegates to [`drive_callback_stream`], which
/// already checks the token before it polls the transport. A transport only
/// needs the token for finer-grained work inside a turn, such as aborting a
/// single in-flight HTTP request.
///
/// Pass `native_compact` as a second argument when the transport also exposes
/// an inherent `native_compact_turn` method returning
/// `Result<NativeCompactionResponse, ModelError>` or
/// `Result<CompactionOutput, ModelError>` converted by the adapter, plus an
/// inherent `native_compact_available(&self) -> bool` that gates the
/// advertisement per instance (a transport type can serve hosts without the
/// compact endpoint).
///
/// Pass `request_options` when the transport streams through an inherent
/// `stream_turn_with_options` method with [`rho_sdk::provider::ModelRequestOptions`]
/// before the event callbacks. To advertise output caps, explicitly pass
/// `request_options(max_output_tokens = Self::applies_max_output_tokens)` with
/// a method that reports whether the selected transport sends the cap.
///
/// Pass `native_compact_options` instead of `native_compact` when
/// `native_compact_turn` also takes [`rho_sdk::provider::ModelRequestOptions`].
///
/// Pass `steerable` when the transport streams through an inherent
/// `stream_turn_steerable` method taking the options and the optional
/// [`rho_sdk::provider::ProviderSteeringReceiver`] before the event callbacks.
/// Without it the generated `send_turn_stream` drops the steering port before
/// streaming, which releases every offered request to the turn boundary.
#[macro_export]
macro_rules! impl_sdk_model_provider {
    ($provider:ty) => {
        $crate::impl_sdk_model_provider!(@impl $provider, [], [], []);
    };
    ($provider:ty, native_compact) => {
        $crate::impl_sdk_model_provider!(@impl $provider, [@native_compact], [], []);
    };
    ($provider:ty, request_options) => {
        $crate::impl_sdk_model_provider!(@impl $provider, [], [@request_options], []);
    };
    ($provider:ty, native_compact, request_options) => {
        $crate::impl_sdk_model_provider!(@impl $provider, [@native_compact], [@request_options], []);
    };
    ($provider:ty, native_compact_options, request_options) => {
        $crate::impl_sdk_model_provider!(@impl $provider, [@native_compact_options], [@request_options], []);
    };
    ($provider:ty, native_compact, request_options, steerable) => {
        $crate::impl_sdk_model_provider!(@impl $provider, [@native_compact], [@request_options], [@steerable]);
    };
    ($provider:ty, native_compact, request_options(max_output_tokens = $cap:path), steerable) => {
        $crate::impl_sdk_model_provider!(@impl $provider, [@native_compact], [@request_options @max_output_tokens($cap)], [@steerable]);
    };
    ($provider:ty, native_compact, request_options(max_output_tokens = $cap:path), steerable, persistent_reasoning) => {
        $crate::impl_sdk_model_provider!(@impl $provider, [@native_compact], [@request_options @max_output_tokens($cap)], [@persistent]);
    };
    (@impl $provider:ty, [$($native:tt)*], [$($options:tt)*], [$($steer:tt)*]) => {
        impl ::rho_sdk::provider::ModelProvider for $provider {
            fn cancellation_mode(&self) -> ::rho_sdk::provider::ProviderCancellationMode {
                ::rho_sdk::provider::ProviderCancellationMode::Cooperative
            }

            fn identity(&self) -> ::rho_sdk::model::ModelIdentity {
                self.model_identity()
            }

            fn send_turn<'a>(
                &'a self,
                request: ::rho_sdk::model::ModelRequest<'a>,
            ) -> ::rho_sdk::provider::ProviderFuture<'a> {
                ::std::boxed::Box::pin(async move {
                    $crate::impl_sdk_model_provider!(@gate_images self, request, gated_messages);
                    let cancellation = request.cancellation.clone();
                    $crate::providers::sdk_contract::drive_completion(
                        cancellation,
                        self.complete_turn(request),
                    )
                    .await
                })
            }

            $crate::impl_sdk_model_provider!(@max_output_tokens_method $($options)*);

            $crate::impl_sdk_model_provider!(@native_compact_method $($native)*);

            fn send_turn_stream<'a>(
                &'a self,
                request: ::rho_sdk::model::ModelRequest<'a>,
                context: ::rho_sdk::provider::ProviderTurnContext,
            ) -> ::rho_sdk::provider::ProviderFuture<'a> {
                $crate::impl_sdk_model_provider!(
                    @send_turn_stream self, request, context, [$($options)*], [$($steer)*]
                )
            }
        }
    };
    (@max_output_tokens_method) => {};
    (@max_output_tokens_method @request_options) => {};
    (@max_output_tokens_method @request_options @max_output_tokens($cap:path)) => {
        fn honors_max_output_tokens(&self) -> bool { ($cap)(self) }
    };
    // Unbound context fields, including the steering port, drop before the
    // returned future first polls.
    (@send_turn_stream $self:ident, $request:ident, $context:ident, [$($options:tt)*], [@steerable]) => {{
        let ::rho_sdk::provider::ProviderTurnContext {
            events, options, steering, ..
        } = $context;
        $crate::impl_sdk_model_provider!(
            @stream_turn $self, $request, events, stream_turn_steerable, [options, steering]
        )
    }};
    (@send_turn_stream $self:ident, $request:ident, $context:ident, [$($options:tt)*], [@persistent]) => {{
        let context = $context;
        let context = match context.persistent_reasoning.clone() {
            Some(turn) => context.with_persistent_reasoning(turn),
            None => context,
        };
        let ::rho_sdk::provider::ProviderTurnContext {
            events, options, steering, persistent_reasoning, ..
        } = context;
        let persistent_reasoning = persistent_reasoning.or_else(|| options.persistent_reasoning().map(Into::into));
        let guard = persistent_reasoning.clone();
        let stream = $crate::impl_sdk_model_provider!(
            @stream_turn $self, $request, events, stream_turn_steerable, [options, steering, persistent_reasoning]
        );
        match guard {
            None => stream,
            Some(turn) => ::std::boxed::Box::pin(async move {
                ::tokio::select! {
                    biased;
                    _ = turn.expired() => Err($crate::providers::sdk_contract::persistent_timeout()),
                    result = stream => result,
                }
            }),
        }
    }};
    (@send_turn_stream $self:ident, $request:ident, $context:ident, [@request_options $($cap:tt)*], []) => {{
        let ::rho_sdk::provider::ProviderTurnContext { events, options, .. } = $context;
        $crate::impl_sdk_model_provider!(
            @stream_turn $self, $request, events, stream_turn_with_options, [options]
        )
    }};
    (@send_turn_stream $self:ident, $request:ident, $context:ident, [], []) => {{
        let ::rho_sdk::provider::ProviderTurnContext { events, .. } = $context;
        $crate::impl_sdk_model_provider!(@stream_turn $self, $request, events, stream_turn, [])
    }};
    (@stream_turn $self:ident, $request:ident, $events:ident, $method:ident, [$($arg:ident),*]) => {
        ::std::boxed::Box::pin(async move {
            $crate::impl_sdk_model_provider!(@gate_images $self, $request, gated_messages);
            let cancellation = $request.cancellation.clone();
            let pending = ::std::sync::Arc::new(::std::sync::Mutex::new(
                ::std::collections::VecDeque::new(),
            ));
            let notify = ::std::sync::Arc::new(::tokio::sync::Notify::new());
            let mut on_event = $crate::providers::sdk_contract::callback_event_sink(
                cancellation.clone(),
                ::std::sync::Arc::clone(&pending),
                ::std::sync::Arc::clone(&notify),
            );
            let mut on_request_event =
                $crate::providers::sdk_contract::callback_request_event_sink(
                    cancellation.clone(),
                    ::std::sync::Arc::clone(&pending),
                    ::std::sync::Arc::clone(&notify),
                );
            let provider = $self.$method(
                $request,
                $($arg,)*
                &mut on_event,
                &mut on_request_event,
            );
            $crate::providers::sdk_contract::drive_callback_stream(
                cancellation,
                $events,
                pending,
                notify,
                provider,
            )
            .await
        })
    };
    // Shadows `$request` with a copy whose messages passed image gating. The
    // gated history binds to `$messages` so it outlives the borrowed request.
    // Every arm that hands a `ModelRequest` to the transport must gate first.
    (@gate_images $self:ident, $request:ident, $messages:ident) => {
        let $messages = $crate::providers::image_input::gate_images(
            &$self.model_identity(),
            $request.messages,
        );
        let $request = ::rho_sdk::model::ModelRequest {
            messages: &$messages,
            ..$request
        };
    };
    (@native_compact_method) => {};
    (@native_compact_method @native_compact_options) => {
        fn native_compact<'a>(
            &'a self,
            request: ::rho_sdk::model::ModelRequest<'a>,
            options: ::rho_sdk::provider::ModelRequestOptions,
        ) -> ::std::option::Option<::rho_sdk::provider::NativeCompactionFuture<'a>> {
            if !self.native_compact_available() {
                return ::std::option::Option::None;
            }
            ::std::option::Option::Some(::std::boxed::Box::pin(async move {
                $crate::impl_sdk_model_provider!(@gate_images self, request, gated_messages);
                match self.native_compact_turn(request, options).await {
                    ::std::result::Result::Ok(response) => response.into(),
                    ::std::result::Result::Err(error) => {
                        ::rho_sdk::provider::NativeCompactionResponse::failure(
                            $crate::providers::sdk_contract::provider_error_from_model_error(error),
                        )
                    }
                }
            }))
        }
    };
    (@native_compact_method @native_compact) => {
        fn native_compact<'a>(
            &'a self,
            request: ::rho_sdk::model::ModelRequest<'a>,
            _options: ::rho_sdk::provider::ModelRequestOptions,
        ) -> ::std::option::Option<::rho_sdk::provider::NativeCompactionFuture<'a>> {
            if !self.native_compact_available() {
                return ::std::option::Option::None;
            }
            ::std::option::Option::Some(::std::boxed::Box::pin(async move {
                $crate::impl_sdk_model_provider!(@gate_images self, request, gated_messages);
                match self.native_compact_turn(request).await {
                    ::std::result::Result::Ok(response) => response.into(),
                    ::std::result::Result::Err(error) => {
                        ::rho_sdk::provider::NativeCompactionResponse::failure(
                            $crate::providers::sdk_contract::provider_error_from_model_error(error),
                        )
                    }
                }
            }))
        }
    };
}

#[cfg(test)]
#[path = "sdk_contract_tests.rs"]
mod tests;
