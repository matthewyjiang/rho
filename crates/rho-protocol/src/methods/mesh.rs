//! Machines: a person's rho daemons, which each name themselves to their
//! clients with a [`DaemonIdentity`] and may be linked to one another
//! (see [`super::DaemonFeature::Mesh`]).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::DaemonId;

/// Which daemon a client reached: its stable id, which stays as long as
/// its rho home, and the name a person knows its machine by. Protocol
/// minors may add fields.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonIdentity {
    pub id: DaemonId,
    /// The machine's name: the one a person gave it, or else its host name
    /// up to the first dot, such as `workstation`. It may change; `id`
    /// does not.
    pub name: String,
}

impl DaemonIdentity {
    /// The daemon `id`, whose machine is named `name`.
    pub fn new(id: DaemonId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
        }
    }
}

#[cfg(test)]
#[path = "mesh_tests.rs"]
mod tests;
