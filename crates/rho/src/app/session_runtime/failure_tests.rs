use pretty_assertions::assert_eq;
use rho_protocol::{TurnError, TurnErrorKind};

use super::turn_error;
use crate::config::{AuthOrigin, Config};

/// A session config whose model runs on `provider` with `auth`.
fn model(provider: &str, auth: &str) -> Config {
    Config::with_model(provider, "model", auth)
}

// Covers: a failure's kind comes from the typed errors in its chain, never
// its text; its message says each cause once (dropping only a cause its
// error's message ends with), except an authentication
// failure's, which names only the provider and auth and how to log in.
// Owner: session runtime (why a turn failed)
#[test]
fn a_failure_is_classified_by_type_and_hides_authentication_text() {
    let provider = |kind| {
        anyhow::Error::new(rho_sdk::Error::Provider(rho_sdk::ProviderError::new(
            kind,
            "token fixture-secret rejected",
            rho_sdk::Retryability::Permanent,
        )))
    };
    let tool = anyhow::Error::new(rho_sdk::Error::Tool(rho_sdk::tool::ToolError::new(
        rho_sdk::tool::ToolErrorKind::Execution,
        "host failed",
    )))
    .context("the turn's tools stopped");
    let cases = [
        (
            provider(rho_sdk::ProviderErrorKind::Authentication),
            TurnErrorKind::Authentication,
            "authentication failed for xai (auth: xai-oauth); run /login xai or pass --auth xai-api-key",
        ),
        (
            provider(rho_sdk::ProviderErrorKind::Other),
            TurnErrorKind::Provider,
            "xai: provider failed: token fixture-secret rejected",
        ),
        (
            tool,
            TurnErrorKind::ToolHost,
            "the turn's tools stopped: tool failed: host failed",
        ),
        (
            anyhow::anyhow!("provider unavailable"),
            TurnErrorKind::Other,
            "provider unavailable",
        ),
        (
            anyhow::anyhow!("disk full").context("write failed: disk full at /tmp"),
            TurnErrorKind::Other,
            "write failed: disk full at /tmp: disk full",
        ),
    ];
    for (error, kind, message) in cases {
        assert_eq!(
            turn_error(&error, &model("xai", "xai-oauth")),
            TurnError {
                kind,
                message: message.into(),
            },
            "{error:#}"
        );
    }
}

// Covers: a provider failure in a session whose compaction summarizer runs
// on another provider names no host, since the summarizer may be the one
// that failed; a summarizer on the session's own provider keeps the name.
// Owner: session runtime (why a turn failed)
#[test]
fn a_provider_failure_names_no_host_another_summarizer_may_own() {
    let error = anyhow::Error::new(rho_sdk::Error::Provider(rho_sdk::ProviderError::new(
        rho_sdk::ProviderErrorKind::Unavailable,
        "provider request failed to connect",
        rho_sdk::Retryability::Retryable,
    )));
    for (summarizer, expected) in [
        (
            "provider = \"openai\"\nmodel = \"gpt-5.5-mini\"\nauth = \"api-key\"\n",
            "provider failed: provider request failed to connect",
        ),
        (
            "provider = \"xai\"\nmodel = \"grok-4\"\nauth = \"xai-oauth\"\n",
            "xai: provider failed: provider request failed to connect",
        ),
    ] {
        let mut session =
            Config::parse_settings(&format!("[internal_agents.compaction]\n{summarizer}")).unwrap();
        session.set_conversation_model(
            "xai".into(),
            "grok-4.5".into(),
            "xai-oauth".into(),
            AuthOrigin::Inferred,
        );
        assert_eq!(
            turn_error(&error, &session).message,
            expected,
            "{summarizer}"
        );
    }
}

// Covers: an authentication failure's message offers `--auth` only for the
// provider's other keyed mode, if it has one.
// Owner: session runtime (why a turn failed)
#[test]
fn an_authentication_failure_names_the_way_to_log_in() {
    let error = anyhow::Error::new(rho_sdk::Error::Provider(rho_sdk::ProviderError::new(
        rho_sdk::ProviderErrorKind::Authentication,
        "token fixture-secret rejected",
        rho_sdk::Retryability::Permanent,
    )));
    for (provider, auth, expected) in [
        (
            "openai-codex",
            "codex",
            "authentication failed for openai-codex (auth: codex); run /login openai-codex",
        ),
        (
            "xai",
            "xai-api-key",
            "authentication failed for xai (auth: xai-api-key); run /login xai or pass --auth xai-oauth",
        ),
    ] {
        assert_eq!(
            turn_error(&error, &model(provider, auth)).message,
            expected,
            "{provider}/{auth}"
        );
    }
}

// Covers: a host signed in to by its credential command has no login, so
// its authentication failure says why the command failed, in rho's words,
// or that the host refused the token, never a `/login` hint.
// Owner: session runtime (why a turn failed).
#[test]
fn a_credential_command_failure_says_why() {
    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    rho_providers::provider::install_custom_openai_compatible_providers([
        rho_providers::provider::CustomProviderSpec::new("gateway", None)
            .with_auth(rho_providers::provider::CustomHostAuth::Command),
    ])
    .unwrap();
    let refused = |message: &str| {
        anyhow::Error::new(rho_sdk::Error::Provider(rho_sdk::ProviderError::new(
            rho_sdk::ProviderErrorKind::Authentication,
            message,
            rho_sdk::Retryability::Permanent,
        )))
    };
    let failed =
        "the credential command for gateway failed: /home/u/bin/token exited with status 3";
    let cases = [
        (
            refused(failed),
            format!("authentication failed for gateway (auth: gateway-command): {failed}"),
        ),
        (
            refused("HTTP 401"),
            "authentication failed for gateway (auth: gateway-command): the host refused the token its credential command printed; check providers.custom.gateway.auth in config.toml".to_owned(),
        ),
    ];
    let messages: Vec<String> = cases
        .iter()
        .map(|(error, _)| turn_error(error, &model("gateway", "gateway-command")).message)
        .collect();
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
    assert_eq!(messages, cases.map(|(_, expected)| expected).to_vec());
}

// Covers: a Bedrock turn that could not sign says why in Rho's words (a
// missing CLI and an expired session differ), and one Bedrock refused says
// it was refused, whichever auth mode the session runs on. The answer's
// status tells them apart, not how the message starts.
// Owner: session runtime (why a turn failed).
#[test]
fn a_bedrock_authentication_failure_says_what_failed() {
    let failed = |message: &str, status: Option<u16>| {
        let error = rho_sdk::ProviderError::new(
            rho_sdk::ProviderErrorKind::Authentication,
            message,
            rho_sdk::Retryability::Permanent,
        );
        anyhow::Error::new(rho_sdk::Error::Provider(match status {
            Some(status) => error.with_http_status(status),
            None => error,
        }))
    };
    let missing =
        "the AWS CLI (`aws`) was not found on PATH; install AWS CLI v2 to sign Bedrock requests";
    let expired = "the AWS login of profile `work` expired. Sign in to AWS Bedrock again";
    for (auth, message, status, expected) in [
        (
            "aws-login",
            missing,
            None,
            format!("aws-bedrock could not sign the request: {missing}"),
        ),
        (
            "aws-login",
            expired,
            None,
            format!("aws-bedrock could not sign the request: {expired}"),
        ),
        (
            "aws-login",
            "HTTP proxy settings are missing",
            None,
            "aws-bedrock could not sign the request: HTTP proxy settings are missing".to_owned(),
        ),
        (
            "aws-bedrock-api-key",
            "HTTP 403",
            Some(403),
            "AWS Bedrock refused the request (HTTP 403): the credentials or API key may have expired, or may not invoke this model; sign in to AWS Bedrock again".to_owned(),
        ),
    ] {
        let error = turn_error(&failed(message, status), &model("aws-bedrock", auth));
        assert_eq!(
            (error.kind, error.message),
            (TurnErrorKind::Authentication, expected),
            "{auth}: {message}"
        );
    }

    // Without a region the provider is never built, so no request fails.
    let region = "no AWS region for Bedrock";
    let unbuilt = anyhow::Error::new(rho_providers::model::ModelError::SignIn(region.into()));
    let error = turn_error(&unbuilt, &model("aws-bedrock", "aws-login"));
    assert_eq!(
        (error.kind, error.message),
        (
            TurnErrorKind::Authentication,
            format!("aws-bedrock could not sign the request: {region}")
        )
    );
}
