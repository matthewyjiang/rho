//! `rho/session_control/act`, which runs a session-control call for a
//! front end on the daemon's machine: the [`ControlService`] that answers
//! it, which [`crate::HostService::control`] hands out, and running it for
//! [`crate::server_calls`] on the daemon's own socket only.

use std::future::Future;

use crate::methods::*;
use crate::{server_codec::unsupported, server_host::Caller, ErrorCode, RpcError};

/// The daemon's answer to [`SESSION_CONTROL_ACT`]. It answers
/// [`ErrorCode::MethodNotFound`] unless overridden; a daemon that answers
/// it names [`DaemonFeature::ControlAct`]. An implementor holds the call
/// to the holder, grant and limits it names, and counts each holder's
/// sessions across every call it answers, whichever connection made it.
pub trait ControlService: Send + Sync {
    /// Answers `rho/session_control/act`: runs, or with
    /// [`SessionControlActParams::check_only`] only checks, one
    /// session-control action. A failed or refused action is
    /// [`ErrorCode::SessionControlFailed`]. Only a connection on the
    /// daemon's own socket reaches it.
    fn act(
        &self,
        params: SessionControlActParams,
    ) -> impl Future<Output = Result<SessionControlActResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_CONTROL_ACT)
    }
}

/// Runs `params` on `control` for `caller`, refusing a connection the
/// bridge opened: what the call may do is what its front end names, which
/// only a process of the daemon's machine may.
pub(crate) async fn act(
    control: &impl ControlService,
    caller: &Caller,
    params: SessionControlActParams,
) -> Result<SessionControlActResponse, RpcError> {
    if caller.is_bridged() {
        return Err(RpcError::new(
            ErrorCode::LocalOnly,
            format!(
                "{SESSION_CONTROL_ACT} is served on the daemon's own socket only, not through its bridge"
            ),
        ));
    }
    control.act(params).await
}
