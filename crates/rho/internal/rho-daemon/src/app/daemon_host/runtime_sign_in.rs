//! The daemon's side of `rho/runtime/sign_in_status`: whether the agent a
//! client's session would run is signed in ([`rho_other_agents::runtime_sign_in`]).

use rho_protocol::{
    self as wire, ErrorCode, RpcError, RuntimeSignInStatusParams, RuntimeSignInStatusResponse,
};

use super::sessions::session_environment;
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
    let state = match sign_in.state(&program, &environment).await {
        SignInState::SignedIn => wire::RuntimeSignInState::SignedIn,
        SignInState::Expired => wire::RuntimeSignInState::Expired,
        SignInState::SignedOut => wire::RuntimeSignInState::SignedOut,
        SignInState::Unknown => wire::RuntimeSignInState::Unknown,
    };
    Ok(RuntimeSignInStatusResponse::new(
        state,
        Some(sign_in.command(&program)),
    ))
}
