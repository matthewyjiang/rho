//! The ACP errors for what the daemon connection (`rho_daemon_link::daemon_client`)
//! reports: a daemon that could not be reached, a refused request, or a
//! connection that closed under a session.

use agent_client_protocol::Error as AcpError;
use rho_protocol::{ClientError, ErrorCode};

use rho_daemon_link::daemon_client::DaemonError;
use rho_daemon_link::daemon_connect::Unreachable;

pub(super) fn unreachable(error: Unreachable) -> AcpError {
    AcpError::internal_error().data(error.to_string())
}

pub(super) fn request_failed(error: DaemonError) -> AcpError {
    match error {
        DaemonError::Unreachable(error) => unreachable(error),
        DaemonError::Request(error) => daemon_error(&error),
    }
}

/// The ACP error for a daemon refusal.
pub(super) fn daemon_error(error: &ClientError) -> AcpError {
    let message = match error {
        ClientError::Rpc { error, .. } => error.message.clone(),
        other => other.to_string(),
    };
    let acp_error = match error.error_code() {
        Some(
            ErrorCode::InvalidParams
            | ErrorCode::SessionOpenFailed
            | ErrorCode::PermissionModeUnsupported,
        ) => AcpError::invalid_params(),
        // As a failed turn's: the daemon's own message, which names how to
        // sign in and quotes neither a credential nor the provider, and no
        // data.
        Some(ErrorCode::SignInRequired) => {
            return AcpError::new(agent_client_protocol::ErrorCode::AUTH_REQUIRED, message);
        }
        Some(ErrorCode::SessionNotFound | ErrorCode::SessionNotLoaded) => {
            super::resource_not_found(None)
        }
        Some(
            ErrorCode::SessionBusy
            | ErrorCode::SessionInUse
            | ErrorCode::LoginBusy
            | ErrorCode::EnvironmentOverride
            | ErrorCode::ProjectTrustMismatch
            | ErrorCode::ModelRequired
            | ErrorCode::InvalidRequest,
        ) => AcpError::invalid_request(),
        Some(ErrorCode::DaemonStopping) => {
            return AcpError::internal_error().data("rho daemon is stopping");
        }
        _ => AcpError::internal_error(),
    };
    acp_error.data(message)
}

/// Why a session's prompt failed when its connection closed under it.
pub(super) fn lost() -> AcpError {
    AcpError::internal_error().data("lost the connection to the rho daemon")
}
