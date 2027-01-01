//! The daemon's side of `rho/runtime/sign_in_status`: whether the agent a
//! client's session would run is signed in ([`rho_other_agents::runtime_sign_in`]).

use rho_protocol::{
    self as wire, ErrorCode, RpcError, RuntimeSignInStatusParams, RuntimeSignInStatusResponse,
};

use super::{
    logins::{LoginKey, Logins},
    sessions::session_environment,
};
use rho_other_agents::{
    agent_runtime::AgentRuntime,
    runtime_sign_in::{SignIn, SignInState},
};

/// Asks the program a session of the client's would run, in that session's
/// environment, and answers once it did. A program that is missing or gives
/// no answer is unknown, not an error.
pub(super) async fn status(
    params: RuntimeSignInStatusParams,
) -> Result<RuntimeSignInStatusResponse, RpcError> {
    let sign_in = AgentRuntime::try_from(params.runtime)
        .ok()
        .and_then(SignIn::of)
        .ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                "this daemon can only tell the sign-in of the runtimes `claude-cli` and `antigravity`",
            )
        })?;
    let environment = session_environment(&params.environment)?;
    let Some(program) = sign_in.program(&environment) else {
        return Ok(RuntimeSignInStatusResponse::new(
            wire::RuntimeSignInState::Unknown,
            None,
        ));
    };
    let (state, account_label) = sign_in.status(&program, &environment).await;
    let state = match state {
        SignInState::SignedIn => wire::RuntimeSignInState::SignedIn,
        SignInState::Expired => wire::RuntimeSignInState::Expired,
        SignInState::SignedOut => wire::RuntimeSignInState::SignedOut,
        SignInState::Unknown => wire::RuntimeSignInState::Unknown,
    };
    let mut response = RuntimeSignInStatusResponse::new(state, Some(sign_in.command(&program)));
    response.can_logout = account_label.is_some();
    response.account_label = account_label;
    Ok(response)
}

pub(super) async fn logout(
    logins: &std::sync::Arc<Logins>,
    params: wire::RuntimeLogoutParams,
) -> Result<wire::RuntimeLogoutResponse, RpcError> {
    if params.runtime != wire::AgentRuntime::ClaudeCli {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "only Claude Code supports sign-out",
        ));
    }
    if params.expected_account.trim().is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "expected_account must not be empty",
        ));
    }
    let environment = session_environment(&params.environment)?;
    let runtime = AgentRuntime::ClaudeCli;
    let id = wire::LoginId::new(uuid::Uuid::new_v4().to_string());
    let _slot = logins.claim(
        LoginKey::Runtime(runtime),
        &id,
        &rho_sdk::CancellationToken::new(),
    )?;
    let outcome = match SignIn::ClaudeCode.program(&environment) {
        Some(program) => {
            rho_other_agents::claude_runtime::auth::logout_account(
                &program,
                &environment,
                &params.expected_account,
            )
            .await
        }
        None => wire::RuntimeLogoutOutcome::Unconfirmed,
    };
    tracing::info!(target: "rho_coding_agent::app::daemon_host::runtime_sign_in", runtime = runtime.as_str(), ?outcome, "runtime sign-out finished");
    Ok(wire::RuntimeLogoutResponse::new(outcome))
}
