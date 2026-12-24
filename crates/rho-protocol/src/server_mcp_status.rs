//! `rho/mcp/get`, which reads what the daemon knows about this machine's
//! `rho mcp serve`: the [`McpStatusService`] that answers it, which
//! [`crate::HostService::mcp_status`] hands out. A linked machine's
//! connection never reaches it (`Declared::permit`).

use std::future::Future;

use crate::methods::*;
use crate::{server_codec::unsupported, RpcError};

/// The daemon's answer to [`MCP_GET`]. It answers
/// [`crate::ErrorCode::MethodNotFound`] unless overridden; a daemon that
/// answers it names [`DaemonFeature::McpStatus`]. An implementor reads the
/// running servers' records, the token and webhook stores, and the last
/// deliveries, changes none of them, and returns no secret.
pub trait McpStatusService: Send + Sync {
    /// Answers `rho/mcp/get`.
    fn get(
        &self,
        params: McpGetParams,
    ) -> impl Future<Output = Result<McpGetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(MCP_GET)
    }
}
