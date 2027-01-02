//! Signs in on a provider's page, which gives this computer an API key.
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::{net::TcpListener, time::timeout};
use url::Url;

use crate::{model::TransportError, provider::BrowserKeyLogin};

use super::login_dispatch::AuthenticationError::{self, Flow};
use super::loopback::{
    bind_loopback, pkce_challenge, random_token, wait_for_oauth_callback, CallbackDecision,
    CallbackWaitError, LoopbackBindError, ResponseBodies,
};

const CALLBACK_PATH_PREFIX: &str = "/callback/";
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const CALLBACK_READ_TIMEOUT: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Serialize)]
struct KeyExchangeRequest<'a> {
    code: &'a str,
    code_verifier: &'a str,
    code_challenge_method: &'static str,
}

#[derive(Deserialize)]
struct KeyExchangeResponse {
    key: Option<String>,
}

#[derive(PartialEq, Eq)]
enum CallbackParse {
    Code(String),
    Denied(String),
    Ignored,
    Invalid,
}

impl std::fmt::Debug for CallbackParse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Code(_) => formatter.write_str("Code([REDACTED])"),
            Self::Denied(_) => formatter.write_str("Denied([REDACTED])"),
            Self::Ignored => formatter.write_str("Ignored"),
            Self::Invalid => formatter.write_str("Invalid"),
        }
    }
}

/// Bound loopback login. The authorize URL is ready before the callback wait.
pub(super) struct WaitingLogin {
    pub(super) authorize_url: String,
    login: &'static BrowserKeyLogin,
    listener: TcpListener,
    callback_path: String,
    verifier: String,
}

pub(super) async fn start(
    login: &'static BrowserKeyLogin,
) -> Result<WaitingLogin, AuthenticationError> {
    let name = login.provider_label;
    let callback_path = format!("{CALLBACK_PATH_PREFIX}{}", random_token(32));
    let bound = bind_loopback(/*port*/ 0, &callback_path)
        .await
        .map_err(|error| match error {
            LoopbackBindError::Bind(error) => Flow(format!(
                "could not bind local {name} OAuth callback listener: {error}"
            )),
            LoopbackBindError::LocalAddress(error) => Flow(format!(
                "could not determine the local {name} OAuth callback address: {error}"
            )),
        })?;
    let verifier = random_token(64);
    Ok(WaitingLogin {
        authorize_url: authorize_url(login, &bound.callback_url, &verifier),
        login,
        listener: bound.listener,
        callback_path,
        verifier,
    })
}

pub(super) async fn complete(waiting: WaitingLogin) -> Result<String, AuthenticationError> {
    let name = waiting.login.provider_label;
    let client = crate::reqwest_client_builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent(crate::rho_user_agent())
        .build()
        .map_err(|error| request_failed(name, error))?;
    let code = timeout(
        CALLBACK_TIMEOUT,
        wait_for_callback(&waiting.listener, &waiting.callback_path, name),
    )
    .await
    .map_err(|_| {
        Flow(format!(
            "timed out waiting for the {name} OAuth browser callback"
        ))
    })??;
    exchange_code(&client, &code, &waiting.verifier, waiting.login).await
}

fn request_failed(name: &str, error: reqwest::Error) -> AuthenticationError {
    let error = TransportError::from_reqwest(error);
    Flow(format!("the {name} OAuth key request failed: {error}"))
}

fn authorize_url(login: &'static BrowserKeyLogin, callback_url: &str, verifier: &str) -> String {
    let mut url = Url::parse(login.authorize_url).expect("a provider's sign-in URL must be valid");
    url.query_pairs_mut()
        .append_pair("callback_url", callback_url)
        .append_pair("code_challenge", &pkce_challenge(verifier))
        .append_pair("code_challenge_method", "S256");
    url.into()
}

async fn wait_for_callback(
    listener: &TcpListener,
    expected_path: &str,
    name: &str,
) -> Result<String, AuthenticationError> {
    let success = format!("Authorization received. Return to Rho to finish {name} login.");
    let failure = format!("{name} login failed. Return to Rho for details and try again.");
    let ignored = format!("This is not the {name} callback.");
    wait_for_oauth_callback(
        listener,
        |request| match parse_callback_http_request(request, expected_path) {
            CallbackParse::Code(code) => CallbackDecision::Success(code),
            CallbackParse::Denied(error) => CallbackDecision::Invalid(Flow(format!(
                "{name} OAuth was denied or failed: {error}"
            ))),
            CallbackParse::Ignored => CallbackDecision::Ignored,
            CallbackParse::Invalid => {
                CallbackDecision::Invalid(Flow(format!("the {name} OAuth callback was invalid")))
            }
        },
        ResponseBodies {
            success: &success,
            failure: &failure,
            ignored: &ignored,
        },
        CALLBACK_READ_TIMEOUT,
    )
    .await
    .map_err(|error| match error {
        CallbackWaitError::Accept(error) => Flow(format!(
            "could not accept an {name} OAuth callback: {error}"
        )),
        CallbackWaitError::Invalid(error) => error,
    })
}

fn parse_callback_http_request(request: &str, expected_path: &str) -> CallbackParse {
    let request_line = request.lines().next().unwrap_or_default().trim();
    if request_line.is_empty() {
        return CallbackParse::Ignored;
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    if !method.eq_ignore_ascii_case("GET") || target.is_empty() {
        return CallbackParse::Ignored;
    }

    let url = match Url::parse(&format!("http://localhost{target}")) {
        Ok(url) => url,
        Err(_) => return CallbackParse::Ignored,
    };
    if url.path() != expected_path {
        return CallbackParse::Ignored;
    }

    let params = url
        .query_pairs()
        .into_owned()
        .collect::<std::collections::HashMap<_, _>>();
    if let Some(error) = params.get("error") {
        return CallbackParse::Denied(
            params
                .get("error_description")
                .cloned()
                .unwrap_or_else(|| error.clone()),
        );
    }
    match params.get("code").cloned() {
        Some(code) if !code.is_empty() => CallbackParse::Code(code),
        _ => CallbackParse::Invalid,
    }
}

async fn exchange_code(
    client: &reqwest::Client,
    code: &str,
    verifier: &str,
    login: &'static BrowserKeyLogin,
) -> Result<String, AuthenticationError> {
    let name = login.provider_label;
    let response = client
        .post(login.exchange_url)
        .json(&KeyExchangeRequest {
            code,
            code_verifier: verifier,
            code_challenge_method: "S256",
        })
        .send()
        .await
        .map_err(|error| request_failed(name, error))?;
    let status = response.status();
    if !status.is_success() {
        return Err(Flow(format!(
            "the {name} OAuth key endpoint returned HTTP {status}"
        )));
    }
    let response: KeyExchangeResponse = response.json().await.map_err(|error| {
        let error = TransportError::from_reqwest(error);
        Flow(format!(
            "the {name} OAuth key response was invalid: {error}"
        ))
    })?;
    response
        .key
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| {
            Flow(format!(
                "the {name} OAuth key response did not include a key"
            ))
        })
}

#[cfg(test)]
#[path = "browser_key_tests.rs"]
mod tests;
