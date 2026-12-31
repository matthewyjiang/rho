//! What the daemon does when it sends a client that asked for compression
//! uncompressed: logs why, so a cap someone hits is visible.

use rho_protocol::{methods::ClientInfo, CompressionDeclined, CompressionHooks};

use super::DaemonHost;

impl CompressionHooks for DaemonHost {
    fn declined(&self, client: &ClientInfo, declined: &CompressionDeclined) {
        let message = "sending a client that asked for compression uncompressed";
        match declined {
            // Its operator chose that, for every connection.
            CompressionDeclined::TurnedOff => {
                tracing::debug!(target: "rho_coding_agent::app::daemon_host::compression", client = %client.name, %declined, "{message}");
            }
            _ => tracing::warn!(target: "rho_coding_agent::app::daemon_host::compression",
                client = %client.name,
                version = %client.version,
                %declined,
                "{message}"
            ),
        }
    }
}
