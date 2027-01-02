//! Loopback redirect endpoint for the MCP authorization code flow.
//!
//! The listener binds an ephemeral port on 127.0.0.1 before the authorization
//! URL is built, so the redirect URI Rho registers is the one it is already
//! listening on. Only the exact callback path with a matching CSRF `state` is
//! answered as success; every other target gets a non-success response and the
//! wait continues, so a stray browser request or a crafted link with the wrong
//! state cannot end the login or pre-empt the real browser callback.

use std::{convert::Infallible, io};

use anyhow::Context;
use rho_providers::auth::loopback::{
    bind_loopback, wait_for_oauth_callback, BoundLoopback, CallbackDecision, CallbackWaitError,
    LoopbackBindError, ResponseBodies, CALLBACK_READ_TIMEOUT,
};

pub(super) const CALLBACK_PATH: &str = "/oauth/callback";

const STATE_MISMATCH_BODY: &str =
    "This authorization response did not match the pending Rho login. Waiting for the correct one.";
const BODIES: ResponseBodies<'static> = ResponseBodies {
    success: "Rho is authorized for this MCP server. You can close this tab.",
    // Nothing fails the wait: what doesn't match is waited past.
    failure: STATE_MISMATCH_BODY,
    ignored: STATE_MISMATCH_BODY,
};

/// A bound loopback endpoint waiting for one authorization redirect.
pub(super) struct LoopbackRedirect(BoundLoopback);

impl LoopbackRedirect {
    pub(super) async fn bind() -> anyhow::Result<Self> {
        let bound = bind_loopback(/*port*/ 0, CALLBACK_PATH).await;
        bound
            .map(Self)
            .map_err(|error| match error {
                LoopbackBindError::Bind(error) | LoopbackBindError::LocalAddress(error) => error,
            })
            .context("could not bind the local MCP OAuth callback listener")
    }

    /// The exact redirect URI to register with the authorization server.
    pub(super) fn redirect_uri(&self) -> &str {
        &self.0.callback_url
    }

    /// Wait for the authorization redirect whose `state` matches `expected_state`.
    ///
    /// RFC 8252 §8.9 requires rejecting responses whose state does not match
    /// the pending request. Mismatched or absent state must not terminate the
    /// wait or receive a success page; the matching browser callback must still
    /// be accepted afterward.
    pub(super) async fn wait_for_redirect(&self, expected_state: &str) -> anyhow::Result<String> {
        let target = wait_for_oauth_callback(
            &self.0.listener,
            |request| match callback_target(request, expected_state) {
                Some(target) => CallbackDecision::<_, Infallible>::Success(target.to_owned()),
                None => CallbackDecision::Ignored,
            },
            BODIES,
            CALLBACK_READ_TIMEOUT,
        )
        .await
        .map_err(|error| -> io::Error {
            match error {
                CallbackWaitError::Accept(error) => error,
                CallbackWaitError::Invalid(never) => match never {},
            }
        })
        .context("MCP OAuth callback listener failed")?;
        Ok(format!("http://{}{target}", self.0.listener.local_addr()?))
    }
}

/// Extract the request target when the request is our callback for this round.
///
/// Requires the exact callback path and a `state` parameter equal to the CSRF
/// token Rho put in the authorization URL, so neither a stray browser probe nor
/// a crafted link with a different state can complete the login.
pub(super) fn callback_target<'a>(request: &'a str, expected_state: &str) -> Option<&'a str> {
    let mut parts = request.lines().next()?.split_whitespace();
    let (method, target) = (parts.next()?, parts.next()?);
    let url = url::Url::parse(&format!("http://127.0.0.1{target}")).ok()?;
    // Anything before the first `/` would become part of the host.
    let ours = method == "GET"
        && target.starts_with('/')
        && url.path() == CALLBACK_PATH
        && redirect_state(&url).as_deref() == Some(expected_state);
    ours.then_some(target)
}

/// The CSRF `state` a redirect carries, read as rmcp's
/// `AuthorizationCallback::from_redirect_url` reads the one
/// `exchange_code_for_token_with_issuer` checks: decoded
/// `application/x-www-form-urlencoded` pairs, the last of several winning.
/// Whichever listener takes the redirect accepts exactly that value.
pub(super) fn redirect_state(url: &url::Url) -> Option<std::borrow::Cow<'_, str>> {
    url.query_pairs()
        .filter(|(name, _)| name == "state")
        .last()
        .map(|(_, value)| value)
}

/// Pull the CSRF `state` parameter out of the authorization URL rmcp built.
pub(super) fn state_from_authorization_url(auth_url: &str) -> anyhow::Result<String> {
    let url = url::Url::parse(auth_url).context("authorization URL was not a valid URL")?;
    url.query_pairs()
        .find(|(name, _)| name == "state")
        .map(|(_, value)| value.into_owned())
        .context("authorization URL carried no `state` parameter")
}

#[cfg(test)]
#[path = "callback_tests.rs"]
mod tests;
