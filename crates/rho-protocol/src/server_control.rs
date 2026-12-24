//! `rho/session_control/act`, which runs a session-control call for a
//! front end on the daemon's machine: the [`ControlService`] that answers
//! it, which [`crate::HostService::control`] hands out. The dispatcher
//! refuses it to a connection the bridge opened before it decodes the
//! params (`Declared::permit`).

use std::future::Future;

use crate::methods::*;
use crate::{server_codec::unsupported, RpcError};

/// The daemon's answer to [`SESSION_CONTROL_ACT`]. It answers
/// [`crate::ErrorCode::MethodNotFound`] unless overridden; a daemon that answers
/// it names [`DaemonFeature::ControlAct`]. An implementor holds the call
/// to the holder, grant and limits it names, and counts each holder's
/// sessions across every call it answers, whichever connection made it.
pub trait ControlService: Send + Sync {
    /// Answers `rho/session_control/act`: runs, or with
    /// [`SessionControlActParams::check_only`] only checks, one
    /// session-control action. A failed or refused action is
    /// [`crate::ErrorCode::SessionControlFailed`]. Only a connection on the
    /// daemon's own socket reaches it.
    fn act(
        &self,
        params: SessionControlActParams,
    ) -> impl Future<Output = Result<SessionControlActResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_CONTROL_ACT)
    }
}
