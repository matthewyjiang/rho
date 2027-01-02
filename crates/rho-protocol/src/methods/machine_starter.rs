//! The linked machine that starts a session with no session of its own, on
//! behalf of an outside agent there, such as an MCP client of its
//! `rho mcp serve` (`docs/mesh.md`), as the request that starts it names it.
//! A daemon takes it once it names [`super::DaemonFeature::MachineStarter`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::DaemonId;

/// A linked machine that started a session through session control with no
/// session of its own there, as an outside agent's call did: "node0, via
/// grok". The session runs held to what this machine lets that machine
/// do, as one a session of it started does, with no session to tell how
/// its turns end: its starter learns that by waiting on it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MachineStarter {
    /// The machine's daemon.
    pub machine: DaemonId,
    /// What the session was started through on that machine, for people
    /// to read: the name of the MCP server token the outside agent called
    /// with. A label, never a credential. Absent when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

impl MachineStarter {
    /// The daemon `machine`, starting a session through `via`.
    pub fn new(machine: DaemonId, via: Option<String>) -> Self {
        Self { machine, via }
    }
}

#[cfg(test)]
#[path = "machine_starter_tests.rs"]
mod tests;
