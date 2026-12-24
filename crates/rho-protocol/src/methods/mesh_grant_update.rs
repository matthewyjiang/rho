//! Changing only some of what a linked machine may do on this one
//! (`rho/mesh/grant/update`), so a client changes the parts of a
//! [`LinkGrant`] it names and never drops a part it does not know.
//!
//! [`super::MESH_GRANT_SET`] takes a whole grant. A client built before a
//! daemon added a field to it could only send the grant without that
//! field, and one that does not know a mode the daemon reports could not
//! send it back. An update names only what changes; the daemon applies it
//! to the grant it keeps, under the same lock as every other change to its
//! links, and answers the grant as kept.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{LinkGrant, MeshGrantSetParams, PermissionMode};

/// Change only the parts of what a linked machine may do here that the
/// params name. A daemon serves it once it names
/// [`super::DaemonFeature::GrantUpdates`].
pub const MESH_GRANT_UPDATE: &str = "rho/mesh/grant/update";

/// Params of [`MESH_GRANT_UPDATE`]: the machine, and each part of its
/// [`LinkGrant`] to change. A part not named stays as the daemon keeps it,
/// a part this client does not know included.
///
/// A part absent or `null` stays as it is. Each part named is checked as
/// [`super::MESH_GRANT_SET`] checks a grant: each folder must be an
/// existing directory on the daemon's machine, kept canonical, `only` must
/// name at least one folder, and a mode the daemon does not know is
/// [`crate::ErrorCode::InvalidParams`]. So is a part the daemon does not
/// know, as a newer client's narrowing part must never be dropped:
/// protocol minors may add parts, and a client sends one only to a daemon
/// that names the feature that added it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[non_exhaustive]
pub struct MeshGrantUpdateParams {
    /// The machine, by [`super::LinkedMachine::name`] or its daemon's id.
    /// A client that keeps the machine across a rename names it by id. One
    /// not linked is [`crate::ErrorCode::MachineNotLinked`].
    pub machine: String,
    /// Sets [`LinkGrant::sessions`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<bool>,
    /// Sets [`LinkGrant::max_permission_mode`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_permission_mode: Option<PermissionMode>,
    /// Sets [`LinkGrant::folders`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folders: Option<LinkGrantFolders>,
}

impl MeshGrantUpdateParams {
    /// Changing nothing yet of what `machine` may do here.
    pub fn new(machine: impl Into<String>) -> Self {
        Self {
            machine: machine.into(),
            sessions: None,
            max_permission_mode: None,
            folders: None,
        }
    }

    /// The update, which sets whether the machine may start and drive
    /// sessions here.
    pub fn with_sessions(self, sessions: bool) -> Self {
        Self {
            sessions: Some(sessions),
            ..self
        }
    }

    /// The update, which sets the most permissive mode the machine's
    /// sessions here run in.
    pub fn with_max_permission_mode(self, mode: PermissionMode) -> Self {
        Self {
            max_permission_mode: Some(mode),
            ..self
        }
    }

    /// The update, which sets the folders the machine's sessions here may
    /// work in.
    pub fn with_folders(self, folders: LinkGrantFolders) -> Self {
        Self {
            folders: Some(folders),
            ..self
        }
    }

    /// `grant`, with each part this update names changed and the others as
    /// they were; `None` when it names folders of a kind this crate does
    /// not know. A daemon applies it to the grant it keeps once it has
    /// checked each part.
    pub fn applied_to(&self, grant: &LinkGrant) -> Option<LinkGrant> {
        let Self {
            machine: _,
            sessions,
            max_permission_mode,
            folders,
        } = self;
        Some(LinkGrant {
            sessions: sessions.unwrap_or(grant.sessions),
            max_permission_mode: max_permission_mode.unwrap_or(grant.max_permission_mode),
            folders: match folders {
                None => grant.folders.clone(),
                Some(LinkGrantFolders::Any) => None,
                Some(LinkGrantFolders::Only { folders }) => Some(folders.clone()),
                Some(LinkGrantFolders::Unknown) => return None,
            },
        })
    }
}

/// The folders a linked machine's sessions may work in, as
/// [`MeshGrantUpdateParams::folders`] sets them. Protocol minors may add
/// kinds, which a daemon that does not know them refuses, but no field to
/// a kind: one a daemon dropped would leave a wider grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum LinkGrantFolders {
    /// Any folder.
    #[schemars(extend("additionalProperties" = false))]
    Any,
    /// Only `folders`, each with everything under it.
    #[schemars(extend("additionalProperties" = false))]
    Only { folders: Vec<PathBuf> },
    /// A kind a newer client names, which this daemon refuses.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A [`LinkGrantFolders`] as it is read: a field of a kind this crate does
/// not know is refused, as serde would ignore it on a unit variant.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum StrictFolders {
    Any {},
    Only {
        folders: Vec<PathBuf>,
    },
    #[serde(other)]
    Unknown,
}

impl<'de> Deserialize<'de> for LinkGrantFolders {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match StrictFolders::deserialize(deserializer)? {
            StrictFolders::Any {} => Self::Any,
            StrictFolders::Only { folders } => Self::Only { folders },
            StrictFolders::Unknown => Self::Unknown,
        })
    }
}

/// A [`MeshGrantUpdateParams`] as a daemon reads one: every part known.
/// The schema stays open, as [`MeshGrantSetParams::grant`]'s does, so a
/// minor may add a part.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictUpdate {
    machine: String,
    #[serde(default)]
    sessions: Option<bool>,
    #[serde(default)]
    max_permission_mode: Option<PermissionMode>,
    #[serde(default)]
    folders: Option<LinkGrantFolders>,
}

impl<'de> Deserialize<'de> for MeshGrantUpdateParams {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let StrictUpdate {
            machine,
            sessions,
            max_permission_mode,
            folders,
        } = StrictUpdate::deserialize(deserializer)?;
        Ok(Self {
            machine,
            sessions,
            max_permission_mode,
            folders,
        })
    }
}

impl From<MeshGrantSetParams> for MeshGrantUpdateParams {
    /// Setting a whole grant, as [`super::MESH_GRANT_SET`] does: the update
    /// that names every part of it. A daemon answers both methods with it.
    fn from(set: MeshGrantSetParams) -> Self {
        let MeshGrantSetParams { machine, grant } = set;
        let LinkGrant {
            sessions,
            max_permission_mode,
            folders,
        } = grant;
        Self {
            machine,
            sessions: Some(sessions),
            max_permission_mode: Some(max_permission_mode),
            folders: Some(folders.map_or(LinkGrantFolders::Any, |folders| {
                LinkGrantFolders::Only { folders }
            })),
        }
    }
}

#[cfg(test)]
#[path = "mesh_grant_update_tests.rs"]
mod tests;
