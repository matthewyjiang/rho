//! Machines: a person's rho daemons, which each name themselves to their
//! clients with a [`DaemonIdentity`] and may be linked to one another
//! (see [`super::DaemonFeature::Mesh`]).

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A daemon's stable id: a UUID the daemon makes once for its rho home and
/// keeps, in the lowercase hyphenated form. It names the daemon for as long
/// as that home lasts, across restarts, upgrades and renames.
///
/// It is parsed, not trusted: [`DaemonId::new`] and decoding accept any
/// UUID in its hyphenated form, either case, and keep it lowercase, so two
/// ids of one daemon compare equal.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String")]
pub struct DaemonId(String);

impl DaemonId {
    /// `id`, a UUID such as `67e55044-10b1-426f-9247-bb680e5fe0c8`.
    pub fn new(id: impl Into<String>) -> Result<Self, InvalidDaemonId> {
        let id = id.into();
        let hyphens = [8, 13, 18, 23];
        let valid = id.len() == 36
            && id.bytes().enumerate().all(|(at, byte)| {
                if hyphens.contains(&at) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            });
        if valid {
            Ok(Self(id.to_ascii_lowercase()))
        } else {
            Err(InvalidDaemonId(id))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for DaemonId {
    type Error = InvalidDaemonId;
    fn try_from(id: String) -> Result<Self, Self::Error> {
        Self::new(id)
    }
}

impl From<DaemonId> for String {
    fn from(id: DaemonId) -> Self {
        id.0
    }
}

impl fmt::Display for DaemonId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// An id [`DaemonId::new`] refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid daemon id {0:?}: expected a hyphenated UUID")]
pub struct InvalidDaemonId(String);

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
