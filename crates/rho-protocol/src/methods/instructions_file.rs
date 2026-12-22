//! The daemon user's global instructions, `~/.rho/AGENTS.md`, read and
//! replaced whole as text, for a settings screen.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ConfigRevision;

/// Read the daemon user's global instructions, `~/.rho/AGENTS.md`, as text,
/// with the revision an [`INSTRUCTIONS_FILE_SET`] sends back. The file is
/// in the user's home whatever `RHO_HOME` says. A project's `AGENTS.md` is
/// never read. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const INSTRUCTIONS_FILE_GET: &str = "rho/instructions/file/get";
/// Replace or delete the daemon user's global instructions. Needs
/// capability `answer`, since they are part of every later session's system
/// prompt. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const INSTRUCTIONS_FILE_SET: &str = "rho/instructions/file/set";

/// Params of [`INSTRUCTIONS_FILE_GET`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct InstructionsFileGetParams {}

impl InstructionsFileGetParams {
    /// Builds it; it has no fields.
    pub fn new() -> Self {
        Self {}
    }
}

/// Result of [`INSTRUCTIONS_FILE_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct InstructionsFileGetResponse {
    /// Where the file is, or would be, on the daemon's machine. A link there
    /// is not resolved.
    pub path: PathBuf,
    /// Send it with the next [`INSTRUCTIONS_FILE_SET`]. It changes with any
    /// byte of the file, and an absent file has its own.
    pub revision: ConfigRevision,
    /// The file's whole text; absent when there is no file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl InstructionsFileGetResponse {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, revision: ConfigRevision, text: Option<String>) -> Self {
        Self {
            path,
            revision,
            text,
        }
    }
}

/// Params of [`INSTRUCTIONS_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct InstructionsFileSetParams {
    /// The revision the text replaces. A stale one is refused with
    /// [`crate::ErrorCode::ConfigConflict`].
    pub revision: ConfigRevision,
    /// The file's new text, written as sent. A link at the file is kept and
    /// its target written. Absent or `null` deletes the file, or the link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl InstructionsFileSetParams {
    /// Builds it from each of its fields.
    pub fn new(revision: ConfigRevision, text: Option<String>) -> Self {
        Self { revision, text }
    }
}

/// Result of [`INSTRUCTIONS_FILE_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct InstructionsFileSetResponse {
    /// The file's revision with the new text.
    pub revision: ConfigRevision,
}

impl InstructionsFileSetResponse {
    /// Builds it from each of its fields.
    pub fn new(revision: ConfigRevision) -> Self {
        Self { revision }
    }
}
