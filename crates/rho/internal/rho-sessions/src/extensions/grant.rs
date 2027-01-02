//! The reviewed digest authorizes execution. The permission lists are only
//! for showing what changed at the next review.
use super::Definition;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct Grant {
    pub digest: [u8; 32],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<String>,
    runs: Vec<String>,
    writes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    git_hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    env: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tools: Vec<rho_protocol::ExtensionTool>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    Invalid(String),
    MissingGuard,
    /// The original copy is in the update staging directory, not installed.
    Interrupted(String),
    Disabled,
    Enabled,
    NeedsApproval,
    /// It was approved without the guard, hosts, variables or tools it has now.
    Changed,
    CodeChanged,
    PermissionsChanged {
        runs: Vec<String>,
        writes: Vec<String>,
    },
}

impl Grant {
    pub fn new(name: &str, digest: [u8; 32], definition: Definition) -> Self {
        let tools = definition.tools();
        Self {
            digest,
            guard: definition.guard.then(|| name.to_owned()),
            runs: definition.runs,
            writes: definition.writes,
            git_hosts: definition.git_hosts,
            env: definition.env,
            tools,
        }
    }

    /// Only exact grants can authorize execution. Early ones compared
    /// permissions, not source.
    pub fn approved_digest(bytes: &[u8]) -> Option<[u8; 32]> {
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .map(|grant| grant.digest)
    }

    pub fn status(bytes: &[u8], digest: [u8; 32], definition: &Definition) -> Status {
        let approved = Self::approved_digest(bytes);
        if approved == Some(digest) {
            if definition.guard
                && !serde_json::from_slice::<Self>(bytes).is_ok_and(|g| g.guard.is_some())
            {
                return Status::NeedsApproval;
            }
            return Status::Enabled;
        }
        let (runs, writes) = if let Ok(grant) = serde_json::from_slice::<Self>(bytes) {
            if definition.guard != grant.guard.is_some()
                || definition.git_hosts != grant.git_hosts
                || definition.env != grant.env
                || definition.tools() != grant.tools
            {
                return Status::Changed;
            }
            (grant.runs, grant.writes)
        } else if let Ok((_, runs, writes)) =
            serde_json::from_slice::<(String, Vec<String>, Vec<String>)>(bytes)
        {
            (runs, writes)
        } else {
            return Status::NeedsApproval;
        };
        if runs != definition.runs || writes != definition.writes {
            Status::PermissionsChanged { runs, writes }
        } else if approved.is_some() {
            Status::CodeChanged
        } else {
            Status::NeedsApproval
        }
    }
}
