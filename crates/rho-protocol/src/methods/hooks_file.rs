//! The user's hooks file as text, read and replaced whole, so a client can
//! copy it from one daemon to another.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ConfigRevision, SessionId};

/// Read the user's `~/.rho/hooks.toml` as text, with the revision a
/// [`HOOKS_FILE_SET`] sends back. A project's hooks file is never read. A
/// daemon that predates it answers [`crate::ErrorCode::MethodNotFound`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): fold rho/hooks/file/* into rho/hooks/config/* (the whole text as a field of get, and a whole-file change of set).
///
/// The whole-file methods shipped first, for copying the user's file
/// between daemons, and [`super::HOOKS_CONFIG_GET`] came in a later minor,
/// which cannot remove a method or add to a response older clients match.
/// Both read the same revision, so a client may mix them on the user's
/// file until then.
pub const HOOKS_FILE_GET: &str = "rho/hooks/file/get";
/// Replace or delete the user's `~/.rho/hooks.toml`. Needs capability
/// `answer`, since a hook runs a command; a daemon before rho 3.10 did not
/// ask for it. A daemon that predates the method answers
/// [`crate::ErrorCode::MethodNotFound`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): fold rho/hooks/file/* into rho/hooks/config/* (the whole text as a field of get, and a whole-file change of set).
///
/// The whole-file methods shipped first, for copying the user's file
/// between daemons, and [`super::HOOKS_CONFIG_SET`] came in a later minor,
/// which cannot remove a method. Both check the same revision, so a client
/// may mix them on the user's file until then.
pub const HOOKS_FILE_SET: &str = "rho/hooks/file/set";

/// Params of [`HOOKS_FILE_GET`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksFileGetParams {}

impl HooksFileGetParams {
    /// Builds it; it has no fields.
    pub fn new() -> Self {
        Self {}
    }
}

/// Result of [`HOOKS_FILE_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksFileGetResponse {
    /// Where the file is, or would be, on the daemon's machine: `hooks.toml`
    /// in the Rho home as the daemon resolved it when it started, so a link
    /// to the home is resolved, but a link at the file itself is not.
    pub path: PathBuf,
    /// Send it with the next [`HOOKS_FILE_SET`]. It changes with any byte of
    /// the file, comments included, and an absent file has its own.
    pub revision: ConfigRevision,
    /// The file's whole text; absent when there is no file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl HooksFileGetResponse {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, revision: ConfigRevision, text: Option<String>) -> Self {
        Self {
            path,
            revision,
            text,
        }
    }
}

/// Params of [`HOOKS_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksFileSetParams {
    /// The revision the text replaces. A stale one is refused with
    /// [`crate::ErrorCode::ConfigConflict`].
    pub revision: ConfigRevision,
    /// The file's new text, written atomically when each hook of it loads as
    /// a session would load it, which includes finding a program named by an
    /// absolute path. A hook that did not load before may stay as it is, and
    /// [`super::HOOKS_LIST`] names it; a daemon before rho 3.36 refuses that
    /// too. Any other that does not load, or text that is no hooks file, is
    /// refused with [`crate::ErrorCode::InvalidParams`] naming the problem.
    /// Absent or `null` deletes the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl HooksFileSetParams {
    /// Builds it from each of its fields.
    pub fn new(revision: ConfigRevision, text: Option<String>) -> Self {
        Self { revision, text }
    }
}

/// Result of [`HOOKS_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksFileSetResponse {
    /// The file's revision with the new text.
    pub revision: ConfigRevision,
    /// The open sessions that keep the hooks they run until they are opened
    /// again, as they started without this kind of hook (blocking or
    /// observing). Every other one that loads the file takes what was saved
    /// once its turn has ended, or at once between turns, and nothing else
    /// the file holds by then, such as an edit an agent made.
    /// Absent from a daemon that predates it, whose open sessions all keep
    /// the hooks they run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_reopen: Option<Vec<SessionId>>,
}

impl HooksFileSetResponse {
    /// Builds it from each of its fields.
    pub fn new(revision: ConfigRevision, needs_reopen: Vec<SessionId>) -> Self {
        Self {
            revision,
            needs_reopen: Some(needs_reopen),
        }
    }
}
