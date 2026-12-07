//! The mesh-wide names of daemons and their sessions. A person's rho
//! daemons, one per rho home, can be linked into a mesh of machines; each
//! has a [`DaemonId`], and a session anywhere in the mesh has a
//! [`SessionAddress`]: the daemon that hosts it and its [`SessionId`]
//! there.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::SessionId;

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

/// A session anywhere in the mesh: the daemon that hosts it, and its id
/// there. A session of the daemon a client talks to is one whose `machine`
/// is that daemon's own id ([`super::DaemonIdentity::id`]).
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub struct SessionAddress {
    /// The daemon that hosts the session.
    pub machine: DaemonId,
    /// The session's id on that daemon.
    pub session: SessionId,
}

impl SessionAddress {
    /// Session `session` of the daemon `machine`.
    pub fn new(machine: DaemonId, session: SessionId) -> Self {
        Self { machine, session }
    }
}

#[cfg(test)]
#[path = "session_address_tests.rs"]
mod tests;
