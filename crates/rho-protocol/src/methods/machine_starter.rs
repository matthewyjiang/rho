//! Sessions a linked machine starts with no session of its own, on behalf
//! of an outside agent there, such as an MCP client of its `rho mcp serve`
//! (`docs/mesh.md`): the machine that started one, as the machine it runs
//! on records it ([`MachineStarter`]), and the session, as the machine that
//! started it lists it ([`HolderRemoteSession`]). A daemon takes and
//! reports them once it names [`super::DaemonFeature::MachineStarter`].

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DaemonId, JobState, SessionAddress};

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

/// A session of a linked machine that an outside agent of this daemon's,
/// holding no session here, started through session control, as
/// [`super::SessionListDetailedResponse::remote_by_holder`] lists it: what
/// this daemon last heard of it.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): list these beside RemoteSessionSummary under a starter that is a session or a holder, and remove HolderRemoteSession and SessionListDetailedResponse::remote_by_holder.
///
/// [`super::RemoteSessionSummary::parent`] names a session and is required,
/// so a session no session here started cannot be listed there in a minor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HolderRemoteSession {
    /// The session, on its machine.
    pub address: SessionAddress,
    /// What this machine calls that machine, as when it last heard of the
    /// session.
    pub machine: String,
    /// Whose call started it: the name of the MCP server token its outside
    /// agent called with.
    pub holder: String,
    /// Its workspace on its machine, as it was started in.
    pub cwd: PathBuf,
    /// Its title, as last heard; absent until this daemon heard one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Its job's state, as last heard; absent until this daemon heard one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<JobState>,
    /// Unix time, in seconds, when this daemon last heard of it.
    pub updated_at: u64,
    /// Unix time, in seconds, since when this daemon hears no more of it,
    /// as the two machines were unlinked then; absent while they are
    /// linked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detached_since: Option<u64>,
    /// The child's job on its machine, as last heard on a live link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<super::JobSummary>,
}

impl HolderRemoteSession {
    /// Session `address`, of the machine this one calls `machine`, which
    /// `holder`'s call started in `cwd`, last heard of at `updated_at`,
    /// with no title or state heard yet.
    pub fn new(
        address: SessionAddress,
        machine: impl Into<String>,
        holder: impl Into<String>,
        cwd: PathBuf,
        updated_at: u64,
    ) -> Self {
        Self {
            address,
            machine: machine.into(),
            holder: holder.into(),
            cwd,
            title: None,
            state: None,
            updated_at,
            detached_since: None,
            job: None,
        }
    }

    /// It, heard of no more since `detached_since`, if the two machines
    /// were unlinked.
    #[must_use]
    pub fn detached_since(self, detached_since: Option<u64>) -> Self {
        Self {
            detached_since,
            ..self
        }
    }

    /// It, titled `title` and in `state`, as last heard.
    #[must_use]
    pub fn heard(self, title: Option<String>, state: Option<JobState>) -> Self {
        Self {
            title,
            state,
            ..self
        }
    }
}

#[cfg(test)]
#[path = "machine_starter_tests.rs"]
mod tests;
