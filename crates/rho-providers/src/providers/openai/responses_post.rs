//! OpenAI/Codex credential policy for the shared Responses HTTP transport.

use crate::{
    auth::credential_command::{CommandAuth, IssuedCredential},
    credentials::CodexTokens,
    model::ModelError,
    protocol::openai_responses::ResponsesBody,
    providers::responses_http::{
        ResponsesEndpoint, ResponsesHttpAuth, ResponsesHttpResult, ResponsesHttpTransport,
    },
};

use super::auth::{refresh_codex_token_at, Auth};
use super::codex_request::codex_routing_hint;

pub(crate) const DEFAULT_CODEX_REFRESH_URL: &str = "https://auth.openai.com/oauth/token";

/// Codex Responses headers: bearer, `codex-cli` UA, originator, beta, account, routing hint.
pub(crate) fn codex_http_auth(tokens: &CodexTokens, routing_hint: &str) -> ResponsesHttpAuth {
    let mut auth = ResponsesHttpAuth::bearer(&tokens.access_token, "codex-cli")
        .with_header("originator", "codex_cli_rs")
        .with_header("OpenAI-Beta", "responses=experimental")
        .with_header("x-codex-routing-hint", routing_hint);
    if let Some(account_id) = tokens.account_id.as_deref() {
        auth = auth.with_header("ChatGPT-Account-ID", account_id);
    }
    auth
}

/// Posts a Responses create/compact body with OpenAI credential policy.
///
/// Keyless and API-key hosts never refresh. Codex refreshes once on `401`
/// when a refresh token is present.
pub(crate) async fn post(
    http: &ResponsesHttpTransport<'_>,
    client: &reqwest::Client,
    auth: Option<&Auth>,
    refresh_url: &str,
    endpoint: ResponsesEndpoint,
    body: &ResponsesBody,
    cancellation: Option<&rho_sdk::CancellationToken>,
) -> ResponsesHttpResult {
    match auth {
        None => {
            http.post_json(&ResponsesHttpAuth::keyless(), endpoint, body, cancellation)
                .await
        }
        Some(Auth::ApiKey(key)) => {
            http.post_json(
                &ResponsesHttpAuth::api_key(key),
                endpoint,
                body,
                cancellation,
            )
            .await
        }
        Some(Auth::Command(auth)) => post_command(http, auth, endpoint, body, cancellation).await,
        Some(auth) => {
            post_codex(
                http,
                client,
                auth,
                refresh_url,
                endpoint,
                body,
                cancellation,
            )
            .await
        }
    }
}

/// A credential command's token, run once more when the host answers `401`.
async fn post_command(
    http: &ResponsesHttpTransport<'_>,
    auth: &CommandAuth,
    endpoint: ResponsesEndpoint,
    body: &ResponsesBody,
    cancellation: Option<&rho_sdk::CancellationToken>,
) -> ResponsesHttpResult {
    let issued = match auth.current().await {
        Ok(issued) => issued,
        Err(error) => return ResponsesHttpResult::err(error),
    };
    http.post_json_refreshing(
        &command_http_auth(&issued),
        || async {
            let fresh = auth.refresh(&issued).await?;
            Ok(Some(command_http_auth(&fresh)))
        },
        || Ok(()),
        endpoint,
        body,
        cancellation,
    )
    .await
}

fn command_http_auth(issued: &IssuedCredential) -> ResponsesHttpAuth {
    ResponsesHttpAuth::api_key(issued.token())
}

async fn post_codex(
    http: &ResponsesHttpTransport<'_>,
    client: &reqwest::Client,
    auth: &Auth,
    refresh_url: &str,
    endpoint: ResponsesEndpoint,
    body: &ResponsesBody,
    cancellation: Option<&rho_sdk::CancellationToken>,
) -> ResponsesHttpResult {
    let Auth::Codex {
        source,
        refresh_store,
        ..
    } = auth
    else {
        return ResponsesHttpResult::err(ModelError::InvalidResponse(
            "Codex tokens requested for non-Codex auth".into(),
        ));
    };
    let tokens = match auth.codex_tokens_for_request() {
        Ok(tokens) => tokens,
        Err(error) => return ResponsesHttpResult::err(error),
    };
    let routing_hint = match codex_routing_hint(body) {
        Ok(routing_hint) => routing_hint,
        Err(error) => return ResponsesHttpResult::err(error),
    };
    let request_auth = codex_http_auth(&tokens, &routing_hint);
    let Some(refresh_token) = tokens.refresh_token.clone() else {
        return http
            .post_json(&request_auth, endpoint, body, cancellation)
            .await;
    };

    let source = *source;
    let refresh_store = refresh_store.clone();
    let previous = tokens;
    let refresh_url = refresh_url.to_string();
    let client = client.clone();
    let refreshed_routing_hint = routing_hint.clone();
    http.post_json_refreshing(
        &request_auth,
        move || {
            let auth = auth;
            async move {
                let refreshed = refresh_codex_token_at(
                    &client,
                    refresh_store.as_ref(),
                    &refresh_token,
                    source,
                    &previous,
                    &refresh_url,
                )
                .await?;
                auth.remember_refreshed_codex_tokens(refreshed.clone());
                Ok(Some(codex_http_auth(&refreshed, &refreshed_routing_hint)))
            }
        },
        || Ok(()),
        endpoint,
        body,
        cancellation,
    )
    .await
}
