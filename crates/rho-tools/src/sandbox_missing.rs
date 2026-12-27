//! Stands in for the sandbox where Rho has none yet: nothing runs.

use std::path::PathBuf;

use rho_sdk::tool::{ToolError, ToolErrorKind, ToolOutput};

use crate::RunCancellation;

const MISSING: &str = "Commands need a machine with Linux, macOS or Windows";

/// Runs nothing.
///
/// # Errors
///
/// Always.
pub async fn run(
    _command: &str,
    _folders: Vec<PathBuf>,
    _max_output_bytes: usize,
    _cancellation: &RunCancellation,
) -> Result<ToolOutput, ToolError> {
    Err(ToolError::new(ToolErrorKind::Execution, MISSING))
}

/// Why this machine can't run commands in the sandbox.
pub async fn unavailable() -> Option<String> {
    Some(MISSING.to_owned())
}
